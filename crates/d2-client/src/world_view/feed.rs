//! The camera of a drawn frame, fed from the client world, and the frame
//! built through the base-game view rules ([`rules::OriginalView`]).
//!
//! A [`ViewFeed`] answers what the client world model does not hold yet:
//! the local player's position (camera), the screen open mode,
//! the running screen shake and the player seed it draws from, the
//! BlankScreen flag of the player's level,
//! and (as a [`ViewSource`]) unit positions, unit offsets and the map tiles.
//! Each hook names the system it stands in for; [`NoFeed`] is the
//! placeholder: no local player, no map, no shake, open mode 0 (no
//! base-game UI), and an error
//! for anything that needs a model input it lacks. A feed that states the near rooms
//! has its frame ordered by `rules::draw_order`:
//! map tiles and unit draw keys then come from the order.
//!
//! [`frame_camera`] computes the camera once per drawn frame with
//! the D2Gamma time base: the shake envelope runs on `t = 40 × (server
//! ticks since the shake started)`, and the frame shows the model as it
//! stands after the presented tick (no interpolation; the caller draws
//! once per tick). [`build_frame`] builds through `OriginalView`; with no
//! local player there is no camera, and the frame is built through
//! [`NoCamera`], which refuses every tile and unit (nothing can be placed
//! without the camera origins) and passes the UI through.

use d2_data::tables::Levels;
use d2_sim::rng::Seed;

use crate::bridge::drlg::DrlgRoomId;
use crate::bridge::world::{ClientWorld, UnitKey};
use crate::bridge::ClientUnit;
use crate::composite::{ComponentFrame, ComponentRequest, CompositeError, UnitParams};
use crate::frames::IndexFrame;
use crate::rules::camera::{shake_offsets, FrameAnchor};
use crate::rules::draw_order::sky::SkyPasses;
use crate::rules::draw_order::source::{
    ordered_and_margin_sources, ordered_source, OrderedAndMargin, OrderedSource, TileArt,
    WeatherFrame,
};
use crate::rules::draw_order::{FadeClock, NearRooms, OrderedTile, UnitFacts};
use crate::rules::lighting::records::LightList;
use crate::rules::lighting::view::{FrameLight, LitRules, LookFeed};
use crate::rules::{
    Camera, FrameSize, MapTile, OpenMode, OriginalView, Shake, UnitPosition, ViewSource,
};
use crate::scene::{BlendOp, DrawItem, ShadeChain};
use crate::ui::{ImageRequest, TextRequest, UiDraw};

use super::unit_assets::DccBlocks;
use super::WorldFrame;
use super::{build, TileDraw, UiRules, UiSprite, UnitPose, ViewAssets, ViewError, ViewRules};

const CAMERA: &str = "render/camera.md";

/// A screen shake started on server tick `start_tick` (camera).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunningShake {
    pub shake: Shake,
    pub start_tick: u64,
}

/// The camera inputs the client world model does not hold yet, plus the
/// [`ViewSource`] answers. One per app (it keeps the client's copy of
/// the player seed between frames).
pub trait ViewFeed: ViewSource {
    /// The local player's position as the client keeps it (camera,
    /// places it); `None` = the
    /// model states no local player.
    fn player(&self, world: &ClientWorld) -> Result<Option<UnitPosition>, ViewError>;

    /// The screen open mode (camera). It is UI state only:
    /// no message or model
    /// field carries it. A feed without the base-game UI answers 0 (no
    /// panel open); with it, what the UI set ([`Self::set_ui_open_mode`]).
    fn open_mode(&self, world: &ClientWorld) -> Result<OpenMode, ViewError>;

    /// The screen open mode the UI set for this frame
    /// ([`crate::ui::original::OriginalUi::open_mode`]), handed over
    /// by the world view before each build when the base-game UI runs. The
    /// default ignores it: the feed answers [`Self::open_mode`] itself.
    fn set_ui_open_mode(&mut self, _mode: OpenMode) {}

    /// The play preview's predicted position of the local player
    /// (`bridge::predict`; 16.16 sub-tiles), handed over
    /// before each build. The default ignores it (strict path: the model's
    /// cell).
    fn set_local_prediction(&mut self, _at: Option<(UnitKey, (u32, u32))>) {}

    /// Whether the client push-out places the local player
    /// this update (`walk::local_push_out`,
    /// placement clears). The default ignores it.
    fn set_local_push(&mut self, _pushed: bool) {}

    /// Whether to leave out the tile light digests, which only a dumped
    /// frame reads.
    fn set_no_digests(&mut self, _on: bool) {}

    /// The play preview's skill-move draw offsets `(dx, dy)` per unit
    /// (`world_view::skill_motion`, Leap's arc; D2Gamma's own, unverified),
    /// handed over before each build. The default ignores them.
    fn set_motion_offsets(&mut self, _offsets: std::collections::BTreeMap<UnitKey, (i32, i32)>) {}

    /// The same units' shadow offsets (`oz / 2`
    /// on both axes). The default ignores them.
    fn set_motion_shadow_offsets(
        &mut self,
        _offsets: std::collections::BTreeMap<UnitKey, (i32, i32)>,
    ) {
    }

    /// The unit under the cursor, handed over before each build by the
    /// play preview (`bridge::hover::pick`; D2Gamma's own, unverified): drawn
    /// highlighted (blend mode `h`). The default ignores it.
    fn set_hover(&mut self, _unit: Option<UnitKey>) {}

    /// The table columns of the unit facts (`world_view::unit_facts`). The
    /// default ignores them.
    fn set_unit_fact_tables(&mut self, _tables: super::unit_facts::UnitFactTables) {}

    /// Whether the view places a cel cut by the frame edge and leaves it
    /// to the frame clip (`OriginalView::with_edge_clip`, the preview). The
    /// default (strict) is `false`.
    fn edge_clip(&self) -> bool {
        false
    }

    /// The shake running at this frame, if any (camera). The starts
    /// D2Gamma knows are [`event_shake`]'s.
    fn shake(&self, world: &ClientWorld) -> Result<Option<RunningShake>, ViewError>;

    /// The client's copy of the local player unit's seed (`unit +0x20`,
    /// `ClientUnit::seed`), advanced by the two draws of each shaking
    /// frame (camera). Its initial value is {0x6AC6935F, 0} at a
    /// single-player join; the other draws on the same seed (cursor,
    /// weather) are an open question.
    fn player_seed(&mut self, world: &ClientWorld) -> Result<&mut Seed, ViewError>;

    /// The two shake draws of a frame with amplitude `a` (camera):
    /// [`shake_offsets`] on [`Self::player_seed`]. A feed whose seed is
    /// shared behind a lock (the model's draw-phase seed) answers here.
    fn shake_draws(&mut self, world: &ClientWorld, a: u32) -> Result<(i32, i32), ViewError> {
        Ok(shake_offsets(a, self.player_seed(world)?))
    }

    /// The near-room array of the local player's active room with its tile
    /// records and unit lists (built from the client
    /// DRLG); the draw order
    /// writes the frame's flag and fade changes back. `None` (the default)
    /// = the model states no map, and `map_tiles` answers alone.
    fn near_rooms(&mut self, _world: &ClientWorld) -> Result<Option<&mut NearRooms>, ViewError> {
        Ok(None)
    }

    /// The frame's units whose unit draw returned 0
    /// ([`WorldFrame::draw_zero`]): their flag 0x10000000 goes back to the
    /// last frame's value in the near rooms. The
    /// default has no map: nothing.
    fn units_undrawn(&mut self, _keys: &std::collections::BTreeSet<UnitKey>) {}

    /// The client DRLG's automap callback rooms (+0x454)
    /// not handed out yet, in call order, with their records (no
    /// units). The default has no map: none.
    fn automap_rooms(
        &mut self,
        _world: &ClientWorld,
    ) -> Result<
        Vec<(
            crate::bridge::drlg::DrlgRoomId,
            crate::rules::draw_order::Room,
        )>,
        ViewError,
    > {
        Ok(Vec::new())
    }

    /// The record flags `bits` the automap set on an
    /// [`Self::automap_rooms`] room, kept on its records. The default
    /// keeps nothing.
    fn automap_marked(
        &mut self,
        _id: crate::bridge::drlg::DrlgRoomId,
        _room: &crate::rules::draw_order::Room,
        _bits: u32,
    ) {
    }

    /// Before the frame's build (`present.rs`): makes the assets the
    /// feed's answers name resident (the map's DT1 tiles, the act's shade
    /// tables). The default needs none.
    fn prepare(&mut self, _world: &ClientWorld, _assets: &mut ViewAssets) -> Result<(), ViewError> {
        Ok(())
    }

    /// The weather's client update for the current server tick: run for
    /// the tick of a frame whose draw was skipped (the GPU still busy), so
    /// that every client update steps the weather once, as the base game's
    /// loop pass does. Repeating it for
    /// a tick already updated changes nothing. The default has no weather.
    fn weather_update(&mut self, _world: &ClientWorld, _assets: &mut ViewAssets) {}

    /// The level's `Rain` and `Mud` flags the weather runs on (the
    /// rendering facts' `rain` / `snow`); `None`
    /// without weather or a level.
    fn level_weather(&self) -> Option<(bool, bool)> {
        None
    }

    /// Whether this frame's world draw can roll the client seed: a level
    /// with weather, whose floor pass and passes 4 / 9 draw it
    /// (the draw order). The default has no weather.
    fn world_rolls(&self) -> bool {
        false
    }

    /// Keeps the passes 4 / 9 a pass whose draw waited for the GPU rolled
    /// for server tick `tick` ([`crate::rules::draw_order::source::roll_ahead`]).
    /// The default has no weather to keep.
    fn keep_sky(&mut self, _tick: u64, _sky: SkyPasses) {}

    /// The passes kept for `tick` by [`Self::keep_sky`], taken once; any
    /// kept for another tick are dropped.
    fn take_kept_sky(&mut self, _tick: u64) -> Option<SkyPasses> {
        None
    }

    /// A check run follows the recorded frame schedule:
    /// the weather runs only in drawn frames,
    /// with no replay of client updates without one. The default has no
    /// weather.
    fn follow_frame_schedule(&mut self) {}

    /// The drawn frame's light pass (once per
    /// drawn frame after [`Self::prepare`]): `lights` is the client's
    /// kept light list (`ClientWorld::lights`), handed out of the
    /// world for the pass, which updates its records (positions, radius
    /// walks, dead records removed, kind-2 caches built and kept). The
    /// default builds no light map and leaves the list alone.
    fn light_frame(&mut self, _world: &ClientWorld, _lights: &mut LightList) {}

    /// The light quality `q` of the next light
    /// passes: a check run's recorded value (it follows the host's wall
    /// clock and draw rate), `None` for the feed's own. The default has
    /// no light pass.
    fn set_light_quality(&mut self, _q: Option<u8>) {}

    /// The facts of a room unit the draw order reads that the client
    /// model does not hold: unit flags (+0xC4),
    /// flag-ex (+0xC8), monstats2 `unflatDead`, objects `DrawUnder`, states
    /// 7, 143, 146 and the sight test. A feed that
    /// builds near rooms from the model asks this for every listed unit;
    /// the default refuses (the model does not hold them yet).
    fn unit_facts(&self, _world: &ClientWorld, unit: &ClientUnit) -> Result<UnitFacts, ViewError> {
        Err(ViewError::Unresolved {
            what: "room unit facts",
            spec: "render/draw-order.md",
            message: format!(
                "unit ({}, {}): unit flags, flag-ex, states and the sight test are not in the \
                 client model",
                unit.key.unit_type, unit.key.guid
            ),
        })
    }

    /// The room unit lists the frame's fill sorted by y,
    /// each handed over once after the frame so the client's
    /// lists keep the order ([`crate::bridge::Bridge::set_room_order`]).
    fn take_unit_orders(&mut self) -> Vec<(DrlgRoomId, Vec<UnitKey>)> {
        Vec::new()
    }

    /// The weather state of the frame (pools,
    /// floor context, the local player's seed, update count, `Mud`).
    /// `None` (the default): no weather state; a frame that draws a water
    /// floor then fails (draws the player's seed per such floor).
    fn weather_frame(
        &mut self,
        _world: &ClientWorld,
    ) -> Result<Option<WeatherFrame<'_>>, ViewError> {
        Ok(None)
    }

    /// The draw items of the frame's passes 4 and 9,
    /// keyed at their passes. The default draws none and
    /// refuses a frame that has draws (nothing is dropped).
    fn sky_items(&self, sky: &SkyPasses, _assets: &ViewAssets) -> Result<Vec<DrawItem>, ViewError> {
        if sky.is_empty() {
            return Ok(Vec::new());
        }
        Err(ViewError::Unresolved {
            what: "weather draws",
            spec: "render/draw-order-2.md",
            message: format!(
                "{} pool cel(s) and {} sky draw(s) and the feed has no art for them",
                sky.pools.len(),
                sky.sky.len()
            ),
        })
    }

    /// The fade clock of the frame (the draw order's clock arithmetic):
    /// `now` is a host `GetTickCount`-style millisecond count read once per
    /// frame ([`host_tick_count`]), and `instant` is set: D2Gamma draws as the
    /// GDI reference (render kind 1 ≤ 3), where every
    /// ramp completes at its first walk, so `now` only reaches the
    /// unreachable bit-2 branch (open question 16).
    fn fade_clock(&self, _world: &ClientWorld) -> Result<FadeClock, ViewError> {
        Ok(FadeClock {
            now: host_tick_count(),
            instant: true,
        })
    }

    /// The DT1 frame, blocks, shading and blend of an ordered tile: the
    /// record's DT1 entry (by entry identity), its block light and shade
    /// and blend.
    /// The default refuses: the art needs the
    /// frame's light, which a feed must state ([`Self::light`]).
    fn tile_art(&self, _tile: &OrderedTile, _assets: &ViewAssets) -> Result<TileArt, ViewError> {
        Err(ViewError::unresolved(
            "tile art",
            "render/draw-order.md open question 12",
        ))
    }

    fn tile_art_for(
        &self,
        tile: &OrderedTile,
        visible: bool,
        assets: &ViewAssets,
    ) -> Result<TileArt, ViewError> {
        let _ = visible;
        self.tile_art(tile, assets)
    }

    /// BlankScreen of the player's current level (the frame composition;
    /// the level of the local player's room), i.e.
    /// [`blank_screen`] of its `Levels.txt` row; it decides
    /// the frame's start-of-frame clear ([`crate::scene::FrameCycle::plan`]).
    fn blank_screen(&self, world: &ClientWorld) -> Result<bool, ViewError>;

    /// The frame's light (the light map rebuilt
    /// per drawn frame from the unit and overlay light records and the
    /// record list; the act's shade tables) and the
    /// per-unit look inputs.
    /// `Some` makes [`build_frame`] answer unit `shade` / `blend` through
    /// [`LitRules`]; `None` (the default) leaves them to the rules.
    fn light(&self, _world: &ClientWorld) -> Result<Option<FeedLight<'_>>, ViewError> {
        Ok(None)
    }
}

/// What [`ViewFeed::light`] hands the frame build.
#[derive(Clone, Copy)]
pub struct FeedLight<'a> {
    pub light: &'a FrameLight,
    pub look: &'a dyn LookFeed,
}

/// BlankScreen of a `Levels.txt` row (record `+0x218`):
/// the `bClear` argument of `StartDraw`, which clears when
/// non-zero.
pub fn blank_screen(level: &Levels) -> bool {
    level.blankscreen != 0
}

/// The S→C 0x5A event code that starts a screen shake.
pub const SHAKE_EVENT_CODE: u8 = 0x12;

/// The screen shake an S→C 0x5A event of `code` starts at server tick
/// `start_tick` (camera first row): code 0x12 starts the shake with
/// (6, 4000, 10000, 4000); every
/// other code starts none.
pub fn event_shake(code: u8, start_tick: u64) -> Option<RunningShake> {
    if code != SHAKE_EVENT_CODE {
        return None;
    }
    Shake::start(6, 4000, 10000, 4000).map(|shake| RunningShake { shake, start_tick })
}

/// Client missile 372 `diablo appears` (function 37) at
/// frames left 150 starts the shake with (25, 0, 4000, 0) (camera fifth
/// row). The model starts this and the other rows' shakes itself
/// (`ClientWorld::shake`: S→C 0x5A code 0x12 and the client missile
/// functions 12, 29, 31, 36, 37, 38, 54, 66); the play feed reads it
/// (`ModelFeed::shake`). Their draws on the player seed stay.
pub fn diablo_appears_shake(frames_left: u32, start_tick: u64) -> Option<RunningShake> {
    if frames_left != 150 {
        return None;
    }
    Shake::start(25, 0, 4000, 0).map(|shake| RunningShake { shake, start_tick })
}

/// A `GetTickCount`-style host clock: milliseconds
/// since the first call, as a wrapping `u32`. Client-only host input
/// (wall clock), never read by game logic.
pub fn host_tick_count() -> u32 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    let ms = START.get_or_init(Instant::now).elapsed().as_millis();
    // Wraps mod 2^32 like `GetTickCount`.
    (ms & u128::from(u32::MAX)) as u32
}

/// The placeholder feed: the client world states no local player, no map
/// and no shake (the model holds none of them:), and every
/// question that would need a rule is an error.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoFeed;

impl ViewSource for NoFeed {
    /// The placeholder states no positions (`ModelFeed` answers them from
    /// the model, camera).
    fn unit_position(&self, _: &ClientUnit) -> Result<UnitPosition, String> {
        Err("the placeholder feed states no unit positions (render/camera.md §2)".into())
    }

    /// The extra offsets need the unit's
    /// client motion record and table offsets, which the placeholder lacks.
    fn unit_offset(&self, _: &ClientUnit, _: &UnitPose) -> Result<(i32, i32), String> {
        Err(
            "the placeholder feed states no motion records for the extra offsets \
             (render/unit-composite.md §8)"
                .into(),
        )
    }

    fn map_tiles(&self, _: &ClientWorld, _: &ViewAssets) -> Result<Vec<MapTile>, ViewError> {
        Ok(Vec::new())
    }
}

impl ViewFeed for NoFeed {
    fn player(&self, _: &ClientWorld) -> Result<Option<UnitPosition>, ViewError> {
        Ok(None)
    }

    /// No base-game UI: open mode 0.
    fn open_mode(&self, _: &ClientWorld) -> Result<OpenMode, ViewError> {
        Ok(OpenMode::NONE)
    }

    fn shake(&self, _: &ClientWorld) -> Result<Option<RunningShake>, ViewError> {
        Ok(None)
    }

    fn player_seed(&mut self, _: &ClientWorld) -> Result<&mut Seed, ViewError> {
        Err(ViewError::unresolved("local player seed", CAMERA))
    }

    /// The model states no level for the player. All 137 rows of the live
    /// `levels.txt` have BlankScreen = 1, so
    /// every level of the base-game data clears; the placeholder answers
    /// that until the level is in the model.
    fn blank_screen(&self, _: &ClientWorld) -> Result<bool, ViewError> {
        Ok(true)
    }
}

fn camera_error(what: &'static str, message: String) -> ViewError {
    ViewError::Unresolved {
        what,
        spec: CAMERA,
        message,
    }
}

/// The frame's shake offsets `(dx, dy)` (camera) on the D2Gamma time base:
/// `t = 40 × (server ticks − start tick)`.
pub fn frame_shake<F: ViewFeed + ?Sized>(
    world: &ClientWorld,
    feed: &mut F,
) -> Result<(i32, i32), ViewError> {
    let Some(running) = feed.shake(world)? else {
        return Ok((0, 0));
    };
    let ticks = world
        .server_ticks
        .checked_sub(running.start_tick)
        .ok_or_else(|| {
            camera_error(
                "screen shake",
                format!(
                    "shake starts at tick {}, after the frame's tick {}",
                    running.start_tick, world.server_ticks
                ),
            )
        })?;
    let ticks = u32::try_from(ticks)
        .map_err(|_| camera_error("screen shake", format!("{ticks} ticks exceed 32 bits")))?;
    match running
        .shake
        .amplitude(Shake::time_at(ticks, world.tick_rate))
    {
        None | Some(0) => Ok((0, 0)),
        Some(a) => feed.shake_draws(world, a),
    }
}

/// The camera of the frame (camera), or `None` without a local player.
pub fn frame_camera<F: ViewFeed + ?Sized>(
    world: &ClientWorld,
    feed: &mut F,
) -> Result<Option<Camera>, ViewError> {
    Ok(camera_and_mode(world, feed)?.map(|(camera, _)| camera))
}

/// [`frame_camera`] and the open mode it was computed with: the frame's
/// one camera, to be handed to
/// [`build_frame_placed`] and to every other reader of the frame.
pub fn camera_and_mode<F: ViewFeed + ?Sized>(
    world: &ClientWorld,
    feed: &mut F,
) -> Result<Option<(Camera, OpenMode)>, ViewError> {
    let anchor = frame_anchor(world, feed)?;
    camera_at(world, &*feed, anchor)
}

/// The frame's one camera from its `anchor` ([`frame_anchor`]) under the
/// feed's open mode, or `None` without an
/// anchor. The host computes it once, after the UI has set the frame's
/// open mode, and hands it to the pick, the labels, the corpse clicks,
/// the automap and [`build_frame_placed`].
pub fn camera_at<F: ViewFeed + ?Sized>(
    world: &ClientWorld,
    feed: &F,
    anchor: Option<FrameAnchor>,
) -> Result<Option<(Camera, OpenMode)>, ViewError> {
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let mode = feed.open_mode(world)?;
    Ok(Some((anchor.camera(FrameSize::play(), mode), mode)))
}

/// The frame's local-player position and shake (camera),
/// or `None` without a local player.
pub fn frame_anchor<F: ViewFeed + ?Sized>(
    world: &ClientWorld,
    feed: &mut F,
) -> Result<Option<FrameAnchor>, ViewError> {
    let Some(player) = feed.player(world)? else {
        return Ok(None);
    };
    let shake = frame_shake(world, feed)?;
    Ok(Some(FrameAnchor { player, shake }))
}

/// Whether a frame in open mode `mode` draws no world: both side panels
/// open (mode 3) on a frame they cover, which is every 4:3 frame; a wider
/// frame shows the world between them ([`FrameSize::draws_world`]).
pub(super) fn no_world(mode: OpenMode) -> bool {
    !FrameSize::play().draws_world(mode)
}

/// Builds the frame through the base-game view rules: the camera once,
/// then [`OriginalView`] over `rules` and `feed` (ordered by
/// when the feed states the near rooms); without a local
/// player, through [`NoCamera`]. In screen open mode 3 the camera (and its
/// shake draws) is still computed, but the world is skipped and only the
/// UI is built ([`NoWorld`], and 3).
pub fn build_frame<R, F>(
    world: &ClientWorld,
    ui: &[UiDraw],
    rules: &R,
    feed: &mut F,
    assets: &ViewAssets,
) -> Result<WorldFrame, ViewError>
where
    R: ViewRules + UiRules + ?Sized,
    F: ViewFeed + ?Sized,
{
    let placed = camera_and_mode(world, feed)?;
    build_frame_placed(world, ui, rules, feed, assets, placed)
}

/// [`build_frame`] under a camera already computed by
/// [`camera_and_mode`] for this frame (the pick, labels and the world
/// draw read the same camera).
pub fn build_frame_placed<R, F>(
    world: &ClientWorld,
    ui: &[UiDraw],
    rules: &R,
    feed: &mut F,
    assets: &ViewAssets,
    placed: Option<(Camera, OpenMode)>,
) -> Result<WorldFrame, ViewError>
where
    R: ViewRules + UiRules + ?Sized,
    F: ViewFeed + ?Sized,
{
    let mut frame = build_placed(world, ui, rules, feed, assets, placed)?;
    frame.camera = placed.map(|(camera, _)| camera);
    Ok(frame)
}

/// [`build_frame`] with the frame's camera and open mode.
fn build_placed<R, F>(
    world: &ClientWorld,
    ui: &[UiDraw],
    rules: &R,
    feed: &mut F,
    assets: &ViewAssets,
    placed: Option<(Camera, OpenMode)>,
) -> Result<WorldFrame, ViewError>
where
    R: ViewRules + UiRules + ?Sized,
    F: ViewFeed + ?Sized,
{
    match placed {
        Some((camera, mode)) if no_world(mode) => build(
            world,
            ui,
            &NoWorld {
                view: &OriginalView::new(camera, rules, &*feed).with_edge_clip(feed.edge_clip()),
            },
            assets,
        ),
        Some((camera, mode)) => match ordered_source(world, &camera, mode, feed, assets)? {
            Some(source) => build_ordered(world, ui, rules, camera, &source, assets),
            None => build_lit(world, ui, rules, camera, &*feed, &*feed, assets),
        },
        None => build(
            world,
            ui,
            &NoCamera {
                rules,
                source: &*feed,
            },
            assets,
        ),
    }
}

/// The frame of an order: its world and UI, then passes 4 and 9, which
/// join the sorted list by their keys.
fn build_ordered<R, F>(
    world: &ClientWorld,
    ui: &[UiDraw],
    rules: &R,
    camera: Camera,
    source: &OrderedSource<'_, F>,
    assets: &ViewAssets,
) -> Result<WorldFrame, ViewError>
where
    R: ViewRules + UiRules + ?Sized,
    F: ViewFeed + ?Sized,
{
    let mut frame = build_lit(world, ui, rules, camera, source, source.source, assets)?;
    frame.slots = Some(source.units.clone());
    let sky = source.source.sky_items(&source.sky, assets)?;
    frame.sky = source.sky.sky.clone();
    if !sky.is_empty() {
        frame.items.extend(sky);
        crate::scene::order(&mut frame.items);
    }
    Ok(frame)
}

/// A frame, and its world a margin wider: `None` when the frame shows no
/// world or no margin was asked for.
pub type FrameAndMargin = (WorldFrame, Result<Option<WorldFrame>, ViewError>);

enum WorkerState {
    Idle,
    Ready(bevy::tasks::TaskPool),
    Inline,
}

fn default_margin_pool() -> Option<bevy::tasks::TaskPool> {
    std::panic::catch_unwind(|| {
        bevy::tasks::TaskPoolBuilder::new()
            .num_threads(1)
            .thread_name("margin-build".into())
            .build()
    })
    .ok()
}

/// Persistent single-thread worker for building the wider margin frame alongside the main frame.
pub struct MarginWorker {
    state: std::sync::Mutex<WorkerState>,
    spawn: fn() -> Option<bevy::tasks::TaskPool>,
}

impl MarginWorker {
    pub fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(WorkerState::Idle),
            spawn: default_margin_pool,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_spawner(spawn: fn() -> Option<bevy::tasks::TaskPool>) -> Self {
        Self {
            state: std::sync::Mutex::new(WorkerState::Idle),
            spawn,
        }
    }

    pub fn join<A, B>(&self, fg: impl FnOnce() -> A, bg: impl FnOnce() -> B + Send) -> (A, B)
    where
        B: Send + 'static,
    {
        let (fg_out, bg_out) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if matches!(*state, WorkerState::Idle) {
                *state = match (self.spawn)() {
                    Some(pool) => WorkerState::Ready(pool),
                    None => WorkerState::Inline,
                };
            }
            if !matches!(*state, WorkerState::Ready(_)) {
                drop(state);
                let a = fg();
                let b = bg();
                return (a, b);
            }
            let WorkerState::Ready(pool) = &*state else {
                unreachable!();
            };
            let mut fg_out: Option<std::thread::Result<A>> = None;
            // Catch both closures so `scope_with_executor` always awaits `bg` before unwinding.
            let mut bg_outs = pool.scope_with_executor(false, None, |scope| {
                scope.spawn(
                    async move { std::panic::catch_unwind(std::panic::AssertUnwindSafe(bg)) },
                );
                fg_out = Some(std::panic::catch_unwind(std::panic::AssertUnwindSafe(fg)));
            });
            (
                fg_out.expect("margin worker foreground closure ran"),
                bg_outs
                    .pop()
                    .expect("margin worker background task produced a result"),
            )
        };
        match (fg_out, bg_out) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(panic), bg_out) => {
                drop(bg_out);
                std::panic::resume_unwind(panic);
            }
            (Ok(_), Err(panic)) => std::panic::resume_unwind(panic),
        }
    }
}

impl Default for MarginWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for MarginWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.state.try_lock() {
            Ok(guard) => match &*guard {
                WorkerState::Idle => "Idle",
                WorkerState::Ready(_) => "Ready",
                WorkerState::Inline => "Inline",
            },
            Err(std::sync::TryLockError::Poisoned(_)) => "Poisoned",
            Err(std::sync::TryLockError::WouldBlock) => "Busy",
        };
        f.debug_struct("MarginWorker")
            .field("state", &state)
            .finish()
    }
}

/// [`build_frame_placed`], with the same world seen `margin` pixels further
/// on every side, for the picture between ticks ([`super::unit_motion`]):
/// map and units only. The wider world changes nothing of the frame, the
/// feed's room lists, the client seed or the art the units ask for. The two
/// are ordered one after the other and drawn side by side on two threads.
pub fn build_frame_and_margin<R, F>(
    world: &ClientWorld,
    ui: &[UiDraw],
    rules: &R,
    feed: &mut F,
    assets: &ViewAssets,
    placed: Option<(Camera, OpenMode)>,
    margin: Option<i32>,
) -> Result<FrameAndMargin, ViewError>
where
    R: ViewRules + UiRules + Sync + ?Sized,
    F: ViewFeed + Sync + ?Sized,
{
    build_frame_and_margin_with(
        world,
        ui,
        rules,
        feed,
        assets,
        placed,
        margin,
        &MarginWorker::new(),
    )
}

/// [`build_frame_and_margin`] reusing a caller-owned [`MarginWorker`].
#[allow(clippy::too_many_arguments)]
pub fn build_frame_and_margin_with<R, F>(
    world: &ClientWorld,
    ui: &[UiDraw],
    rules: &R,
    feed: &mut F,
    assets: &ViewAssets,
    placed: Option<(Camera, OpenMode)>,
    margin: Option<i32>,
    worker: &MarginWorker,
) -> Result<FrameAndMargin, ViewError>
where
    R: ViewRules + UiRules + Sync + ?Sized,
    F: ViewFeed + Sync + ?Sized,
{
    let (camera, mode, margin) = match (placed, margin) {
        (Some((camera, mode)), Some(margin)) if !no_world(mode) => (camera, mode, margin),
        _ => {
            let frame = build_frame_placed(world, ui, rules, feed, assets, placed)?;
            return Ok((frame, Ok(None)));
        }
    };
    let wide_camera = camera.with_margin(margin);
    let Some(OrderedAndMargin { main, wide }) =
        ordered_and_margin_sources(world, &camera, &wide_camera, mode, feed, assets)?
    else {
        let mut frame = build_lit(world, ui, rules, camera, &*feed, &*feed, assets)?;
        frame.camera = Some(camera);
        return Ok((frame, Ok(None)));
    };
    let source = main.over(&());
    let wide = wide.map(|wide| wide.map(|s| s.over(&())));
    let feed = &*feed;
    let build_wide = || {
        let Some(source) = wide?.map(|s| s.over(feed)) else {
            return Ok(None);
        };
        let mut frame = DccBlocks::unasked(|| {
            build_lit(world, &[], rules, wide_camera, &source, feed, assets)
        })?;
        frame.slots = Some(source.units);
        frame.camera = Some(wide_camera);
        Ok(Some(frame))
    };
    let (frame, wide) = worker.join(
        || build_ordered(world, ui, rules, camera, &source.over(feed), assets),
        build_wide,
    );
    let mut frame = frame?;
    frame.camera = Some(camera);
    Ok((frame, wide))
}

/// [`build`] through [`OriginalView`], with unit `shade` / `blend` from
/// the feed's light ([`LitRules`]) when it states one.
fn build_lit<R, S, F>(
    world: &ClientWorld,
    ui: &[UiDraw],
    rules: &R,
    camera: Camera,
    source: &S,
    feed: &F,
    assets: &ViewAssets,
) -> Result<WorldFrame, ViewError>
where
    R: ViewRules + UiRules + ?Sized,
    S: ViewSource + ?Sized,
    F: ViewFeed + ?Sized,
{
    let clip = feed.edge_clip();
    match feed.light(world)? {
        Some(l) => {
            let lit = LitRules {
                rules,
                feed: l.look,
                light: l.light,
            };
            let view = OriginalView::new(camera, &lit, source).with_edge_clip(clip);
            build(world, ui, &view, assets)
        }
        None => {
            let view = OriginalView::new(camera, rules, source).with_edge_clip(clip);
            build(world, ui, &view, assets)
        }
    }
}

/// The view of a frame without a camera (no local player): map tiles and
/// units cannot be placed (camera needs the player), so any tile the
/// source lists and any unit the rules draw is an error; the UI, which
/// does not use the camera, goes to the wrapped rules.
#[derive(Debug, Clone, Copy)]
pub struct NoCamera<'a, R: ?Sized, S: ?Sized> {
    pub rules: &'a R,
    pub source: &'a S,
}

const NO_PLAYER: &str = "no local player position: the camera origins (§3) are undefined";

impl<R: ViewRules + ?Sized, S: ViewSource + ?Sized> ViewRules for NoCamera<'_, R, S> {
    fn tiles(&self, world: &ClientWorld, assets: &ViewAssets) -> Result<Vec<TileDraw>, ViewError> {
        let tiles = self.source.map_tiles(world, assets)?;
        if tiles.is_empty() {
            return Ok(Vec::new());
        }
        Err(camera_error(
            "tile placement",
            format!("{} map tiles; {NO_PLAYER}", tiles.len()),
        ))
    }

    fn unit_pose(
        &self,
        world: &ClientWorld,
        unit: &ClientUnit,
    ) -> Result<Option<UnitPose>, ViewError> {
        self.rules.unit_pose(world, unit)
    }

    fn unit_params(
        &self,
        _: &ClientWorld,
        unit: &ClientUnit,
        _: &UnitPose,
    ) -> Result<UnitParams, ViewError> {
        Err(camera_error(
            "unit placement",
            format!(
                "unit ({}, {}) is drawn; {NO_PLAYER}",
                unit.key.unit_type, unit.key.guid
            ),
        ))
    }

    fn unit_slot_calls(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        cof: &d2_formats::cof::Cof,
    ) -> Result<Vec<super::SlotCall>, ViewError> {
        self.rules.unit_slot_calls(unit, pose, cof)
    }

    fn component_frame(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        req: &ComponentRequest<'_>,
    ) -> Result<ComponentFrame, CompositeError> {
        self.rules.component_frame(unit, pose, req)
    }

    fn component_item_trans(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Option<(u8, u8)> {
        self.rules.component_item_trans(unit, req)
    }

    fn component_slot_frame(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        req: &ComponentRequest<'_>,
    ) -> Result<Option<ComponentFrame>, CompositeError> {
        self.rules.component_slot_frame(unit, pose, req)
    }

    fn place(
        &self,
        _: &ClientUnit,
        _: &UnitPose,
        req: &ComponentRequest<'_>,
        _: &IndexFrame,
    ) -> Result<(i32, i32), CompositeError> {
        Err(CompositeError::Unresolved {
            slot: req.slot.slot,
            component: req.slot.component,
            what: "placement",
            message: NO_PLAYER.into(),
        })
    }

    fn shade(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Result<ShadeChain, CompositeError> {
        self.rules.shade(unit, req)
    }

    fn blend(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Result<BlendOp, CompositeError> {
        self.rules.blend(unit, req)
    }
}

impl<R: UiRules + ?Sized, S: ?Sized> UiRules for NoCamera<'_, R, S> {
    fn ui_image(&self, req: &ImageRequest, assets: &ViewAssets) -> Result<UiSprite, ViewError> {
        self.rules.ui_image(req, assets)
    }

    fn ui_text(&self, req: &TextRequest, assets: &ViewAssets) -> Result<Vec<UiSprite>, ViewError> {
        self.rules.ui_text(req, assets)
    }

    fn ui_pass(&self) -> Result<u32, ViewError> {
        self.rules.ui_pass()
    }
}

/// A frame without its world (screen
/// open mode 3): no map tile and no unit is drawn (every unit counts as
/// hidden); the UI goes to the wrapped view.
#[derive(Debug, Clone, Copy)]
pub struct NoWorld<'a, V: ?Sized> {
    pub view: &'a V,
}

impl<V: ViewRules + ?Sized> ViewRules for NoWorld<'_, V> {
    fn tiles(&self, _: &ClientWorld, _: &ViewAssets) -> Result<Vec<TileDraw>, ViewError> {
        Ok(Vec::new())
    }

    fn unit_pose(&self, _: &ClientWorld, _: &ClientUnit) -> Result<Option<UnitPose>, ViewError> {
        Ok(None)
    }

    fn unit_params(
        &self,
        world: &ClientWorld,
        unit: &ClientUnit,
        pose: &UnitPose,
    ) -> Result<UnitParams, ViewError> {
        self.view.unit_params(world, unit, pose)
    }

    fn component_frame(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        req: &ComponentRequest<'_>,
    ) -> Result<ComponentFrame, CompositeError> {
        self.view.component_frame(unit, pose, req)
    }

    fn place(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        req: &ComponentRequest<'_>,
        image: &IndexFrame,
    ) -> Result<(i32, i32), CompositeError> {
        self.view.place(unit, pose, req, image)
    }

    fn shade(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Result<ShadeChain, CompositeError> {
        self.view.shade(unit, req)
    }

    fn blend(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Result<BlendOp, CompositeError> {
        self.view.blend(unit, req)
    }
}

impl<V: UiRules + ?Sized> UiRules for NoWorld<'_, V> {
    fn ui_image(&self, req: &ImageRequest, assets: &ViewAssets) -> Result<UiSprite, ViewError> {
        self.view.ui_image(req, assets)
    }

    fn ui_text(&self, req: &TextRequest, assets: &ViewAssets) -> Result<Vec<UiSprite>, ViewError> {
        self.view.ui_text(req, assets)
    }

    fn ui_pass(&self) -> Result<u32, ViewError> {
        self.view.ui_pass()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod margin_worker_tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::MarginWorker;

    #[test]
    fn margin_worker_is_lazy_until_first_join() {
        static SPAWN_CALLS: AtomicUsize = AtomicUsize::new(0);
        fn counting_spawner() -> Option<bevy::tasks::TaskPool> {
            SPAWN_CALLS.fetch_add(1, Ordering::SeqCst);
            None
        }
        let worker = MarginWorker::with_spawner(counting_spawner);
        assert_eq!(SPAWN_CALLS.load(Ordering::SeqCst), 0);
        let _ = format!("{worker:?}");
        drop(worker);
        assert_eq!(SPAWN_CALLS.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn margin_worker_reuses_one_persistent_thread() {
        let worker = MarginWorker::new();
        let main_id = std::thread::current().id();
        let mut first_bg_id = None;
        for i in 0..5_i32 {
            let local = i * 10 + 3;
            let local_ref = &local;
            let (fg_val, (bg_val, bg_id)) =
                worker.join(|| i + 1, || (*local_ref, std::thread::current().id()));
            assert_eq!(fg_val, i + 1);
            assert_eq!(bg_val, local);
            assert_ne!(bg_id, main_id);
            match first_bg_id {
                None => first_bg_id = Some(bg_id),
                Some(expected) => assert_eq!(bg_id, expected),
            }
        }
    }

    #[test]
    fn margin_worker_fg_panic_waits_for_bg_and_stays_usable() {
        let worker = MarginWorker::new();
        let bg_done = AtomicBool::new(false);
        let fg_unwound = (std::sync::Mutex::new(false), std::sync::Condvar::new());
        struct NotifyUnwind<'a>(&'a (std::sync::Mutex<bool>, std::sync::Condvar));
        impl Drop for NotifyUnwind<'_> {
            fn drop(&mut self) {
                let (lock, cv) = self.0;
                *lock.lock().unwrap() = true;
                cv.notify_all();
            }
        }
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            worker.join(
                || -> i32 {
                    let _notify = NotifyUnwind(&fg_unwound);
                    panic!("fg boom");
                },
                || {
                    let (lock, cv) = &fg_unwound;
                    let mut unwound = lock.lock().unwrap();
                    while !*unwound {
                        unwound = cv.wait(unwound).unwrap();
                    }
                    bg_done.store(true, Ordering::Release);
                },
            )
        }));
        assert!(bg_done.load(Ordering::Acquire));
        let payload = caught.expect_err("fg panic should propagate");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"fg boom"));
        assert_eq!(worker.join(|| 10, || 20), (10, 20));
    }

    #[test]
    fn margin_worker_bg_panic_propagates_and_stays_usable() {
        let worker = MarginWorker::new();
        let main_id = std::thread::current().id();
        let ((), first_id) = worker.join(|| (), || std::thread::current().id());
        assert_ne!(first_id, main_id);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            worker.join(|| 7_i32, || -> i32 { panic!("bg boom") })
        }));
        let payload = caught.expect_err("bg panic should propagate");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"bg boom"));
        let (fg_val, (bg_val, second_id)) = worker.join(|| 3, || (4, std::thread::current().id()));
        assert_eq!((fg_val, bg_val), (3, 4));
        assert_eq!(second_id, first_id);
    }

    #[test]
    fn margin_worker_both_panic_unwinds_cleanly_and_stays_usable() {
        let worker = MarginWorker::new();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            worker.join(
                || -> i32 { panic!("fg double") },
                || -> i32 { panic!("bg double") },
            )
        }));
        let payload = caught.expect_err("double panic should unwind cleanly");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"fg double"));
        assert_eq!(worker.join(|| 11, || 22), (11, 22));
    }

    #[test]
    fn margin_worker_falls_back_inline_when_spawn_fails() {
        let worker = MarginWorker::with_spawner(|| None);
        let main_id = std::thread::current().id();
        let fg_ran = AtomicBool::new(false);
        let local = 99_i32;
        let local_ref = &local;
        let (fg_val, (bg_val, bg_id, saw_fg)) = worker.join(
            || {
                fg_ran.store(true, Ordering::SeqCst);
                1_i32
            },
            || {
                (
                    *local_ref,
                    std::thread::current().id(),
                    fg_ran.load(Ordering::SeqCst),
                )
            },
        );
        assert_eq!(fg_val, 1);
        assert_eq!(bg_val, 99);
        assert_eq!(bg_id, main_id);
        assert!(saw_fg);
        assert_eq!(worker.join(|| 5, || 6), (5, 6));
    }

    #[test]
    fn margin_worker_drops_cleanly_after_work() {
        static DESTROYED: AtomicUsize = AtomicUsize::new(0);
        fn tracked_spawner() -> Option<bevy::tasks::TaskPool> {
            Some(
                bevy::tasks::TaskPoolBuilder::new()
                    .num_threads(1)
                    .thread_name("margin-drop-test".into())
                    .on_thread_destroy(|| {
                        DESTROYED.fetch_add(1, Ordering::SeqCst);
                    })
                    .build(),
            )
        }
        let worker = MarginWorker::with_spawner(tracked_spawner);
        assert_eq!(worker.join(|| 2_i32, || 3_i32), (2, 3));
        assert_eq!(DESTROYED.load(Ordering::SeqCst), 0);
        drop(worker);
        assert_eq!(DESTROYED.load(Ordering::SeqCst), 1);

        let default_worker = MarginWorker::new();
        assert_eq!(default_worker.join(|| 4_i32, || 5_i32), (4, 5));
        drop(default_worker);
    }
}
