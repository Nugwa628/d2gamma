//! The wgpu side of the game-frame compositor: pipelines, upload,
//! dispatch, readback. Nothing here decides a pixel; it moves the
//! [`Packed`] bytes and the atlas pages to the GPU unchanged and reads the
//! framebuffer back.

use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex};

use d2_formats::palette::Palette;
use wgpu::util::DeviceExt;

use super::pack::{Packed, BASE_WIDE_WORD, ITEM_SIZE, MAP_ROW_SIZE};
use super::{GpuError, SHADER, WORKGROUP};
use crate::frames::atlas::{AtlasBatch, AtlasPage, AtlasSlot, AtlasSync};
use crate::frames::PAGE_SIZE;

/// A device and queue with the compositor's two pipelines.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    compose: wgpu::ComputePipeline,
    to_rgba: wgpu::ComputePipeline,
    cache: Mutex<GpuCache>,
}

#[derive(Default)]
struct GpuCache {
    maps: Option<(Arc<[u8]>, wgpu::Buffer)>,
    palette: Option<(Palette, wgpu::Buffer)>,
    zero_base: Option<(u64, wgpu::Buffer)>,
    scene: Option<(u64, wgpu::Buffer)>,
}

/// The output buffers of one encoded frame ([`Gpu::encode_rgba`]), each
/// one u32 word per view pixel, usable as copy sources.
pub struct Encoded {
    /// The index framebuffer (0..=255 per word): the next frame's base.
    pub indices: wgpu::Buffer,
    /// The frame through the palette (RGBA8 bytes).
    pub rgba: wgpu::Buffer,
    /// The frame's uploaded inputs, for more draw lists over the same
    /// frame ([`Gpu::encode_over`]).
    pub inputs: FrameInputs,
}

/// The inputs one game frame's draw lists share: the map table, the
/// base framebuffer (the previous frame and the clears) and the palette.
pub struct FrameInputs {
    maps: wgpu::Buffer,
    base: wgpu::Buffer,
    /// `base` is the previous frame's index output (one pixel per word),
    /// not the packed base ([`super::pack::BASE_WIDE_WORD`]).
    base_wide: bool,
    palette: Option<wgpu::Buffer>,
}

impl FrameInputs {
    /// The frame's map table (shade maps and blend tables).
    pub fn maps(&self) -> &wgpu::Buffer {
        &self.maps
    }

    /// The frame's palette, 256 words of r, g, b, 255, when one was given.
    pub fn palette(&self) -> Option<&wgpu::Buffer> {
        self.palette.as_ref()
    }
}

impl Gpu {
    /// A headless device on the default adapter (no window, no surface):
    /// what verify uses. Also returns the adapter's description.
    pub fn headless() -> Result<(Self, wgpu::AdapterInfo), GpuError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = bevy::tasks::block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .map_err(|e| GpuError::Adapter(e.to_string()))?;
        let info = adapter.get_info();
        let (device, queue) =
            bevy::tasks::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("d2 compositor"),
                ..Default::default()
            }))
            .map_err(|e| GpuError::Device(e.to_string()))?;
        Ok((Self::from_device(device, queue), info))
    }

    /// On an existing device, e.g. Bevy's (`RenderDevice::wgpu_device()`
    /// and the `RenderQueue`), for the in-app render node.
    pub fn from_device(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("d2 compositor"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let compose = pipeline("compose");
        let to_rgba = pipeline("to_rgba");
        Gpu {
            device,
            queue,
            compose,
            to_rgba,
            cache: Mutex::new(GpuCache::default()),
        }
    }

    /// Composes `packed` over the atlas `pages`: the index framebuffer,
    /// `view.width × view.height` bytes, equal to `scene::compose`.
    pub fn compose(&self, packed: &Packed, pages: &[AtlasPage]) -> Result<Vec<u8>, GpuError> {
        Ok(self.run(packed, pages, None)?.0)
    }

    /// [`Gpu::compose`] plus the RGBA8 image through `palette` (equal to
    /// `scene::compose_rgba`). Returns `(indices, rgba)`.
    pub fn compose_rgba(
        &self,
        packed: &Packed,
        pages: &[AtlasPage],
        palette: &Palette,
    ) -> Result<(Vec<u8>, Vec<u8>), GpuError> {
        let (indices, rgba) = self.run(packed, pages, Some(palette))?;
        Ok((indices, rgba.unwrap_or_default()))
    }

    /// The RGBA8 image of the draw list `list` composed over the frame
    /// `frame` (its map table, base and clears), as the in-app node composes
    /// a display frame between ticks ([`Gpu::encode_over`]). Also returns
    /// the GPU time of the submitted work, waited for.
    pub fn compose_over(
        &self,
        frame: &Packed,
        list: &Packed,
        pages: &[AtlasPage],
        palette: &Palette,
    ) -> Result<(Vec<u8>, std::time::Duration), GpuError> {
        let atlas = self.upload_pages(pages);
        let inputs = self.frame_inputs(frame, Some(palette));
        self.queue.submit([]);
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Device(e.to_string()))?;
        let start = std::time::Instant::now();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let Some(rgba) =
            self.encode_over(&mut encoder, list, &atlas, pages.len() as u32, &inputs)?
        else {
            return Ok((Vec::new(), start.elapsed()));
        };
        self.queue.submit([encoder.finish()]);
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Device(e.to_string()))?;
        let took = start.elapsed();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let back = self.staging(&mut encoder, &rgba, list.pixel_count() as u64 * 4);
        self.queue.submit([encoder.finish()]);
        Ok((self.read(&back)?, took))
    }

    /// Records the dispatches of `packed` into `encoder` over a resident
    /// atlas (a [`ResidentAtlas`] holding `pages` pages) and returns the
    /// output buffers ([`Encoded`]; colour rows are `width × 4` bytes).
    /// Nothing is submitted or read back; `None` for an empty view.
    pub fn encode_rgba(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        packed: &Packed,
        atlas: &wgpu::Texture,
        pages: u32,
        palette: &Palette,
    ) -> Result<Option<Encoded>, GpuError> {
        self.encode_rgba_over(encoder, packed, atlas, pages, palette, None)
    }

    /// [`Gpu::encode_rgba`] composed over `base`, the index output
    /// ([`Encoded::indices`]) of the frame before, still on the GPU,
    /// instead of the packed base: the same pixels without reading them
    /// back first. `None`: the packed base. A `base` of another size than
    /// the view is refused.
    pub fn encode_rgba_over(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        packed: &Packed,
        atlas: &wgpu::Texture,
        pages: u32,
        palette: &Palette,
        base: Option<&wgpu::Buffer>,
    ) -> Result<Option<Encoded>, GpuError> {
        let Some(inputs) = self.prepare_over(packed, pages, palette, base)? else {
            return Ok(None);
        };
        let (indices, rgba) = self.encode_with(encoder, packed, atlas, &inputs, true);
        Ok(rgba.map(|rgba| Encoded {
            indices,
            rgba,
            inputs,
        }))
    }

    /// Composes `packed` into the index buffer only, skipping `to_rgba` and RGBA allocation.
    pub fn encode_indices_over(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        packed: &Packed,
        atlas: &wgpu::Texture,
        pages: u32,
        palette: &Palette,
        base: Option<&wgpu::Buffer>,
    ) -> Result<Option<(wgpu::Buffer, FrameInputs)>, GpuError> {
        let Some(inputs) = self.prepare_over(packed, pages, palette, base)? else {
            return Ok(None);
        };
        let (indices, _) = self.encode_with(encoder, packed, atlas, &inputs, false);
        Ok(Some((indices, inputs)))
    }

    fn prepare_over(
        &self,
        packed: &Packed,
        pages: u32,
        palette: &Palette,
        base: Option<&wgpu::Buffer>,
    ) -> Result<Option<FrameInputs>, GpuError> {
        if pages != packed.params.pages {
            return Err(GpuError::PageCount {
                pages: pages as usize,
                packed: packed.params.pages,
            });
        }
        if packed.pixel_count() == 0 {
            return Ok(None);
        }
        self.check_limits(packed, u64::from(pages))?;
        let inputs = match base {
            Some(base) => {
                let needed = packed.pixel_count() as u64 * 4;
                if base.size() != needed {
                    return Err(GpuError::Device(format!(
                        "a GPU base of {} bytes for a frame of {needed}",
                        base.size()
                    )));
                }
                self.frame_inputs_over(packed, Some(palette), base)
            }
            None => self.frame_inputs(packed, Some(palette)),
        };
        Ok(Some(inputs))
    }

    fn run(
        &self,
        packed: &Packed,
        pages: &[AtlasPage],
        palette: Option<&Palette>,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>), GpuError> {
        if pages.len() != packed.params.pages as usize {
            return Err(GpuError::PageCount {
                pages: pages.len(),
                packed: packed.params.pages,
            });
        }
        let pixels = packed.pixel_count() as u64;
        if pixels == 0 {
            return Ok((Vec::new(), palette.map(|_| Default::default())));
        }
        self.check_limits(packed, pages.len() as u64)?;
        let out_size = pixels * 4;
        let atlas = self.upload_pages(pages);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let (indices, rgba, _) = self.encode(&mut encoder, packed, &atlas, palette);
        let read_index = self.staging(&mut encoder, &indices, out_size);
        let read_rgba = rgba.map(|b| self.staging(&mut encoder, &b, out_size));
        self.queue.submit([encoder.finish()]);

        // One u32 per pixel holding 0..=255: keep the low byte.
        let index_bytes = self.read(&read_index)?;
        let out: Vec<u8> = index_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| w[0])
            .collect();
        let rgba = read_rgba.map(|b| self.read(&b)).transpose()?;
        Ok((out, rgba))
    }

    /// The device the compositor runs on.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The queue the compositor submits to.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// The atlas pages as a texture array, for a caller that composes
    /// more than one pass over them (tests of the native UI pass).
    pub fn upload_atlas(&self, pages: &[AtlasPage]) -> wgpu::Texture {
        self.upload_pages(pages)
    }

    /// Reads a buffer filled by submitted work back to the CPU.
    pub fn read_back(
        &self,
        encoder: wgpu::CommandEncoder,
        source: &wgpu::Buffer,
        size: u64,
    ) -> Result<Vec<u8>, GpuError> {
        let mut encoder = encoder;
        let staging = self.staging(&mut encoder, source, size);
        self.queue.submit([encoder.finish()]);
        self.read(&staging)
    }

    /// Uploads what every draw list over the frame `packed` shares: its
    /// map table, its base framebuffer and the palette.
    pub fn frame_inputs(&self, packed: &Packed, palette: Option<&Palette>) -> FrameInputs {
        self.inputs_with(packed, palette, None)
    }

    /// [`Gpu::frame_inputs`] with `base`, the previous frame's index
    /// output on the GPU (one pixel per word), as the base framebuffer.
    pub fn frame_inputs_over(
        &self,
        packed: &Packed,
        palette: Option<&Palette>,
        base: &wgpu::Buffer,
    ) -> FrameInputs {
        self.inputs_with(packed, palette, Some(base))
    }

    fn inputs_with(
        &self,
        packed: &Packed,
        palette: Option<&Palette>,
        gpu_base: Option<&wgpu::Buffer>,
    ) -> FrameInputs {
        FrameInputs {
            maps: self.maps_buffer(packed),
            base: match gpu_base {
                Some(base) => base.clone(),
                None => self.base_buffer(packed),
            },
            base_wide: gpu_base.is_some(),
            palette: palette.map(|palette| self.palette_buffer(palette)),
        }
    }

    fn maps_buffer(&self, packed: &Packed) -> wgpu::Buffer {
        const EMPTY_MAP: &[u8] = &[0; MAP_ROW_SIZE];
        if let Some(shared) = &packed.shared_maps {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached, buf)) = &cache.maps {
                if Arc::ptr_eq(cached, shared) {
                    return buf.clone();
                }
            }
            let contents = if shared.is_empty() {
                EMPTY_MAP
            } else {
                shared.as_ref()
            };
            let buf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("maps"),
                    contents,
                    usage: wgpu::BufferUsages::STORAGE,
                });
            cache.maps = Some((Arc::clone(shared), buf.clone()));
            return buf;
        }
        let slice = packed.maps_slice();
        let contents = if slice.is_empty() { EMPTY_MAP } else { slice };
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("maps"),
                contents,
                usage: wgpu::BufferUsages::STORAGE,
            })
    }

    fn palette_buffer(&self, palette: &Palette) -> wgpu::Buffer {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached, buf)) = &cache.palette {
            if cached == palette {
                return buf.clone();
            }
        }
        let mut words = [0u8; 256 * 4];
        for (dst, c) in words.as_chunks_mut::<4>().0.iter_mut().zip(&palette.colors) {
            *dst = [c.r, c.g, c.b, 255];
        }
        let buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("palette"),
                contents: &words,
                usage: wgpu::BufferUsages::STORAGE,
            });
        cache.palette = Some((palette.clone(), buf.clone()));
        buf
    }

    fn base_buffer(&self, packed: &Packed) -> wgpu::Buffer {
        if packed.base.is_empty() {
            // Shader reads one byte per pixel; size to the full view so it never reads OOB.
            let size = (packed.pixel_count().div_ceil(4).max(1) * 4) as u64;
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached_size, buf)) = &cache.zero_base {
                if *cached_size == size {
                    return buf.clone();
                }
            }
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("base"),
                size,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            cache.zero_base = Some((size, buf.clone()));
            return buf;
        }
        let base = packed.base_cow();
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("base"),
                contents: base.as_ref(),
                usage: wgpu::BufferUsages::STORAGE,
            })
    }

    fn scene_buffer(&self, size: u64) -> wgpu::Buffer {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_size, buf)) = &cache.scene {
            if *cached_size == size {
                return buf.clone();
            }
        }
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene"),
            size,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        cache.scene = Some((size, buf.clone()));
        buf
    }

    /// Records the dispatches of a draw list `packed` over a frame whose
    /// inputs were uploaded ([`Gpu::frame_inputs`] of that frame) and
    /// returns its RGBA image; `None` for an empty view. Nothing is read
    /// back: the frame's index framebuffer is not this draw list's to commit
    /// (`world_view::unit_motion`).
    pub fn encode_over(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        packed: &Packed,
        atlas: &wgpu::Texture,
        pages: u32,
        inputs: &FrameInputs,
    ) -> Result<Option<wgpu::Buffer>, GpuError> {
        if pages != packed.params.pages {
            return Err(GpuError::PageCount {
                pages: pages as usize,
                packed: packed.params.pages,
            });
        }
        if packed.pixel_count() == 0 || inputs.palette.is_none() {
            return Ok(None);
        }
        self.check_limits(packed, u64::from(pages))?;
        Ok(self.encode_with(encoder, packed, atlas, inputs, true).1)
    }

    /// Records the compose dispatch (and with a palette the RGBA one);
    /// returns the index buffer, the RGBA buffer and the frame's inputs. Limits are checked by the caller.
    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        packed: &Packed,
        atlas: &wgpu::Texture,
        palette: Option<&Palette>,
    ) -> (wgpu::Buffer, Option<wgpu::Buffer>, FrameInputs) {
        let inputs = self.frame_inputs(packed, palette);
        let (indices, rgba) = self.encode_with(encoder, packed, atlas, &inputs, palette.is_some());
        (indices, rgba, inputs)
    }

    /// [`Gpu::encode`] over uploaded frame inputs.
    fn encode_with(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        packed: &Packed,
        atlas: &wgpu::Texture,
        inputs: &FrameInputs,
        want_rgba: bool,
    ) -> (wgpu::Buffer, Option<wgpu::Buffer>) {
        let d = &self.device;
        let init = |label, contents: &[u8], usage| {
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        // The base's layout is the inputs' (which buffer is bound), so the
        // draw lists over one frame all read it the same way.
        let mut params_bytes = packed.params_bytes();
        let wide = BASE_WIDE_WORD * 4..BASE_WIDE_WORD * 4 + 4;
        params_bytes[wide].copy_from_slice(&u32::from(inputs.base_wide).to_le_bytes());
        let params = init("params", &params_bytes, wgpu::BufferUsages::UNIFORM);
        let items = init("items", &packed.items_bytes(), storage);
        let ranges = init("bin ranges", &packed.bin_ranges_bytes(), storage);
        let bin_items = init("bin items", &packed.bin_items_bytes(), storage);
        let out_size = packed.pixel_count() as u64 * 4;
        let output = |label, size| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: storage | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        let indices = output("indices", out_size);
        let scene = self.scene_buffer(out_size);
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        fn entry(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource }
        }
        let compose_group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("compose"),
            layout: &self.compose.get_bind_group_layout(0),
            entries: &[
                entry(0, params.as_entire_binding()),
                entry(1, items.as_entire_binding()),
                entry(2, ranges.as_entire_binding()),
                entry(3, bin_items.as_entire_binding()),
                entry(4, inputs.maps.as_entire_binding()),
                entry(5, wgpu::BindingResource::TextureView(&atlas_view)),
                entry(6, indices.as_entire_binding()),
                entry(9, inputs.base.as_entire_binding()),
                entry(10, scene.as_entire_binding()),
            ],
        });
        let groups = (
            packed.params.width.div_ceil(WORKGROUP),
            packed.params.height.div_ceil(WORKGROUP),
        );
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.compose);
            pass.set_bind_group(0, &compose_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        let rgba = if want_rgba {
            inputs.palette.as_ref().map(|palette| {
                let rgba = output("rgba", out_size);
                let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("to_rgba"),
                    layout: &self.to_rgba.get_bind_group_layout(0),
                    entries: &[
                        entry(0, params.as_entire_binding()),
                        entry(6, indices.as_entire_binding()),
                        entry(7, palette.as_entire_binding()),
                        entry(8, rgba.as_entire_binding()),
                        entry(10, scene.as_entire_binding()),
                    ],
                });
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&self.to_rgba);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(groups.0, groups.1, 1);
                drop(pass);
                rgba
            })
        } else {
            None
        };
        (indices, rgba)
    }

    fn check_limits(&self, packed: &Packed, pages: u64) -> Result<(), GpuError> {
        let limits = self.device.limits();
        let storage = limits.max_storage_buffer_binding_size;
        let sizes = [
            (
                "item buffer",
                (packed.items.len().max(1) * ITEM_SIZE) as u64,
            ),
            ("bin item buffer", packed.bin_items.len() as u64 * 4),
            ("map table buffer", packed.maps_slice().len() as u64),
            ("framebuffer", packed.pixel_count() as u64 * 4),
            (
                "base buffer",
                (packed.base.len().div_ceil(4).max(1) * 4) as u64,
            ),
        ];
        for (what, needed) in sizes {
            if needed > storage {
                return Err(GpuError::Limit {
                    what,
                    needed,
                    limit: storage,
                });
            }
        }
        let layers = u64::from(limits.max_texture_array_layers);
        if pages > layers {
            return Err(GpuError::Limit {
                what: "atlas pages",
                needed: pages,
                limit: layers,
            });
        }
        let groups = u64::from(limits.max_compute_workgroups_per_dimension);
        let needed = u64::from(
            packed
                .params
                .width
                .max(packed.params.height)
                .div_ceil(WORKGROUP),
        );
        if needed > groups {
            return Err(GpuError::Limit {
                what: "workgroups per dimension",
                needed,
                limit: groups,
            });
        }
        Ok(())
    }

    /// The pages as one R8Uint texture array ([`upload_atlas_pages`]).
    fn upload_pages(&self, pages: &[AtlasPage]) -> wgpu::Texture {
        upload_atlas_pages(&self.device, &self.queue, pages)
    }

    /// Brings the resident atlas up to `pages` and returns how many pages
    /// it wrote. Only pages that changed since the last call are written
    /// (a page the main world did not touch is the same shared page); the
    /// array grows with spare layers and shrinks when the page count drops
    /// below half its capacity. Rebuilding uploads every live page; otherwise
    /// a new frame set costs only the pages it was packed into.
    pub fn sync_atlas(
        &self,
        resident: &mut Option<ResidentAtlas>,
        pages: &[Arc<AtlasPage>],
    ) -> usize {
        let needed = pages.len() as u32;
        let limit = self.device.limits().max_texture_array_layers;
        let layers = atlas_layers(needed, limit);
        if resident.as_ref().is_none_or(|r| {
            needed > r.layers || (needed.saturating_mul(2) < r.layers && layers < r.layers)
        }) {
            *resident = Some(ResidentAtlas {
                texture: atlas_array(&self.device, layers),
                layers,
                held: Vec::new(),
                epoch: 0,
                version: 0,
                pages: needed,
            });
        }
        let Some(resident) = resident.as_mut() else {
            return 0;
        };
        let changed = changed_pages(&resident.held, pages);
        for &layer in &changed {
            write_atlas_page(
                &self.queue,
                &resident.texture,
                layer,
                &pages[layer as usize],
            );
        }
        resident.held = pages.to_vec();
        resident.pages = needed;
        changed.len()
    }

    fn encode_atlas_patches(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        batches: &[AtlasBatch],
        after_version: u64,
    ) -> usize {
        let (staging_bytes, copies) = pack_patch_staging(batches, after_version);
        if copies.is_empty() {
            return 0;
        }
        let staging = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("atlas patch staging"),
                contents: &staging_bytes,
                usage: wgpu::BufferUsages::COPY_SRC,
            });
        for copy in &copies {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: copy.offset,
                        bytes_per_row: Some(copy.stride),
                        rows_per_image: Some(copy.slot.h),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: copy.slot.x,
                        y: copy.slot.y,
                        z: copy.slot.page,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: copy.slot.w,
                    height: copy.slot.h,
                    depth_or_array_layers: 1,
                },
            );
        }
        copies.len()
    }

    /// Uploads incremental atlas slot patches into `resident` and returns the patch count.
    pub fn sync_atlas_patches(
        &self,
        resident: &mut Option<ResidentAtlas>,
        encoder: &mut wgpu::CommandEncoder,
        sync: &AtlasSync,
    ) -> usize {
        let limit = self.device.limits().max_texture_array_layers;
        let layers = atlas_layers(sync.pages, limit);

        if resident.as_ref().is_none_or(|r| r.epoch != sync.epoch) {
            let texture = atlas_array(&self.device, layers);
            let uploaded = self.encode_atlas_patches(encoder, &texture, &sync.batches, 0);
            sync.acked.store(sync.version, Ordering::Release);
            *resident = Some(ResidentAtlas {
                texture,
                layers,
                held: Vec::new(),
                epoch: sync.epoch,
                version: sync.version,
                pages: sync.pages,
            });
            return uploaded;
        }

        let Some(r) = resident.as_mut() else {
            return 0;
        };
        if sync.version <= r.version {
            return 0;
        }

        let need_resize =
            sync.pages > r.layers || (sync.pages.saturating_mul(2) < r.layers && layers < r.layers);
        if !need_resize {
            let uploaded = self.encode_atlas_patches(encoder, &r.texture, &sync.batches, r.version);
            sync.acked.store(sync.version, Ordering::Release);
            r.version = sync.version;
            r.pages = sync.pages;
            return uploaded;
        }

        let new_texture = atlas_array(&self.device, layers);
        let copy_layers = r.pages.min(sync.pages);
        if copy_layers > 0 {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &r.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &new_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: PAGE_SIZE,
                    height: PAGE_SIZE,
                    depth_or_array_layers: copy_layers,
                },
            );
        }

        let uploaded = self.encode_atlas_patches(encoder, &new_texture, &sync.batches, r.version);
        sync.acked.store(sync.version, Ordering::Release);
        r.texture = new_texture;
        r.layers = layers;
        r.version = sync.version;
        r.pages = sync.pages;
        uploaded
    }

    fn staging(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Buffer,
        size: u64,
    ) -> wgpu::Buffer {
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(source, 0, &buffer, 0, size);
        buffer
    }

    fn read(&self, buffer: &wgpu::Buffer) -> Result<Vec<u8>, GpuError> {
        let (tx, rx) = mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            // The receiver waits below; a send error cannot happen.
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError::Readback(e.to_string()))?;
        rx.recv()
            .map_err(|e| GpuError::Readback(e.to_string()))?
            .map_err(|e| GpuError::Readback(e.to_string()))?;
        let bytes = buffer.get_mapped_range(..).to_vec();
        buffer.unmap();
        Ok(bytes)
    }
}

/// The pages as one R8Uint texture array (layer = page), bytes
/// unchanged. No pages: one 1×1 zero layer that nothing reads. Used by
/// the compositor and by the front end's native UI pass.
pub fn upload_atlas_pages(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pages: &[AtlasPage],
) -> wgpu::Texture {
    let texture = atlas_array(device, pages.len() as u32);
    for (layer, page) in pages.iter().enumerate() {
        write_atlas_page(queue, &texture, layer as u32, page);
    }
    texture
}

/// An empty R8Uint texture array of `layers` atlas pages; no layers is
/// one 1×1 layer that nothing reads.
fn atlas_array(device: &wgpu::Device, layers: u32) -> wgpu::Texture {
    let side = if layers == 0 { 1 } else { PAGE_SIZE };
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("atlas"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers.max(1),
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StagedPatch {
    pub slot: AtlasSlot,
    pub offset: u64,
    pub stride: u32,
}

pub(super) fn pack_patch_staging(
    batches: &[AtlasBatch],
    after_version: u64,
) -> (Vec<u8>, Vec<StagedPatch>) {
    const ALIGN: usize = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
    let mut bytes = Vec::new();
    let mut copies = Vec::new();
    for batch in batches.iter().filter(|b| b.version > after_version) {
        for patch in batch.patches.iter() {
            let slot = patch.slot;
            if slot.is_empty() {
                continue;
            }
            let w = slot.w as usize;
            let h = slot.h as usize;
            debug_assert_eq!(patch.pixels.len(), w * h);
            let stride = w.div_ceil(ALIGN) * ALIGN;
            let offset = bytes.len() as u64;
            bytes.resize(bytes.len() + stride * h, 0);
            for row in 0..h {
                let src = row * w;
                let dst = offset as usize + row * stride;
                bytes[dst..dst + w].copy_from_slice(&patch.pixels[src..src + w]);
            }
            copies.push(StagedPatch {
                slot,
                offset,
                stride: stride as u32,
            });
        }
    }
    (bytes, copies)
}

/// Writes one page's bytes into layer `layer` of an atlas array.
fn write_atlas_page(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: u32, page: &AtlasPage) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &page.pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(PAGE_SIZE),
            rows_per_image: Some(PAGE_SIZE),
        },
        wgpu::Extent3d {
            width: PAGE_SIZE,
            height: PAGE_SIZE,
            depth_or_array_layers: 1,
        },
    );
}

/// The atlas texture array the render node keeps across frames, and the
/// pages it holds (shared with the main world, so a page that did not
/// change is the very same page).
pub struct ResidentAtlas {
    texture: wgpu::Texture,
    /// Layers the array has room for (at least the pages held).
    layers: u32,
    held: Vec<Arc<AtlasPage>>,
    epoch: u64,
    version: u64,
    pages: u32,
}

impl ResidentAtlas {
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// The pages the array holds (what the compositor is told).
    pub fn pages(&self) -> u32 {
        self.pages
    }
}

/// Layers to make for `needed` pages: half again plus a few spare, so a
/// growing atlas makes its array again only now and then. Growth room stops
/// at 64 layers (256 MiB) and the device's `limit`. At least `needed` layers
/// are returned so an invalid request is never silently truncated.
pub fn atlas_layers(needed: u32, limit: u32) -> u32 {
    if needed == 0 {
        return 0;
    }
    needed
        .saturating_add((needed / 2).max(4))
        .min(limit.min(64))
        .max(needed)
}

/// The layers whose page in `pages` is not the page `held` has there.
pub fn changed_pages(held: &[Arc<AtlasPage>], pages: &[Arc<AtlasPage>]) -> Vec<u32> {
    (0..pages.len())
        .filter(|&i| !held.get(i).is_some_and(|h| Arc::ptr_eq(h, &pages[i])))
        .map(|i| i as u32)
        .collect()
}
