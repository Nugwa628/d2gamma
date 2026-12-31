//! The in-app GPU compositor: a system of Bevy's render graph (the
//! `RenderGraph` schedule of the render world, set
//! `RenderGraphSystems::Render`, before the camera driver) that runs the
//! compute compositor ([`Gpu::encode_rgba`]) on Bevy's own device and
//! copies its RGBA rows into the presented image's texture. The presented
//! image never leaves the GPU; the index
//! framebuffer is read back once per job ([`NodeIndices`]) because the
//! game frame persists and is the next frame's base, which the main
//! world's `FrameCycle` holds.
//!
//! The read-back reaches the main world a frame late while the render
//! world works on the frame before the main world's (Bevy's pipelined
//! rendering). So that the main world can still build a frame on every
//! display frame, a job may instead be composed over the index output of
//! the job before it, kept on the GPU ([`ComposeJob::base_after`]): the
//! same pixels the read-back would bring. The node notes each composed job
//! in [`NodeComposed`], which the main world checks before it asks for
//! that. Only a job that needs its read-back at once
//! ([`ComposeJob::sync_readback`]) makes the render world wait for the GPU.
//!
//! The main world packs the frame ([`super::GpuAtlas::pack`]) and hands
//! the render world a [`ComposeJob`]: the packed buffers, the atlas pages
//! (shared, replaced only when a frame set was added), the palette and the
//! target images. The node owns the atlas array texture and, when the
//! version changes, writes only the pages that changed (a page the main
//! world did not touch is the same shared page). Pixels are the compositor's:
//! this module moves bytes and decides none.
//!
//! When the job carries the native UI pass ([`UiJob`],
//! `gpu_compositor::ui_pass`), the node records it right after the
//! frame's compose, over the same atlas, map table and palette, into the
//! pass's two output-sized images (`super::native_ui`).
//!
//! Between ticks a [`MotionJob`] composes the moved draw list into the same
//! presented image, over the tick frame's inputs, and draws the UI again
//! when it changed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::core_pipeline::schedule::camera_driver;
use bevy::prelude::*;
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_asset::RenderAssets;
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue,
};
use bevy::render::texture::GpuImage;
use bevy::render::{Render, RenderApp, RenderSystems};
use d2_formats::palette::Palette;

use crate::frames::atlas::AtlasSync;
use crate::gpu_compositor::device::{FrameInputs, ResidentAtlas};
use crate::gpu_compositor::ui_pass::{UiPacked, UiPass};
use crate::gpu_compositor::{Gpu, Packed};

/// One frame for the node, extracted to the render world when it changes.
#[derive(Resource, Clone)]
pub struct ComposeJob {
    /// Job number, one per built frame: a job is composed once.
    pub seq: u64,
    /// The bridge frame it shows (diagnostics).
    pub frame: u64,
    pub packed: Arc<Packed>,
    pub atlas: AtlasSync,
    pub pages_version: u64,
    pub palette: Arc<Palette>,
    /// Compose over the index output of job `n` (the job before this one),
    /// still on the GPU, instead of `packed`'s base: `n`'s indices have not
    /// come back to the main world yet. `None`: the packed base.
    pub base_after: Option<u64>,
    /// Read composed indices back to the main world's [`NodeIndices`].
    pub want_indices: bool,
    /// The main world waits for this job's indices before it builds the
    /// next frame (a check run's exact frame cycle): the render world waits
    /// for the GPU so they arrive in this render frame.
    pub sync_readback: bool,
    pub target: Handle<Image>,
    /// The native UI pass of this frame; `None`: the frame is presented
    /// with its own UI.
    pub ui: Option<UiJob>,
}

/// The native UI pass of a frame: its packed UI items and the two images
/// it writes (`super::native_ui::NativeUiTargets`, the output's size).
#[derive(Clone)]
pub struct UiJob {
    pub packed: Arc<UiPacked>,
    pub cover: Handle<Image>,
    pub add: Handle<Image>,
}

/// A display frame between ticks for the node: the world as it is drawn at
/// that moment ([`super::unit_motion`]), composed over the tick frame's
/// inputs into the presented image. It is never read back, so the game
/// frame stays the tick's.
#[derive(Resource, Clone)]
pub struct MotionJob {
    /// Job number: a job is composed once.
    pub seq: u64,
    /// The [`ComposeJob::seq`] of the tick frame it moves; a job over
    /// another frame than the node's last is skipped.
    pub tick_seq: u64,
    /// The draw list, packed with [`Packed::with_items`].
    pub packed: Arc<Packed>,
    pub atlas: AtlasSync,
    /// The presented image ([`ComposeJob::target`]).
    pub target: Handle<Image>,
    /// The native UI pass, when the UI changed; `None`: its images stay.
    pub ui: Option<UiJob>,
}

impl ExtractResource for MotionJob {
    type Source = MotionJob;

    fn extract_resource(source: &Self::Source) -> Self {
        source.clone()
    }
}

impl ExtractResource for ComposeJob {
    type Source = ComposeJob;

    fn extract_resource(source: &Self::Source) -> Self {
        source.clone()
    }
}

/// Frames the node has composed into the target, shared by both worlds
/// (logs and tests: the main world reads it).
#[derive(Resource, Clone, Default)]
pub struct NodeRuns(pub Arc<AtomicU64>);

/// The `seq` of the last job the node composed (0: none yet), shared by
/// both worlds: a job composed over it ([`ComposeJob::base_after`]) can
/// follow.
#[derive(Resource, Clone, Default)]
pub struct NodeComposed(pub Arc<AtomicU64>);

impl NodeComposed {
    /// Whether job `seq` is the last one the node composed.
    pub fn is(&self, seq: u64) -> bool {
        self.0.load(Ordering::Acquire) == seq
    }

    /// Whether job `seq` is the last one the node composed, waiting up to
    /// `max` while the job before it is the last one (`seq` was handed
    /// over and the render world is about to compose it). Anything else
    /// answers at once.
    pub fn wait_for(&self, seq: u64, max: Duration) -> bool {
        let start = std::time::Instant::now();
        loop {
            let last = self.0.load(Ordering::Acquire);
            if last == seq {
                return true;
            }
            if last.checked_add(1) != Some(seq) || start.elapsed() >= max {
                return false;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
    }
}

/// How long the main world waits for the render world to compose the job
/// before before it builds a frame over that job's GPU output, rather than
/// skipping this display frame's new tick ([`NodeComposed::wait_for`]).
pub const CHAIN_WAIT: Duration = Duration::from_millis(2);

impl NodeRuns {
    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
}

/// The index framebuffer of the last composed job, read back: `(seq,
/// indices)`, one byte per pixel, row-major. Shared by both worlds: the
/// render world fills it once the copy is mapped, the main world takes it
/// to commit the frame to its `FrameCycle`.
#[derive(Resource, Clone, Default)]
pub struct NodeIndices(pub Arc<Mutex<Option<JobIndices>>>);

/// A job's `seq` and its read-back indices.
pub type JobIndices = (u64, Vec<u8>);

/// How long the render world waits for the GPU to finish a frame that
/// holds an index read-back, so that the indices reach the main world in
/// the same render frame instead of on a later poll. The compose of one
/// game frame takes the GPU about a millisecond; a slower GPU frame falls
/// back to the next poll.
pub const READBACK_WAIT: Duration = Duration::from_millis(20);

impl NodeIndices {
    /// Takes the read-back indices of job `seq`, if they have arrived.
    pub fn take(&self, seq: u64) -> Option<Vec<u8>> {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match slot.take() {
            Some((s, indices)) if s == seq => Some(indices),
            other => {
                *slot = other;
                None
            }
        }
    }
}

const STAGING_POOL_CAP: usize = 3;

/// The node's own GPU state (render world).
#[derive(Resource, Default)]
struct NodeState {
    gpu: Option<Gpu>,
    atlas: Option<ResidentAtlas>,
    /// The last composed job's `seq`.
    last: Option<u64>,
    /// The copy of the last job's indices, to map after submission, and
    /// whether to wait for it ([`ComposeJob::sync_readback`]).
    readback: Option<(u64, wgpu::Buffer, bool)>,
    /// The last composed job's `seq` and its index output, the base of a
    /// job composed over it ([`ComposeJob::base_after`]).
    last_indices: Option<(u64, wgpu::Buffer)>,
    /// The last composed job's `seq` and its uploaded inputs, for the
    /// motion jobs over that frame.
    inputs: Option<(u64, FrameInputs)>,
    /// The last composed motion job's `seq`.
    motion_last: Option<u64>,
    /// The native UI pass's pipeline, made on first use.
    ui_pass: Option<UiPass>,
    staging_pool: Arc<Mutex<Vec<(u64, wgpu::Buffer)>>>,
}

impl NodeState {
    fn base_for(&self, base_after: Option<u64>, pixel_count: usize) -> Option<wgpu::Buffer> {
        base_after.and_then(|after| {
            let found = self
                .last_indices
                .as_ref()
                .filter(|(seq, b)| *seq == after && b.size() == pixel_count as u64 * 4)
                .map(|(_, b)| b.clone());
            if found.is_none() {
                warn_once!(
                    "world view: a job asked for the base of job {after}, not the last composed"
                );
            }
            found
        })
    }

    fn record_indices(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        job: &ComposeJob,
        indices: wgpu::Buffer,
    ) {
        self.readback = if job.want_indices {
            let staging = take_staging(&self.staging_pool, device, indices.size());
            encoder.copy_buffer_to_buffer(&indices, 0, &staging, 0, indices.size());
            Some((job.seq, staging, job.sync_readback))
        } else {
            None
        };
        self.last_indices = Some((job.seq, indices));
    }
}

/// A game ended (`app::session`); the next one composes from
/// a fresh atlas and job sequence (the device's pipelines stay).
fn reset_on_new_game(
    mut commands: Commands,
    mut state: ResMut<NodeState>,
    composed: Res<NodeComposed>,
    mut seen: Local<u64>,
    generation: bevy::render::Extract<Option<Res<crate::app::session::GameGeneration>>>,
) {
    let now = generation.as_ref().map_or(0, |g| g.0);
    if now != *seen {
        *seen = now;
        composed.0.store(0, Ordering::Release);
        state.atlas = None;
        state.last = None;
        state.readback = None;
        state.last_indices = None;
        state.inputs = None;
        state.motion_last = None;
        commands.remove_resource::<ComposeJob>();
        commands.remove_resource::<MotionJob>();
    }
}

/// Adds the node and the job's extraction when there is a render world.
/// Returns whether it did (no render world: no node, the CPU reference is
/// presented).
pub fn add_node(app: &mut App) -> bool {
    let runs = NodeRuns::default();
    let indices = NodeIndices::default();
    let composed = NodeComposed::default();
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
        return false;
    };
    render_app
        .insert_resource(runs.clone())
        .insert_resource(indices.clone())
        .insert_resource(composed.clone())
        .init_resource::<NodeState>()
        .add_systems(
            RenderGraph,
            (
                compose_node
                    .in_set(RenderGraphSystems::Render)
                    .before(camera_driver),
                motion_node
                    .in_set(RenderGraphSystems::Render)
                    .after(compose_node)
                    .before(camera_driver),
            ),
        )
        .add_systems(Render, map_indices.in_set(RenderSystems::Cleanup))
        .add_systems(bevy::render::ExtractSchedule, reset_on_new_game);
    app.insert_resource(runs)
        .insert_resource(indices)
        .insert_resource(composed)
        .add_plugins(ExtractResourcePlugin::<ComposeJob>::default())
        .add_plugins(ExtractResourcePlugin::<MotionJob>::default());
    true
}

/// Bytes per presented pixel (RGBA8).
const PIXEL: u32 = 4;

#[allow(clippy::too_many_arguments)]
fn compose_node(
    job: Option<Res<ComposeJob>>,
    motion_job: Option<Res<MotionJob>>,
    mut state: ResMut<NodeState>,
    runs: Res<NodeRuns>,
    composed: Res<NodeComposed>,
    images: Res<RenderAssets<GpuImage>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut ctx: RenderContext,
) -> Result {
    let Some(job) = job else { return Ok(()) };
    if state.last == Some(job.seq) {
        return Ok(());
    }
    let Some(target) = images.get(&job.target) else {
        return Ok(());
    };
    let p = job.packed.params;
    let size = target.texture_descriptor.size;
    if (size.width, size.height) != (p.width, p.height) {
        return Err(format!(
            "target is {}x{}, the frame {}x{}",
            size.width, size.height, p.width, p.height
        )
        .into());
    }
    let Some(ui) = UiViews::of(job.ui.as_ref(), &images) else {
        return Ok(());
    };
    if job.packed.pixel_count() == 0 {
        return Ok(());
    }
    let state = &mut *state;
    let motion_ui_ready = motion_job
        .as_deref()
        .is_some_and(|mj| UiViews::of(mj.ui.as_ref(), &images).is_some());
    let (skip_rgba, skip_ui) = motion_will_draw(
        motion_job.as_deref(),
        &job,
        state.motion_last,
        motion_ui_ready,
    );
    let base = state.base_for(job.base_after, job.packed.pixel_count());
    let gpu = state
        .gpu
        .get_or_insert_with(|| Gpu::from_device(device.wgpu_device().clone(), (**queue.0).clone()));
    let encoder = ctx.command_encoder();
    let (atlas_tex, atlas_pages) = hold_pages(gpu, &mut state.atlas, encoder, &job.atlas)?;
    let (indices, rgba, inputs) = if skip_rgba {
        let Some((indices, inputs)) = gpu.encode_indices_over(
            encoder,
            &job.packed,
            atlas_tex,
            atlas_pages,
            &job.palette,
            base.as_ref(),
        )?
        else {
            return Ok(());
        };
        (indices, None, inputs)
    } else {
        let Some(out) = gpu.encode_rgba_over(
            encoder,
            &job.packed,
            atlas_tex,
            atlas_pages,
            &job.palette,
            base.as_ref(),
        )?
        else {
            return Ok(());
        };
        (out.indices, Some(out.rgba), out.inputs)
    };
    if let Some(rgba) = &rgba {
        copy_rows(encoder, rgba, &target.texture, p.width, p.height);
    }
    if !skip_ui {
        if let Some(ui) = ui {
            ui.encode(&mut state.ui_pass, &device, encoder, atlas_tex, &inputs)?;
        }
    }
    state.inputs = Some((job.seq, inputs));
    state.last = Some(job.seq);
    state.record_indices(device.wgpu_device(), encoder, &job, indices);
    composed.0.store(job.seq, Ordering::Release);
    runs.0.fetch_add(1, Ordering::AcqRel);
    Ok(())
}

fn motion_will_draw(
    motion: Option<&MotionJob>,
    compose: &ComposeJob,
    motion_last: Option<u64>,
    motion_ui_ready: bool,
) -> (bool, bool) {
    let Some(mj) = motion else {
        return (false, false);
    };
    if !motion_ui_ready
        || mj.tick_seq != compose.seq
        || motion_last == Some(mj.seq)
        || mj.target != compose.target
        || mj.packed.pixel_count() == 0
    {
        return (false, false);
    }
    let (cp, mp) = (compose.packed.params, mj.packed.params);
    if (mp.width, mp.height) != (cp.width, cp.height)
        || mj.packed.view.width != compose.packed.view.width
        || mj.packed.view.height != compose.packed.view.height
    {
        return (false, false);
    }
    let motion_pages =
        if mj.atlas.epoch == compose.atlas.epoch && mj.atlas.version <= compose.atlas.version {
            compose.atlas.pages
        } else {
            mj.atlas.pages
        };
    if motion_pages != mp.pages {
        return (false, false);
    }
    let skip_ui = match (compose.ui.as_ref(), mj.ui.as_ref()) {
        (Some(c_ui), Some(m_ui)) => {
            m_ui.cover == c_ui.cover
                && m_ui.add == c_ui.add
                && m_ui.packed.pixel_count() > 0
                && (m_ui.packed.params.width, m_ui.packed.params.height)
                    == (c_ui.packed.params.width, c_ui.packed.params.height)
        }
        _ => false,
    };
    (true, skip_ui)
}

fn take_staging(
    pool: &Mutex<Vec<(u64, wgpu::Buffer)>>,
    device: &wgpu::Device,
    byte_len: u64,
) -> wgpu::Buffer {
    let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(size, _)| *size == byte_len);
    if let Some((_, buf)) = guard.pop() {
        return buf;
    }
    drop(guard);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("indices readback"),
        size: byte_len,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The native UI pass of a job with its two images on the GPU.
struct UiViews<'a> {
    packed: &'a UiPacked,
    cover: &'a GpuImage,
    add: &'a GpuImage,
}

impl<'a> UiViews<'a> {
    /// `Some(None)`: the job has no UI pass; `None`: an image is not on the
    /// GPU yet.
    fn of(job: Option<&'a UiJob>, images: &'a RenderAssets<GpuImage>) -> Option<Option<Self>> {
        let Some(ui) = job else { return Some(None) };
        Some(Some(UiViews {
            packed: &ui.packed,
            cover: images.get(&ui.cover)?,
            add: images.get(&ui.add)?,
        }))
    }

    fn encode(
        &self,
        pass: &mut Option<UiPass>,
        device: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        atlas: &wgpu::Texture,
        inputs: &FrameInputs,
    ) -> Result {
        let want = (self.packed.params.width, self.packed.params.height);
        for image in [self.cover, self.add] {
            let size = image.texture_descriptor.size;
            if (size.width, size.height) != want {
                return Err("a native UI target differs from the pass's size".into());
            }
        }
        let palette = inputs.palette().ok_or("the frame has no palette")?;
        let view = |image: &GpuImage| image.texture.create_view(&Default::default());
        pass.get_or_insert_with(|| UiPass::new(device.wgpu_device()))
            .encode(
                device.wgpu_device(),
                encoder,
                self.packed,
                atlas,
                inputs.maps(),
                palette,
                &view(self.cover),
                &view(self.add),
            )?;
        Ok(())
    }
}

fn hold_pages<'a>(
    gpu: &Gpu,
    atlas: &'a mut Option<ResidentAtlas>,
    encoder: &mut wgpu::CommandEncoder,
    sync: &AtlasSync,
) -> Result<(&'a wgpu::Texture, u32)> {
    gpu.sync_atlas_patches(atlas, encoder, sync);
    let resident = atlas.as_ref().ok_or("atlas missing")?;
    Ok((resident.texture(), resident.pages()))
}

/// Composes a [`MotionJob`] into the presented image, over the inputs of
/// the tick frame it moves. A job over another frame than the last composed
/// one (a newer tick frame got there first) is skipped; the main world sends
/// a new one.
fn motion_node(
    job: Option<Res<MotionJob>>,
    mut state: ResMut<NodeState>,
    images: Res<RenderAssets<GpuImage>>,
    device: Res<RenderDevice>,
    mut ctx: RenderContext,
) -> Result {
    let Some(job) = job else { return Ok(()) };
    if state.motion_last == Some(job.seq) {
        return Ok(());
    }
    let state = &mut *state;
    let (Some(gpu), Some((seq, inputs))) = (&state.gpu, &state.inputs) else {
        return Ok(());
    };
    if *seq != job.tick_seq {
        return Ok(());
    }
    let (Some(target), Some(ui)) = (
        images.get(&job.target),
        UiViews::of(job.ui.as_ref(), &images),
    ) else {
        return Ok(());
    };
    let p = job.packed.params;
    let size = target.texture_descriptor.size;
    if (size.width, size.height) != (p.width, p.height) {
        return Err("the presented image differs from the frame's size".into());
    }
    if job.packed.pixel_count() == 0 {
        return Ok(());
    }
    let encoder = ctx.command_encoder();
    let (atlas_tex, atlas_pages) = hold_pages(gpu, &mut state.atlas, encoder, &job.atlas)?;
    let Some(rgba) = gpu.encode_over(encoder, &job.packed, atlas_tex, atlas_pages, inputs)? else {
        return Ok(());
    };
    copy_rows(encoder, &rgba, &target.texture, p.width, p.height);
    if let Some(ui) = ui {
        ui.encode(&mut state.ui_pass, &device, encoder, atlas_tex, inputs)?;
    }
    state.motion_last = Some(job.seq);
    Ok(())
}

fn copy_rows(
    encoder: &mut wgpu::CommandEncoder,
    buffer: &wgpu::Buffer,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) {
    if width == 0 || height == 0 {
        return;
    }
    let row_bytes = width * PIXEL;
    let row = u64::from(row_bytes);
    if row % u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) == 0 {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(height),
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        return;
    }
    for y in 0..height {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: u64::from(y) * row,
                    bytes_per_row: None,
                    rows_per_image: None,
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }
}

fn map_indices(mut state: ResMut<NodeState>, out: Res<NodeIndices>, device: Res<RenderDevice>) {
    let Some((seq, buffer, wait)) = state.readback.take() else {
        return;
    };
    let slot = out.0.clone();
    let pool = state.staging_pool.clone();
    let byte_len = buffer.size();
    let mapped = buffer.clone();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |res| {
        if let Err(e) = res {
            error!("world view: index readback of job {seq} failed: {e}");
            return;
        }
        let indices: Vec<u8> = {
            let view = mapped.slice(..).get_mapped_range();
            view.as_chunks::<4>().0.iter().map(|w| w[0]).collect()
        };
        mapped.unmap();
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((seq, indices));
        let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < STAGING_POOL_CAP {
            guard.push((byte_len, mapped));
        }
    });
    if !wait {
        return;
    }
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(READBACK_WAIT),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Indices of another job are neither taken nor dropped.
    #[test]
    fn other_jobs_indices_stay() {
        let indices = NodeIndices::default();
        *indices.0.lock().unwrap() = Some((3, vec![9]));
        assert_eq!(indices.take(4), None);
        assert_eq!(indices.take(3), Some(vec![9]));
        assert_eq!(indices.take(3), None);
    }

    /// A composed job answers at once; the job in flight is waited for
    /// up to the limit; an older one is not waited for.
    #[test]
    fn the_main_world_waits_only_for_the_job_in_flight() {
        let c = NodeComposed::default();
        c.0.store(4, Ordering::Release);
        assert!(c.wait_for(4, Duration::ZERO));
        let start = std::time::Instant::now();
        assert!(!c.wait_for(6, Duration::from_millis(50)));
        assert!(start.elapsed() < Duration::from_millis(40));
        assert!(!c.wait_for(5, Duration::from_millis(5)));
        assert!(start.elapsed() >= Duration::from_millis(5));
        let late = c.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2));
            late.0.store(5, Ordering::Release);
        });
        assert!(c.wait_for(5, Duration::from_secs(5)));
        t.join().unwrap();
    }

    /// The render world's wait stays short next to a tick (40 ms at the
    /// base rate): it only waits for a frame the GPU is finishing.
    #[test]
    fn the_readback_wait_is_shorter_than_a_tick() {
        assert!(READBACK_WAIT < Duration::from_millis(40));
    }

    #[test]
    fn motion_skip_requires_matching_target_size_pages_and_ui() {
        use crate::gpu_compositor::pack::Params;
        use crate::gpu_compositor::ui_pass::UiParams;
        use crate::scene::Rect;

        let make_packed = |w, h, pages| {
            Arc::new(Packed {
                view: Rect::new(0, 0, w, h),
                params: Params {
                    width: w,
                    height: h,
                    pages,
                    ..Params::default()
                },
                items: Vec::new(),
                bin_ranges: Vec::new(),
                bin_items: Vec::new(),
                maps: Vec::new(),
                shared_maps: None,
                base: Vec::new(),
            })
        };
        let make_ui = |w, h, cover, add| UiJob {
            packed: Arc::new(UiPacked {
                params: UiParams {
                    width: w,
                    height: h,
                    ..UiParams::default()
                },
                ..UiPacked::default()
            }),
            cover,
            add,
        };
        let mut atlas = AtlasSync::empty();
        atlas.epoch = 1;
        atlas.version = 5;
        atlas.pages = 2;

        let target = Handle::<Image>::default();
        let cover = Handle::<Image>::default();
        let add = Handle::<Image>::default();
        let compose = ComposeJob {
            seq: 10,
            frame: 10,
            packed: make_packed(800, 600, 2),
            atlas: atlas.clone(),
            pages_version: 5,
            palette: Arc::new(Palette {
                colors: [d2_formats::palette::Rgb::default(); 256],
            }),
            base_after: None,
            want_indices: true,
            sync_readback: false,
            target: target.clone(),
            ui: Some(make_ui(1600, 1200, cover.clone(), add.clone())),
        };
        let base_motion = MotionJob {
            seq: 3,
            tick_seq: 10,
            packed: make_packed(800, 600, 2),
            atlas,
            target,
            ui: None,
        };

        assert_eq!(motion_will_draw(None, &compose, None, true), (false, false));
        assert_eq!(
            motion_will_draw(Some(&base_motion), &compose, Some(3), true),
            (false, false)
        );
        assert_eq!(
            motion_will_draw(Some(&base_motion), &compose, None, false),
            (false, false)
        );
        // Motion without UI still skips world RGBA but keeps compose UI encoding.
        assert_eq!(
            motion_will_draw(Some(&base_motion), &compose, None, true),
            (true, false)
        );
        let mut with_ui = base_motion.clone();
        with_ui.ui = Some(make_ui(1600, 1200, cover, add));
        assert_eq!(
            motion_will_draw(Some(&with_ui), &compose, None, true),
            (true, true)
        );
        let mut wrong_tick = base_motion.clone();
        wrong_tick.tick_seq = 9;
        assert_eq!(
            motion_will_draw(Some(&wrong_tick), &compose, None, true),
            (false, false)
        );
        let mut wrong_size = base_motion.clone();
        wrong_size.packed = make_packed(640, 480, 2);
        assert_eq!(
            motion_will_draw(Some(&wrong_size), &compose, None, true),
            (false, false)
        );
        let mut wrong_pages = base_motion.clone();
        wrong_pages.packed = make_packed(800, 600, 3);
        assert_eq!(
            motion_will_draw(Some(&wrong_pages), &compose, None, true),
            (false, false)
        );
    }

    #[test]
    fn want_indices_false_skips_readback_while_keeping_last_indices_for_base_after() {
        let Ok((gpu, _)) = Gpu::headless() else {
            return;
        };
        let device = gpu.device();
        let make_buf = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("test indices"),
                size: 16,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let make_job = |seq, want_indices, sync_readback| ComposeJob {
            seq,
            frame: seq,
            packed: Arc::new(Packed {
                view: crate::scene::Rect::new(0, 0, 2, 2),
                params: crate::gpu_compositor::pack::Params {
                    width: 2,
                    height: 2,
                    ..Default::default()
                },
                items: Vec::new(),
                bin_ranges: Vec::new(),
                bin_items: Vec::new(),
                maps: Vec::new(),
                shared_maps: None,
                base: Vec::new(),
            }),
            atlas: AtlasSync::empty(),
            pages_version: 0,
            palette: Arc::new(Palette {
                colors: [d2_formats::palette::Rgb::default(); 256],
            }),
            base_after: None,
            want_indices,
            sync_readback,
            target: Handle::<Image>::default(),
            ui: None,
        };

        let mut state = NodeState::default();
        let mut encoder = device.create_command_encoder(&Default::default());
        let job1 = make_job(1, false, false);
        state.record_indices(device, &mut encoder, &job1, make_buf());
        assert!(state.readback.is_none());
        assert!(state.base_for(Some(1), 4).is_some());
        assert!(state.base_for(Some(1), 8).is_none());
        assert!(state.base_for(Some(2), 4).is_none());

        let job2 = make_job(2, true, true);
        state.record_indices(device, &mut encoder, &job2, make_buf());
        assert!(matches!(state.readback, Some((2, _, true))));
        assert!(state.base_for(Some(2), 4).is_some());
        assert!(state.base_for(Some(1), 4).is_none());
        drop(encoder.finish());
    }
}
