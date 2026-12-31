//! The camera between simulation ticks, and the clock of every blend.
//!
//! The game moves its camera once a tick (25 or 60 times a second); the
//! display may show many more frames. [`SmoothCamera`] keeps where the last
//! two drawn ticks put the local player and the shake, and answers for any
//! moment between them how far the world on screen is from where the tick's
//! frame drew it ([`SmoothCamera::world_shift`]). `super::unit_motion` draws
//! the world that far back, with every unit at its own place between the
//! two ticks, so ground, walls and units move at display rate.
//!
//! The picture is one tick behind: at tick N it stands where tick N − 1 put
//! it and reaches N when N + 1 is due. Nothing runs ahead of the simulation.
//!
//! The world shift is taken from the blended player position by the same
//! rounding the camera uses, so the local player keeps its place on screen
//! to the pixel and still units keep their place on the ground.
//!
//! The game's own frame, its hashes and the simulation never read any of
//! this. Setting `D2GAMMA_SMOOTH=0` (or [`set_enabled`]) turns it off: every
//! display frame then shows the last tick's frame.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bevy::camera::visibility::RenderLayers;
use bevy::image::Image;
use bevy::prelude::*;

use crate::rules::camera::{moving_to_client, Camera as ViewCamera, FrameAnchor, UnitPosition};

use super::native_ui::{NativeUiMaterial, NativeUiQuad};
use super::node::ComposeJob;
use super::present::{WorldViewSprite, WorldViewState, WorldViewTarget, PRESENT_LAYER};
use super::sharp::SharpMaterial;
use super::unit_motion::blend;

/// A camera or unit step longer than this on either axis (frame pixels) is a
/// jump, not walking: it snaps. Running covers well under this per tick. It
/// is also how far beyond the frame's edges the world is drawn between ticks
/// ([`ViewCamera::with_margin`]), so a slide never shows an undrawn strip.
pub const SNAP_PX: i32 = 64;

/// Ticks the drawn frame may advance at once and still blend (a draw that
/// waited for the GPU skips a tick); more than this snaps.
pub const MAX_TICK_GAP: u64 = 2;

/// The picture blends between ticks once the display shows at least this
/// many frames per tick, and stops below [`BLEND_OFF`] (the gap keeps a
/// display rate near the threshold from switching back and forth). Below it
/// most display frames bring a new tick anyway.
pub const BLEND_ON: f32 = 1.4;
/// See [`BLEND_ON`].
pub const BLEND_OFF: f32 = 1.15;

/// How much of each new display frame interval goes into the smoothed one
/// ([`SmoothCamera::note_frame`]).
const FRAME_DT_WEIGHT: f32 = 0.1;

/// The first display frame interval counts as at most this long.
const FRAME_DT_MAX: f32 = 0.1;

static ENABLED: AtomicBool = AtomicBool::new(true);

/// Turns the drawing between ticks on or off.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether the picture may move between ticks: [`set_enabled`], and
/// `D2GAMMA_SMOOTH` is not `0`.
pub fn enabled() -> bool {
    static ENV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ENABLED.load(Ordering::Relaxed)
        && *ENV.get_or_init(|| std::env::var("D2GAMMA_SMOOTH").map_or(true, |v| v != "0"))
}

/// What decides where a drawn tick shows the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickView {
    /// The local player's 16.16 position, which the camera follows.
    player: (u32, u32),
    shake: (i32, i32),
    camera: ViewCamera,
}

impl TickView {
    pub fn new(anchor: FrameAnchor, camera: ViewCamera) -> Self {
        TickView {
            player: fixed(anchor.player),
            shake: anchor.shake,
            camera,
        }
    }
}

/// A position as 16.16 sub-tiles.
pub(super) fn fixed(at: UnitPosition) -> (u32, u32) {
    match at {
        UnitPosition::Moving { x16, y16 } => (x16, y16),
        UnitPosition::Static { sx, sy } => ((sx as u32) << 16, (sy as u32) << 16),
    }
}

/// The camera history and the time base of the blend.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct SmoothCamera {
    /// The server tick of the last drawn frame and what placed it.
    last: Option<(u64, Option<TickView>)>,
    /// When the last drawn tick was due (app time): the ticks run on a
    /// steady clock, but one is first seen up to a display frame late, so
    /// this follows the clock and not the frame that showed it
    /// ([`Self::due`]).
    at: Duration,
    /// How long the blend takes: the game's tick period times the ticks
    /// the last drawn tick moved on (at most [`MAX_TICK_GAP`]).
    span: Duration,
    rate: d2_sim::tick::TickRate,
    /// What placed the tick before, when the step from it is blended.
    from: Option<TickView>,
    /// The start of the last display frame ([`Self::note_frame`]) and of
    /// the one before.
    frame_at: Option<Duration>,
    frame_before: Option<Duration>,
    /// The display frame interval, smoothed, in seconds.
    frame_dt: Option<f32>,
    /// Whether the picture blends between ticks ([`BLEND_ON`]).
    blending: bool,
}

impl SmoothCamera {
    /// Notes the drawn frame of `tick`, placed by `view`, seen at `now`.
    /// A tick seen again changes nothing.
    pub fn observe(&mut self, tick: u64, view: Option<TickView>, now: Duration) {
        if self.last.is_some_and(|(t, _)| t == tick) {
            return;
        }
        let gap = self.last.map_or(0, |(t, _)| tick.wrapping_sub(t));
        let blends = (1..=MAX_TICK_GAP).contains(&gap);
        self.from = match (self.last.and_then(|(_, v)| v), view) {
            (Some(from), Some(to)) if blends && steps(&from, &to) => Some(from),
            _ => None,
        };
        let period = Duration::from_secs_f64(1.0 / f64::from(self.rate.hz()));
        self.at = if blends {
            self.due(self.at + period * gap as u32, now)
        } else {
            now
        };
        self.span = period * gap.clamp(1, MAX_TICK_GAP) as u32;
        self.last = Some((tick, view));
    }

    /// When a tick first seen at `now` was due: `expected`, one period
    /// after the tick before, held between the display frame before (which
    /// did not show it yet) and `now`. With the display and the tick clock
    /// steady this settles on the tick clock.
    fn due(&self, expected: Duration, now: Duration) -> Duration {
        let earliest = self.frame_before.unwrap_or(now).min(now);
        expected.clamp(earliest, now)
    }

    /// Notes a display frame starting at `now`: the smoothed frame
    /// interval, and from it whether the picture blends between ticks.
    pub fn note_frame(&mut self, now: Duration) {
        // One long frame counts as at most twice the usual one, so a hitch
        // does not switch the blend off.
        let longest = self.frame_dt.map_or(FRAME_DT_MAX, |dt| dt * 2.0);
        let dt = self
            .frame_at
            .map(|at| now.saturating_sub(at).as_secs_f32().min(longest));
        self.frame_before = self.frame_at;
        self.frame_at = Some(now);
        // A frame at the same time (a fixed display clock's first frame)
        // says nothing about the rate.
        let Some(dt) = dt.filter(|&dt| dt > 0.0) else {
            return;
        };
        let smoothed = match self.frame_dt {
            Some(old) => old + (dt - old) * FRAME_DT_WEIGHT,
            None => dt,
        };
        self.frame_dt = Some(smoothed);
        let per_tick = 1.0 / (self.rate.hz() as f32 * smoothed);
        if per_tick >= BLEND_ON {
            self.blending = true;
        } else if per_tick < BLEND_OFF {
            self.blending = false;
        }
    }

    /// Whether the picture blends between ticks: the display shows clearly
    /// more frames than there are ticks ([`BLEND_ON`]).
    pub fn blends(&self) -> bool {
        self.blending
    }

    /// How far the display has come from the previous tick to the current
    /// one at `now`: 0 when the tick was due, 1 once the blend span has
    /// passed.
    pub fn alpha(&self, now: Duration) -> f32 {
        let span = self.span.max(Duration::from_millis(1));
        (now.saturating_sub(self.at).as_secs_f32() / span.as_secs_f32()).clamp(0.0, 1.0)
    }

    /// How far the world on screen is from where the tick's frame drew it
    /// at blend fraction `alpha`, in whole frame pixels.
    pub fn world_shift(&self, alpha: f32) -> IVec2 {
        let (Some(from), Some((_, Some(to)))) = (self.from, self.last) else {
            return IVec2::ZERO;
        };
        let (x, y) = blend(from.player, to.player, alpha);
        let (at, end) = (moving_to_client(x, y), {
            moving_to_client(to.player.0, to.player.1)
        });
        IVec2::new(end.x - at.x, end.y - at.y) + self.player_shift(alpha)
    }

    /// The same for the local player, which the camera holds in place: only
    /// the part of the shake not shown yet.
    pub fn player_shift(&self, alpha: f32) -> IVec2 {
        let (Some(from), Some((_, Some(to)))) = (self.from, self.last) else {
            return IVec2::ZERO;
        };
        let rest = |f: i32, t: i32| ((t - f) as f32 * (1.0 - alpha)).round() as i32;
        IVec2::new(
            rest(from.shake.0, to.shake.0),
            rest(from.shake.1, to.shake.1),
        )
    }
}

/// Whether the step from `from` to `to` is walking under the same view, not
/// a jump or a panel that moved the picture aside.
fn steps(from: &TickView, to: &TickView) -> bool {
    let (a, b) = (&from.camera, &to.camera);
    a.size == b.size
        && a.view == b.view
        && (b.unit.x - a.unit.x).abs() <= SNAP_PX
        && (b.unit.y - a.unit.y).abs() <= SNAP_PX
}

/// Notes each display frame (the display rate) and each new drawn tick
/// and what placed it: the time base of the camera's blend and of the
/// units' (`super::unit_motion`).
pub(crate) fn observe_camera(
    mut smooth: ResMut<SmoothCamera>,
    state: Res<WorldViewState>,
    time: Res<Time<Real>>,
    bridge: Option<Res<crate::bridge::BridgeResource>>,
) {
    smooth.rate = bridge
        .as_ref()
        .map_or(d2_sim::tick::TickRate::BASE, |b| b.0.world().tick_rate);
    smooth.note_frame(time.elapsed());
    if let Some(last) = &state.last {
        let camera = *state.camera.read().unwrap_or_else(|e| e.into_inner());
        let view = state.anchor.zip(camera).map(|(a, c)| TickView::new(a, c));
        smooth.observe(last.server_tick, view, time.elapsed());
    }
}

/// Presents the frame with the native UI pass's UI over it, when the
/// presented job has the pass (`super::native_ui`): one quad on the
/// frame's place, drawn over it, with the scene (the frame without its UI)
/// and the UI on top. Hidden when the job has no pass: the frame then
/// carries its own UI.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn present_native(
    mut commands: Commands,
    target: Option<Res<WorldViewTarget>>,
    job: Option<Res<ComposeJob>>,
    images: Res<Assets<Image>>,
    (meshes, sharp, natives): (
        Option<ResMut<Assets<Mesh>>>,
        Option<Res<Assets<SharpMaterial>>>,
        Option<ResMut<Assets<NativeUiMaterial>>>,
    ),
    main: Query<
        (&Transform, &MeshMaterial2d<SharpMaterial>),
        (With<WorldViewSprite>, Without<NativeUiQuad>),
    >,
    mut quads: Query<
        (
            &MeshMaterial2d<NativeUiMaterial>,
            &mut Transform,
            &mut Visibility,
        ),
        With<NativeUiQuad>,
    >,
) {
    let ui = job.as_ref().and_then(|j| j.ui.clone());
    let Some(ui) = ui else {
        for (_, _, mut visibility) in &mut quads {
            visibility.set_if_neq(Visibility::Hidden);
        }
        return;
    };
    let (Some(target), Some(mut meshes), Some(sharp), Some(mut natives)) =
        (target, meshes, sharp, natives)
    else {
        return;
    };
    let Ok((main_at, main_material)) = main.get(target.sprite) else {
        return;
    };
    let Some((frame, scale)) = sharp
        .get(&main_material.0)
        .map(|m| (m.frame.clone(), m.scale))
    else {
        return;
    };
    let Some(size) = images.get(&target.image).map(|i| i.size()) else {
        return;
    };
    let want = NativeUiMaterial {
        frame,
        cover: ui.cover.clone(),
        add: ui.add.clone(),
        scale,
        flags: Vec4::new(
            0.0,
            if super::post::options().on() {
                1.0
            } else {
                0.0
            },
            0.0,
            0.0,
        ),
    };
    let mut at = *main_at;
    at.translation.z = 3.0;
    if quads.is_empty() {
        let quad = meshes.add(Rectangle::new(size.x as f32, size.y as f32));
        commands.spawn((
            Mesh2d(quad),
            MeshMaterial2d(natives.add(want)),
            at,
            Visibility::Inherited,
            NativeUiQuad,
            RenderLayers::layer(PRESENT_LAYER),
            crate::app::session::GameEntity,
        ));
        return;
    }
    for (material, mut transform, mut visibility) in &mut quads {
        visibility.set_if_neq(Visibility::Inherited);
        if *transform != at {
            *transform = at;
        }
        // Touching a material re-uploads it: only on a change.
        let same = natives.get(&material.0).is_some_and(|m| {
            m.frame == want.frame
                && m.cover == want.cover
                && m.add == want.add
                && m.scale == want.scale
                && m.flags == want.flags
        });
        if !same {
            if let Some(mut m) = natives.get_mut(&material.0) {
                *m = want.clone();
            }
        }
    }
}

#[cfg(test)]
#[path = "smooth_tests.rs"]
mod tests;
