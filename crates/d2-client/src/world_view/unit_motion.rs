//! The picture between ticks: the ground, the walls, players, monsters and
//! missiles glide from where one drawn tick put them to where the next one
//! did, at display rate, while the game logic and the game frame stay at
//! the tick rate.
//!
//! The motion comes only from the simulation's own positions: at every
//! drawn tick the world view notes each moving unit's fixed-point position
//! as the client keeps it (the 16.16 sub-tile position of a moving unit,
//! or the 16.16 point a client missile is drawn at), and [`UnitMotion`]
//! keeps the previous and the current one. Between ticks a unit is drawn
//! at the blend of the two, taken in fixed point and turned into client
//! pixels like any position. The camera's own blend
//! ([`SmoothCamera::world_shift`]) uses the same fraction, so the ground and
//! the units move in step. Nothing runs ahead of the last tick.
//!
//! The picture blends only while the display shows clearly more frames than
//! there are ticks ([`super::smooth::BLEND_ON`]). At a lower display rate
//! nearly every frame brings a new tick, and the tick's frame is shown.
//!
//! On a display frame the tick's world draw list, built a margin wider than
//! the frame ([`super::feed::build_frame_and_margin`]), is copied with every item
//! moved ([`Carry`]) and composed into the presented image. That compose
//! never commits: the persistent game frame and the tick frames stay exactly
//! as they were. Because the whole list is composed again, a wall in front
//! of the player hides exactly what it covers at that moment.
//!
//! The UI is drawn over it: the panels stay on screen, and the labels that
//! belong to a place in the world move with it. It follows the pointer
//! between ticks too ([`UiLayer`]).
//!
//! A unit snaps (draws at its tick position) when it has no previous
//! position (it just appeared), when a placement moved it (a teleport,
//! [`crate::bridge::ClientUnit::placements`]), when it entered or left the
//! map, when its step is longer than [`super::smooth::SNAP_PX`] on either
//! axis, and when ticks were missed. A room crossing while walking is a
//! step like any other.
//!
//! [`Shown`] says how the picture on screen differs from the tick's frame:
//! the pointer is tested against what it shows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::math::IVec2;
use bevy::prelude::*;

use crate::bridge::world::{ClientWorld, UnitKey, MISSILE, MONSTER, PLAYER, VIEW_CLIENT_BIT};
use crate::gpu_compositor::ui_pass::UiPlacement;
use crate::gpu_compositor::Packed;
use crate::rules::camera::{moving_to_client, ClientPos};
use crate::scene::order::pass;
use crate::scene::{DrawItem, ItemTag, Rect};
use crate::ui::ui_space::UiSpace;
use crate::ui::UiDraw;

use super::feed::ViewFeed;
use super::native_ui::NativeUiTargets;
use super::node::{ComposeJob, MotionJob};
use super::present::{WorldViewGpu, WorldViewState};
use super::smooth::{fixed, SmoothCamera, MAX_TICK_GAP, SNAP_PX};

/// Whether units of `key`'s type move between ticks: players, monsters
/// and missiles. Objects, items and tiles stand still.
pub fn moves(key: UnitKey) -> bool {
    matches!(key.unit_type, PLAYER | MONSTER | MISSILE)
}

/// Where a drawn tick showed a moving unit, as the world view noted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// The unit (its view key: a client-made unit has the client bit).
    pub key: UnitKey,
    /// Its position: 16.16 fixed sub-tiles, from the simulation.
    pub pos: (u32, u32),
    /// The unit's placement count: a change is a teleport.
    pub placements: u32,
    /// Whether the unit is on the map (in a room).
    pub on_map: bool,
}

/// One unit's last two drawn positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Track {
    /// The 16.16 position at the previous drawn tick, when the step from
    /// it is blended; `None`: the unit snaps.
    prev: Option<(u32, u32)>,
    seen: Seen,
}

/// The previous and current position of every moving unit of the last
/// two drawn ticks.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct UnitMotion {
    /// The server tick of the last drawn frame.
    tick: Option<u64>,
    tracks: BTreeMap<UnitKey, Track>,
}

impl UnitMotion {
    /// Notes the moving units of the drawn frame of `tick`. A tick seen
    /// again changes nothing. Units not seen this tick are forgotten.
    pub fn observe(&mut self, tick: u64, seen: impl IntoIterator<Item = Seen>) {
        if self.tick == Some(tick) {
            return;
        }
        let gap = self.tick.map_or(0, |t| tick.wrapping_sub(t));
        let blends = (1..=MAX_TICK_GAP).contains(&gap);
        let mut tracks = BTreeMap::new();
        for s in seen {
            let prev = self
                .tracks
                .get(&s.key)
                .filter(|_| blends)
                .and_then(|old| step_from(&old.seen, &s));
            tracks.insert(s.key, Track { prev, seen: s });
        }
        self.tracks = tracks;
        self.tick = Some(tick);
    }

    /// How far `key`'s items move from where the tick frame drew them, at
    /// blend fraction `alpha` (0 right after the tick, 1 at the next):
    /// the client pixels of the blended 16.16 position less those of the
    /// tick's, so in whole frame pixels. Zero for a unit that snaps or is
    /// not tracked.
    pub fn shift(&self, key: UnitKey, alpha: f32) -> IVec2 {
        let Some(t) = self.tracks.get(&key) else {
            return IVec2::ZERO;
        };
        let Some(prev) = t.prev else {
            return IVec2::ZERO;
        };
        let at = blend(prev, t.seen.pos, alpha);
        let (from, to) = (client(at), client(t.seen.pos));
        IVec2::new(from.x - to.x, from.y - to.y)
    }

    /// Whether any tracked unit has a step to blend.
    pub fn moving(&self) -> bool {
        self.tracks.values().any(|t| t.prev.is_some())
    }
}

/// The client pixels of a 16.16 position.
fn client((x, y): (u32, u32)) -> ClientPos {
    moving_to_client(x, y)
}

/// The 16.16 position at blend fraction `alpha` from `prev` (0) to `cur`
/// (1), rounded to the nearest fixed-point step.
pub(super) fn blend(prev: (u32, u32), cur: (u32, u32), alpha: f32) -> (u32, u32) {
    let rest = f64::from(1.0 - alpha.clamp(0.0, 1.0));
    let mix = |p: u32, c: u32| {
        let d = (i64::from(p) - i64::from(c)) as f64 * rest;
        (i64::from(c) + d.round() as i64) as u32
    };
    (mix(prev.0, cur.0), mix(prev.1, cur.1))
}

/// The previous position `old` when the step to `new` blends, else `None`.
fn step_from(old: &Seen, new: &Seen) -> Option<(u32, u32)> {
    if old.placements != new.placements || !old.on_map || !new.on_map {
        return None;
    }
    let (a, b) = (client(old.pos), client(new.pos));
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let still = old.pos == new.pos;
    (dx.abs() <= SNAP_PX && dy.abs() <= SNAP_PX && !still).then_some(old.pos)
}

/// Where the drawn frame showed each of its moving units (the distinct
/// units of `movers`), from the simulation's fixed-point positions as the
/// client keeps them: a client missile's drawn 16.16 point, else the
/// unit's position from the feed (the 16.16 position of a moving unit). A
/// unit the world or the feed no longer places is left out (it snaps).
pub fn seen_of(
    world: &ClientWorld,
    feed: &(impl ViewFeed + ?Sized),
    keys: impl IntoIterator<Item = UnitKey>,
) -> Vec<Seen> {
    let keys: BTreeSet<UnitKey> = keys.into_iter().collect();
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let client_made = key.guid & VIEW_CLIENT_BIT != 0;
        if key.unit_type == MISSILE && client_made {
            let real = UnitKey::new(key.unit_type, key.guid & !VIEW_CLIENT_BIT);
            if let Some(m) = world.objclient.missiles.get(&real) {
                out.push(Seen {
                    key,
                    pos: m.drawn_at.unwrap_or(m.pos),
                    placements: 0,
                    on_map: true,
                });
            }
            continue;
        }
        let Some(unit) = world.view_unit(&key) else {
            continue;
        };
        let Ok(at) = feed.unit_position(&unit) else {
            continue;
        };
        out.push(Seen {
            key,
            pos: fixed(at),
            placements: unit.placements,
            on_map: client_made || world.room_units.room_of(key).is_some(),
        });
    }
    out
}

/// How an item of the picture between ticks moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carry {
    /// Fixed on screen: a level's backdrop, the fade, the automap.
    Screen,
    /// With the ground.
    World,
    /// With a moving unit (its body, shadow and overlays).
    Unit(UnitKey),
}

/// How `item` moves; `movers` names the moving unit of a draw slot
/// ([`super::WorldFrame::movers`]).
pub fn carry(item: &DrawItem, movers: &BTreeMap<u64, UnitKey>) -> Carry {
    let of = item.key.pass();
    if of <= pass::LEVEL_BACKGROUND || of >= pass::SCREEN_FADE {
        return Carry::Screen;
    }
    match movers.get(&item.key.slot()) {
        Some(&key) => Carry::Unit(key),
        None => Carry::World,
    }
}

/// `item` moved by `d` in the frame's draw list between ticks. A tile's
/// clip is a part of the tile (culled wall blocks, a lit block) and moves
/// with it, then `tiles`, the frame's own tile clip, cuts it; any other
/// item, an image of `size`, is cut by the frame alone. `None`: nothing of
/// it is left.
pub fn moved(
    item: &DrawItem,
    size: (u32, u32),
    d: IVec2,
    tiles: Rect,
    frame: Rect,
) -> Option<DrawItem> {
    let mut out = *item;
    out.x += d.x;
    out.y += d.y;
    out.clip = if matches!(item.tag, ItemTag::Tile { .. }) {
        let c = item.clip;
        Rect::new(c.x + d.x, c.y + d.y, c.width, c.height).intersect(&tiles)?
    } else {
        Rect::new(out.x, out.y, size.0, size.1).intersect(&frame)?;
        frame
    };
    if let Some(g) = item.shade.gradient() {
        out.shade = item.shade.with_gradient(crate::scene::LightGradient {
            x: g.x + d.x,
            y: g.y + d.y,
            ..*g
        });
    }
    Some(out)
}

/// The last tick frame handed to the GPU, kept for the display frames
/// until the next one.
#[derive(Resource, Clone)]
pub struct TickFrame {
    /// The server tick it shows.
    pub tick: u64,
    /// Its [`super::node::ComposeJob::seq`].
    pub seq: u64,
    /// [`super::GpuAtlas::restarts`] when it was packed: its frames are in
    /// the atlas until that starts over.
    pub atlas_restarts: u64,
    /// The frame's draw list.
    pub items: Arc<Vec<DrawItem>>,
    pub packed: Arc<Packed>,
    /// Its moving units' positions ([`seen_of`]).
    pub seen: Vec<Seen>,
    /// The world a margin wider than the frame, in draw order, with the
    /// frame's untagged UI items (the automap); `None`: the picture does
    /// not move this tick.
    pub wide: Option<Arc<Vec<(DrawItem, Carry)>>>,
    /// The local player, which the camera holds in place.
    pub local: Option<UnitKey>,
    /// The frame's clip of map tiles, and of everything else.
    pub tiles: Rect,
    pub frame: Rect,
    /// Where the native UI pass draws and into which images, when it runs.
    pub ui: Option<(UiPlacement, NativeUiTargets)>,
}

/// The picture's items that move between ticks ([`TickFrame::wide`]): the
/// world of `wide` ([`super::feed::build_frame_and_margin`]) with what the frame alone
/// draws (`base`: the backdrop, the weather, particles, the fade).
pub fn wide_items(
    wide: super::WorldFrame,
    base: &[DrawItem],
    frames: &crate::frames::FrameStore,
    frame: Rect,
) -> Vec<(DrawItem, Carry)> {
    let sky = [pass::UNIDENTIFIED_4, pass::UNIDENTIFIED_9];
    // A lightning flash fills the frame: moving it would bare an edge.
    let fills = |i: &DrawItem| {
        frames
            .frame(i.frame)
            .is_some_and(|f| f.width * 2 > frame.width)
    };
    let of_frame = base.iter().filter(|i| {
        let of = i.key.pass();
        of <= pass::LEVEL_BACKGROUND || sky.contains(&of) || of == pass::SCREEN_FADE
    });
    let mut out: Vec<(DrawItem, Carry)> = of_frame
        .filter(|i| !super::native_ui::is_ui(i))
        .map(|i| match carry(i, &BTreeMap::new()) {
            Carry::World if fills(i) => (*i, Carry::Screen),
            of => (*i, of),
        })
        .collect();
    out.extend(rain_beside(base, frames, frame).map(|i| (i, Carry::World)));
    out.extend(wide.items.iter().map(|i| (*i, carry(i, &wide.movers))));
    out.sort_by_key(|(i, _)| i.key);
    out
}

/// The rain and snow in the margin beside `frame`: a drop that leaves the
/// frame on one side comes back on the other, so the margin shows the drops
/// of the opposite edge.
fn rain_beside<'a>(
    base: &'a [DrawItem],
    frames: &'a crate::frames::FrameStore,
    frame: Rect,
) -> impl Iterator<Item = DrawItem> + 'a {
    let width = frame.width as i32;
    base.iter()
        .filter(|i| i.key.pass() == pass::UNIDENTIFIED_9)
        .filter_map(move |i| {
            let x = match i.x - frame.x {
                x if x < SNAP_PX => i.x + width,
                x if x >= width - SNAP_PX => i.x - width,
                _ => return None,
            };
            super::weather_view::is_line_pixel(frames, i.frame).then_some(DrawItem { x, ..*i })
        })
}

/// The UI's draw items as they are now: the tick frame's own, or the ones a
/// later pass laid out when the UI changed before the next tick (the
/// pointer moved onto a button).
#[derive(Resource, Clone, Default)]
pub struct UiLayer {
    /// Counts the changes.
    rev: u64,
    /// The items in draw order; those of the UI's draws are tagged with the
    /// draw's index.
    items: Vec<DrawItem>,
    /// The draws the items were made from.
    draws: Vec<UiDraw>,
    /// By draw index: what the draw moves with.
    carry: Vec<Carry>,
    /// By draw index: laid out on the UI's frame ([`UiSpace`]).
    in_ui: Vec<bool>,
}

impl UiLayer {
    /// The UI of a tick's frame with the draw list `items`.
    pub fn set(
        &mut self,
        items: &[DrawItem],
        draws: &[UiDraw],
        carry: Vec<Carry>,
        in_ui: Vec<bool>,
    ) {
        self.rev += 1;
        self.items.clear();
        self.items
            .extend(items.iter().filter(|i| super::native_ui::is_ui(i)));
        self.draws.clear();
        self.draws.extend_from_slice(draws);
        (self.carry, self.in_ui) = (carry, in_ui);
    }

    /// The UI as a pass between ticks laid it out. Art drawn for the first
    /// time goes into the atlas; when it does not fit, the change waits for
    /// the next tick's frame, which may start the atlas over.
    pub(super) fn refresh(
        &mut self,
        ui: super::ui_bind::UiFrame,
        rules: &(impl super::ui_bind::UiRules + ?Sized),
        assets: &super::ViewAssets,
        atlas: &mut super::GpuAtlas,
    ) -> std::result::Result<(), super::ViewError> {
        if ui.draws == self.draws && ui.carry == self.carry {
            return Ok(());
        }
        let mut items: Vec<DrawItem> = self
            .items
            .iter()
            .filter(|i| !matches!(i.tag, ItemTag::Ui(_)))
            .copied()
            .collect();
        super::ui_bind::ui_items(&ui.draws, rules, assets, &mut items)?;
        if !atlas.add(&assets.frames, &items)? {
            return Ok(());
        }
        crate::scene::order(&mut items);
        self.rev += 1;
        self.items = items;
        (self.draws, self.carry, self.in_ui) = (ui.draws, ui.carry, ui.in_ui_space);
        Ok(())
    }

    /// The items with every draw that belongs to the world where `shown`
    /// has it.
    fn moved(&self, shown: &Shown, space: UiSpace) -> Vec<DrawItem> {
        let on_ui = |v: i32, frame: i32, ui: i32| {
            (f64::from(v) * f64::from(ui) / f64::from(frame.max(1))).round() as i32
        };
        let mut out = self.items.clone();
        for item in &mut out {
            let ItemTag::Ui(i) = item.tag else { continue };
            let i = i as usize;
            let mut d = match self.carry.get(i) {
                Some(Carry::World) => shown.world,
                Some(Carry::Unit(key)) => shown.unit(*key),
                Some(Carry::Screen) | None => continue,
            };
            if self.in_ui.get(i) == Some(&true) {
                d.x = on_ui(d.x, space.frame.width, space.ui.width);
                d.y = on_ui(d.y, space.frame.height, space.ui.height);
            }
            item.x += d.x;
            item.y += d.y;
        }
        out
    }

    /// Whether any draw moves between ticks.
    fn moves(&self) -> bool {
        self.carry.iter().any(|c| *c != Carry::Screen)
    }
}

/// How the picture on screen differs from the last tick's frame. The
/// default is that frame itself.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct Shown {
    /// How far the ground is from where the frame drew it.
    pub world: IVec2,
    /// How far each moving unit is, where that differs from the ground.
    pub units: BTreeMap<UnitKey, IVec2>,
    /// Whether the picture blends between ticks now.
    pub blends: bool,
}

impl Shown {
    /// How far `key` is from where the tick's frame drew it.
    pub fn unit(&self, key: UnitKey) -> IVec2 {
        self.units.get(&key).copied().unwrap_or(self.world)
    }

    /// The picture at blend fraction `alpha` of the units `seen`.
    pub fn at(
        smooth: &SmoothCamera,
        motion: &UnitMotion,
        local: Option<UnitKey>,
        alpha: f32,
    ) -> Shown {
        let world = smooth.world_shift(alpha);
        let mut units: BTreeMap<UnitKey, IVec2> = motion
            .tracks
            .keys()
            .map(|&k| (k, motion.shift(k, alpha) + world))
            .collect();
        if let Some(k) = local {
            units.insert(k, smooth.player_shift(alpha));
        }
        units.retain(|_, d| *d != world);
        Shown {
            world,
            units,
            blends: true,
        }
    }
}

/// Where a display frame at `now` draws the world: `None` where the tick
/// put it (the tick frame itself is presented), or the blend fraction
/// between the previous and the current tick. While the picture blends this
/// is the same on every frame, a tick frame included, so nothing ever steps
/// back from the tick position to the blend.
pub fn frame_motion(smooth: &SmoothCamera, now: std::time::Duration) -> Option<f32> {
    (super::smooth::enabled() && smooth.blends()).then(|| smooth.alpha(now))
}

/// Fills `out` with the draw list of the picture `shown`, without the UI.
pub fn between_into(
    tick: &TickFrame,
    wide: &[(DrawItem, Carry)],
    shown: &Shown,
    frames: &crate::frames::FrameStore,
    out: &mut Vec<DrawItem>,
) {
    out.clear();
    out.reserve(wide.len());
    for (item, carry) in wide {
        let next = match *carry {
            Carry::Screen => Some(*item),
            Carry::World => frames.frame(item.frame).and_then(|f| {
                moved(
                    item,
                    (f.width, f.height),
                    shown.world,
                    tick.tiles,
                    tick.frame,
                )
            }),
            Carry::Unit(key) => frames.frame(item.frame).and_then(|f| {
                moved(
                    item,
                    (f.width, f.height),
                    shown.unit(key),
                    tick.tiles,
                    tick.frame,
                )
            }),
        };
        if let Some(item) = next {
            out.push(item);
        }
    }
}

/// The draw list of the picture `shown`, without the UI.
pub fn between(
    tick: &TickFrame,
    wide: &[(DrawItem, Carry)],
    shown: &Shown,
    frames: &crate::frames::FrameStore,
) -> Vec<DrawItem> {
    let mut out = Vec::with_capacity(wide.len());
    between_into(tick, wide, shown, frames, &mut out);
    out
}

/// What the presented image was last composed with: the tick job's `seq`,
/// the picture and the UI's `rev`.
type Composed = (u64, Shown, u64);

/// On every display frame: notes a new tick frame's units, and while the
/// picture blends ([`frame_motion`]) hands the node a [`MotionJob`] whenever
/// something moved a whole pixel or the UI changed since the image was last
/// composed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compose_motion(
    mut commands: Commands,
    mut motion: ResMut<UnitMotion>,
    mut shown: ResMut<Shown>,
    smooth: Res<SmoothCamera>,
    tick: Option<Res<TickFrame>>,
    gpu: Option<ResMut<WorldViewGpu>>,
    state: Res<WorldViewState>,
    ui: Res<UiLayer>,
    job: Option<Res<ComposeJob>>,
    time: Res<Time<Real>>,
    mut composed: Local<Option<Composed>>,
    mut seq: Local<u64>,
    mut items_buf: Local<Vec<DrawItem>>,
) -> Result {
    let (Some(tick), Some(mut gpu), Some(job)) = (tick, gpu, job) else {
        shown.set_if_neq(Shown::default());
        return Ok(());
    };
    if tick.is_changed() {
        motion.observe(tick.tick, tick.seen.iter().copied());
        *composed = Some((tick.seq, Shown::default(), ui.rev));
    }
    let held = tick.atlas_restarts == gpu.atlas.restarts();
    let (Some(alpha), Some(wide), true) = (frame_motion(&smooth, time.elapsed()), &tick.wide, held)
    else {
        shown.set_if_neq(Shown::default());
        return Ok(());
    };
    let now = Shown::at(&smooth, &motion, tick.local, alpha);
    let still = |s: &Shown| s.world == IVec2::ZERO && s.units.is_empty();
    let (same_world, same_ui) = composed.as_ref().map_or((false, false), |(seq, was, rev)| {
        let world = *seq == tick.seq && ((still(was) && still(&now)) || *was == now);
        let labels = !ui.moves() || *was == now;
        (world, *seq == tick.seq && *rev == ui.rev && labels)
    });
    if same_world && same_ui {
        shown.set_if_neq(now);
        return Ok(());
    }
    let space = crate::ui::ui_space::current();
    let assets = &state.assets;
    between_into(&tick, wide, &now, &assets.frames, &mut items_buf);
    let ui_job = match &tick.ui {
        Some((place, targets)) => {
            let gpu = &mut *gpu;
            (!same_ui)
                .then(|| {
                    super::native_ui::ui_job(
                        &ui.moved(&now, space),
                        &tick.packed,
                        assets,
                        gpu.atlas.slots(),
                        *place,
                        &mut gpu.ui_tables,
                        super::ui_art::current(),
                        targets,
                        space,
                        &ui.in_ui,
                    )
                })
                .transpose()?
        }
        None => {
            items_buf.extend(ui.moved(&now, space));
            crate::scene::order(&mut items_buf);
            None
        }
    };
    let packed = tick.packed.with_items_direct(
        &items_buf,
        &assets.frames,
        gpu.atlas.slots(),
        &assets.maps,
    )?;
    let (atlas, _) = gpu.hand_over();
    *seq += 1;
    commands.insert_resource(MotionJob {
        seq: *seq,
        tick_seq: tick.seq,
        packed: Arc::new(packed),
        atlas,
        target: job.target.clone(),
        ui: ui_job,
    });
    *composed = Some((tick.seq, now.clone(), ui.rev));
    shown.set_if_neq(now);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{DrawKey, FrameId};

    const A: UnitKey = UnitKey::new(1, 7);
    const B: UnitKey = UnitKey::new(3, 7);

    /// A 16.16 position whose client pixels are `(x, y + 2048)`, on whole
    /// 1/2048 sub-tile steps (the client pixel grain).
    fn fixed(x: i32, y: i32) -> (u32, u32) {
        let a = x + 2 * y + 4096;
        let b = 2 * y - x + 4096;
        ((a as u32) << 11, (b as u32) << 11)
    }

    fn seen(key: UnitKey, x: i32, y: i32) -> Seen {
        Seen {
            key,
            pos: fixed(x, y),
            placements: 0,
            on_map: true,
        }
    }

    #[test]
    fn the_fixed_test_positions_land_on_their_pixels() {
        assert_eq!(client(fixed(100, 50)), ClientPos { x: 100, y: 2098 });
        assert_eq!(client(fixed(-7, 3)), ClientPos { x: -7, y: 2051 });
    }

    #[test]
    fn the_blend_is_taken_in_fixed_point() {
        let (p, c) = ((0, 1 << 16), (1 << 16, 0));
        assert_eq!(blend(p, c, 0.0), p);
        assert_eq!(blend(p, c, 1.0), c);
        assert_eq!(blend(p, c, 0.25), (1 << 14, 3 << 14));
        // Out-of-range fractions clamp.
        assert_eq!(blend(p, c, -1.0), p);
        assert_eq!(blend(p, c, 3.0), c);
    }

    #[test]
    fn a_walking_unit_glides_from_its_previous_tick_position() {
        let mut m = UnitMotion::default();
        m.observe(10, [seen(A, 100, 50)]);
        // Just appeared: nothing to blend from.
        assert_eq!(m.shift(A, 0.0), IVec2::ZERO);
        assert!(!m.moving());
        m.observe(11, [seen(A, 106, 53)]);
        assert!(m.moving());
        // Right after the tick it still stands where tick 10 put it.
        assert_eq!(m.shift(A, 0.0), IVec2::new(-6, -3));
        // Halfway: half the step left (rounded to whole pixels).
        assert_eq!(m.shift(A, 0.5), IVec2::new(-3, -2));
        assert_eq!(m.shift(A, 2.0 / 3.0), IVec2::new(-2, -1));
        // At the next tick: the tick frame's own position.
        assert_eq!(m.shift(A, 1.0), IVec2::ZERO);
        // Untracked units never move.
        assert_eq!(m.shift(B, 0.0), IVec2::ZERO);
    }

    #[test]
    fn teleports_spawns_map_changes_jumps_and_missed_ticks_snap() {
        let mut m = UnitMotion::default();
        m.observe(1, [seen(A, 0, 0)]);
        // A placement (teleport) snaps even for a short move.
        let mut t = seen(A, 4, 0);
        t.placements = 1;
        m.observe(2, [t]);
        assert_eq!(m.shift(A, 0.0), IVec2::ZERO);
        // The next walking step blends again.
        let mut w = seen(A, 8, 0);
        w.placements = 1;
        m.observe(3, [w]);
        assert_eq!(m.shift(A, 0.0), IVec2::new(-4, 0));
        // A step longer than the snap limit is a jump.
        let mut j = seen(A, 8 + SNAP_PX + 1, 0);
        j.placements = 1;
        m.observe(4, [j]);
        assert_eq!(m.shift(A, 0.0), IVec2::ZERO);
        // Leaving the map snaps.
        let mut off = seen(A, 8 + SNAP_PX + 3, 0);
        off.placements = 1;
        off.on_map = false;
        m.observe(5, [off]);
        assert_eq!(m.shift(A, 0.0), IVec2::ZERO);
        // Two ticks at once still blend; three do not.
        m.observe(6, [seen(B, 0, 0)]);
        m.observe(8, [seen(B, 4, 0)]);
        assert_eq!(m.shift(B, 0.0), IVec2::new(-4, 0));
        m.observe(11, [seen(B, 8, 0)]);
        assert_eq!(m.shift(B, 0.0), IVec2::ZERO);
        // A unit gone for a tick comes back without a step.
        m.observe(12, []);
        m.observe(13, [seen(B, 12, 0)]);
        assert_eq!(m.shift(B, 0.0), IVec2::ZERO);
    }

    #[test]
    fn the_same_tick_seen_again_keeps_the_step() {
        let mut m = UnitMotion::default();
        m.observe(1, [seen(A, 0, 0)]);
        m.observe(2, [seen(A, 4, 2)]);
        m.observe(2, [seen(A, 9, 9)]);
        assert_eq!(m.shift(A, 0.0), IVec2::new(-4, -2));
    }

    #[test]
    fn rain_goes_on_beside_the_frame() {
        use crate::frames::{FrameSet, IndexFrame};
        let mut frames = crate::frames::FrameStore::new();
        let mut add = |key| {
            let pixel = IndexFrame::new(1, 1, 0, 0, vec![1]).unwrap();
            let set = FrameSet {
                frames: vec![pixel],
            };
            frames.insert(key, set).unwrap()
        };
        let line = add(crate::world_view::weather_view::pixel_key());
        let other = crate::frames::FrameSetKey::new("other", crate::frames::FramePart::Tile(0));
        let other = add(other.unwrap());
        let frame = Rect::new(0, 0, 800, 600);
        let at = |x, frame| DrawItem {
            frame,
            ..item(pass::UNIDENTIFIED_9, 0, 0, x)
        };
        let base = [at(10, line), at(400, line), at(799, line), at(10, other)];
        let xs: Vec<i32> = rain_beside(&base, &frames, frame).map(|i| i.x).collect();
        assert_eq!(xs, [810, -1]);
    }

    fn item(pass: u32, minor: u32, sub: u8, x: i32) -> DrawItem {
        let mut d = DrawItem::new(FrameId(0), x, 10);
        d.key = DrawKey::new(pass, 0, minor, sub).unwrap();
        d
    }

    #[test]
    fn a_moving_units_items_move_by_its_slot_and_the_rest_with_the_ground() {
        // Unit A: body cels in slot (6, 0, 1) and its shadow in (5, 0, 1);
        // unit B (same GUID, other type) in slot (6, 0, 2); a floor; the
        // backdrop and the fade.
        let items = [
            item(5, 1, 0, 100),
            item(6, 1, 0, 100),
            item(6, 1, 1, 104),
            item(6, 2, 0, 200),
            item(3, 9, 0, 0),
            item(1, 0, 0, 0),
            item(10, 0, 0, 0),
        ];
        let mut movers = BTreeMap::new();
        movers.insert(items[0].key.slot(), A);
        movers.insert(items[1].key.slot(), A);
        movers.insert(items[3].key.slot(), B);
        let got: Vec<Carry> = items.iter().map(|i| carry(i, &movers)).collect();
        use Carry::{Screen, Unit, World};
        assert_eq!(
            got,
            [Unit(A), Unit(A), Unit(A), Unit(B), World, Screen, Screen]
        );
    }

    #[test]
    fn a_tile_moves_with_its_clip_and_light_and_stays_inside_the_frame() {
        use crate::scene::{GradientKind, LightGradient, MapId, ShadeChain};
        let (tiles, frame) = (Rect::new(0, 0, 800, 553), Rect::new(0, 0, 800, 600));
        let g = LightGradient {
            x: 790,
            y: 540,
            kind: GradientKind::Wall,
            light0: MapId(0),
            corners: [0; 4],
        };
        let mut t = item(6, 0, 0, 790);
        t.y = 540;
        t.tag = ItemTag::Tile { x: 0, y: 0 };
        t.clip = Rect::new(790, 540, 32, 32);
        t.shade = ShadeChain::EMPTY.with_gradient(g);
        let out = moved(&t, (32, 32), IVec2::new(-10, -4), tiles, frame).unwrap();
        assert_eq!((out.x, out.y), (780, 536));
        assert_eq!(out.clip, Rect::new(780, 536, 20, 17));
        let lit = out.shade.gradient().unwrap();
        assert_eq!((lit.x, lit.y), (780, 536));
        // Wholly below the world's bottom edge: nothing is left.
        assert_eq!(moved(&t, (32, 32), IVec2::new(0, 13), tiles, frame), None);
        // A unit's cel is cut by the frame alone.
        let mut u = item(6, 1, 0, 790);
        u.clip = Rect::new(0, 0, 0, 0);
        assert_eq!(
            moved(&u, (20, 20), IVec2::ONE, tiles, frame).unwrap().clip,
            frame
        );
    }

    /// Rules that draw every image request as frame 0 of the set `KEY`.
    struct OneImage;

    impl crate::world_view::UiRules for OneImage {
        fn ui_image(
            &self,
            req: &crate::ui::ImageRequest,
            _: &crate::world_view::ViewAssets,
        ) -> Result<crate::world_view::UiSprite, crate::world_view::ViewError> {
            Ok(crate::world_view::UiSprite {
                frame: crate::composite::ComponentFrame {
                    set: panel_key(),
                    index: 0,
                },
                x: req.at.x,
                y: req.at.y,
                shade: crate::scene::ShadeChain::EMPTY,
                blend: crate::scene::BlendOp::Opaque,
                clip: None,
            })
        }

        fn ui_text(
            &self,
            _: &crate::ui::TextRequest,
            _: &crate::world_view::ViewAssets,
        ) -> Result<Vec<crate::world_view::UiSprite>, crate::world_view::ViewError> {
            Ok(Vec::new())
        }

        fn ui_pass(&self) -> Result<u32, crate::world_view::ViewError> {
            Ok(pass::UI)
        }
    }

    fn panel_key() -> crate::frames::FrameSetKey {
        let part = crate::frames::FramePart::Dir(0);
        crate::frames::FrameSetKey::new("data/global/tst/panel.dc6", part).unwrap()
    }

    /// A panel opened between ticks, whose art no frame drew before.
    #[test]
    fn a_panel_opened_between_ticks_shows_before_the_next_tick() {
        use crate::frames::{FrameSet, FrameSetKey, IndexFrame, PAGE_SIZE};
        use crate::world_view::{GpuAtlas, ViewAssets};
        let image = |side: u32| FrameSet {
            frames: vec![
                IndexFrame::new(side, side, 0, 0, vec![1; (side * side) as usize]).unwrap(),
            ],
        };
        let mut assets = ViewAssets::new(d2_formats::palette::Palette {
            colors: [d2_formats::palette::Rgb::default(); 256],
        });
        let part = crate::frames::FramePart::Dir(0);
        let world = FrameSetKey::new("data/global/tst/world.dc6", part).unwrap();
        // The world fills a page but for a strip.
        assets
            .frames
            .insert(world.clone(), image(PAGE_SIZE - 8))
            .unwrap();
        let drawn = DrawItem::new(assets.id(&world, 0).unwrap(), 0, 0);
        let panel = |side: u32, pages: u32| {
            let mut assets = assets.clone();
            let mut atlas = GpuAtlas::new(pages).unwrap();
            atlas.ensure_for(&assets.frames, &[drawn]).unwrap();
            let before = atlas.slots()[0];
            assets.frames.insert(panel_key(), image(side)).unwrap();
            let mut ui = UiLayer::default();
            let open = crate::world_view::ui_bind::UiFrame {
                draws: vec![UiDraw::Image(crate::ui::ImageRequest {
                    image: crate::ui::ImageRef { file: 0, frame: 0 },
                    at: crate::ui::Point { x: 0, y: 0 },
                    clip: crate::ui::Rect {
                        x: 0,
                        y: 0,
                        w: 800,
                        h: 600,
                    },
                    look: crate::ui::CelLook::PLAIN,
                    call: Default::default(),
                })],
                carry: vec![Carry::Screen],
                in_ui_space: vec![true],
                ..Default::default()
            };
            ui.refresh(open, &OneImage, &assets, &mut atlas).unwrap();
            // What the tick's frame drew stays where it was.
            assert_eq!(atlas.slots()[0], before);
            assert_eq!(atlas.restarts(), 0);
            let id = assets.id(&panel_key(), 0).unwrap().0 as usize;
            assert_eq!(atlas.slots()[id].is_some(), !ui.items.is_empty());
            (ui.items.len(), ui.rev)
        };
        assert_eq!(panel(32, 2), (1, 1));
        // No room beside the world: the next tick's frame shows it.
        assert_eq!(panel(32, 1), (0, 0));
    }

    #[test]
    fn labels_move_with_their_unit_or_the_ground_by_the_uis_own_scale() {
        use crate::rules::camera::FrameSize;
        let mut items: Vec<DrawItem> = (0..4).map(|i| item(11, i, 0, 10)).collect();
        for (i, it) in items.iter_mut().enumerate() {
            it.tag = ItemTag::Ui(i as u32);
        }
        let mut ui = UiLayer::default();
        let carry = [Carry::Screen, Carry::World, Carry::World, Carry::Unit(A)];
        let in_ui = vec![true, false, true, false];
        ui.set(&items, &[], carry.to_vec(), in_ui);
        let space = UiSpace {
            frame: FrameSize::D2GAMMA,
            ui: FrameSize {
                width: 1600,
                height: 1200,
            },
        };
        let shown = Shown {
            world: IVec2::new(-3, 0),
            units: BTreeMap::from([(A, IVec2::ZERO)]),
            blends: true,
        };
        let x: Vec<i32> = ui.moved(&shown, space).iter().map(|i| i.x).collect();
        assert_eq!(x, [10, 7, 4, 10]);
    }

    #[test]
    fn between_into_matches_between_and_reuses_capacity() {
        use crate::frames::{FrameSet, FrameSetKey, IndexFrame};
        use crate::gpu_compositor::pack::Params;
        let mut frames = crate::frames::FrameStore::new();
        let key = FrameSetKey::new("between_into", crate::frames::FramePart::Tile(0)).unwrap();
        let frame_id = frames
            .insert(
                key,
                FrameSet {
                    frames: vec![IndexFrame::new(16, 16, 0, 0, vec![1; 256]).unwrap()],
                },
            )
            .unwrap();
        let rect = Rect::new(0, 0, 800, 600);
        let tick = TickFrame {
            tick: 1,
            seq: 1,
            atlas_restarts: 0,
            items: Arc::new(Vec::new()),
            packed: Arc::new(Packed {
                view: rect,
                params: Params::default(),
                items: Vec::new(),
                bin_ranges: Vec::new(),
                bin_items: Vec::new(),
                maps: Vec::new(),
                shared_maps: None,
                base: Vec::new(),
            }),
            seen: Vec::new(),
            wide: None,
            local: None,
            tiles: rect,
            frame: rect,
            ui: None,
        };
        let mut a = item(6, 0, 0, 100);
        a.frame = frame_id;
        let mut b = item(1, 0, 0, 0);
        b.frame = frame_id;
        let wide = vec![(a, Carry::World), (b, Carry::Screen)];
        let shown = Shown {
            world: IVec2::new(5, -3),
            units: BTreeMap::new(),
            blends: true,
        };
        let want = between(&tick, &wide, &shown, &frames);
        let mut buf = Vec::with_capacity(8);
        buf.push(b);
        let ptr_before = buf.as_ptr();
        between_into(&tick, &wide, &shown, &frames, &mut buf);
        assert_eq!(buf, want);
        assert_eq!(buf.as_ptr(), ptr_before);
    }
}
