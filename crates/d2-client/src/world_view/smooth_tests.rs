//! The camera, the ground and the units between ticks, at every display
//! rate and tick rate.

use std::collections::BTreeSet;

use d2_sim::tick::TickRate;

use super::super::unit_motion::{frame_motion, Seen, Shown, UnitMotion};
use super::*;
use crate::bridge::world::{UnitKey, MONSTER, PLAYER};
use crate::rules::camera::{ClientPos, FrameSize, OpenMode};

const ME: UnitKey = UnitKey {
    unit_type: PLAYER,
    guid: 1,
};
const WALKER: UnitKey = UnitKey {
    unit_type: MONSTER,
    guid: 2,
};
const STANDING: UnitKey = UnitKey {
    unit_type: MONSTER,
    guid: 3,
};

const RATES: [u32; 2] = [25, 60];

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A clock of `hz` ticks a second.
fn camera(hz: u32) -> SmoothCamera {
    SmoothCamera {
        rate: TickRate::new(hz).unwrap(),
        ..SmoothCamera::default()
    }
}

/// The 16.16 sub-tiles of client point `(x, y)`.
fn sub(x: f64, y: f64) -> (u32, u32) {
    let at = |v: f64| (v / 32.0 * 65536.0).round() as u32;
    (at(2.0 * y + x), at(2.0 * y - x))
}

fn view(player: (u32, u32), shake: (i32, i32), mode: OpenMode) -> TickView {
    let anchor = FrameAnchor {
        player: UnitPosition::Moving {
            x16: player.0,
            y16: player.1,
        },
        shake,
    };
    TickView::new(anchor, anchor.camera(FrameSize::D2GAMMA, mode))
}

fn at(x: f64, y: f64) -> TickView {
    view(sub(x, y), (0, 0), OpenMode::NONE)
}

fn seen(key: UnitKey, pos: (u32, u32)) -> Seen {
    Seen {
        key,
        pos,
        placements: 0,
        on_map: true,
    }
}

/// One display frame of a run: the ground's place on screen, and those of
/// the player, a monster walking the other way and one standing still.
#[derive(Debug, Clone, Copy)]
struct Frame {
    ground: IVec2,
    me: IVec2,
    walker: IVec2,
    standing: IVec2,
    blends: bool,
}

/// Three seconds at `fps` over `hz` ticks a second, every frame up to
/// `jitter` seconds early or late. The player runs right and down at
/// `speed` client pixels a second.
fn run(hz: u32, fps: f64, speed: f64, jitter: f64) -> Vec<Frame> {
    let mut s = camera(hz);
    let mut m = UnitMotion::default();
    let mut out = Vec::new();
    let origin = (20_000.0, 20_000.0);
    for f in 0..(fps * 3.0) as u64 {
        let off = (((f * 7919) % 2001) as f64 / 1000.0 - 1.0) * jitter;
        let t = Duration::from_secs_f64(0.503 + f as f64 / fps + off);
        let tick = (t.as_secs_f64() * f64::from(hz)).floor() as u64;
        let way = tick as f64 * speed / f64::from(hz);
        let me = sub(origin.0 + way, origin.1 + way / 2.0);
        let walker = sub(origin.0 + 4000.0 - way, origin.1);
        let standing = sub(origin.0 + 50.0, origin.1 + 50.0);
        s.note_frame(t);
        s.observe(tick, Some(view(me, (0, 0), OpenMode::NONE)), t);
        m.observe(
            tick,
            [seen(ME, me), seen(WALKER, walker), seen(STANDING, standing)],
        );
        let shown = frame_motion(&s, t)
            .map(|a| Shown::at(&s, &m, Some(ME), a))
            .unwrap_or_default();
        let c = moving_to_client(me.0, me.1);
        // Where the tick's frame draws a client point, then the picture.
        let on_screen = |p: (u32, u32), d: IVec2| {
            let p = moving_to_client(p.0, p.1);
            IVec2::new(p.x - c.x, p.y - c.y) + d
        };
        out.push(Frame {
            ground: on_screen(sub(origin.0, origin.1), shown.world),
            me: on_screen(me, shown.unit(ME)),
            walker: on_screen(walker, shown.unit(WALKER)),
            standing: on_screen(standing, shown.unit(STANDING)),
            blends: shown.blends,
        });
    }
    // The first second settles the display rate and the tick clock.
    out.split_off(fps as usize)
}

/// On a steady display the camera and the units move the same distance on
/// every frame, to the rounding of whole pixels.
#[test]
fn camera_and_units_move_evenly_at_60_and_144_frames_a_second() {
    for hz in RATES {
        for fps in [60.0, 144.0] {
            // At 60 frames over 60 ticks every frame is a tick's own.
            let frames = run(hz, fps, 240.0, 0.0);
            let per_frame = 240.0 / fps;
            for w in frames.windows(2) {
                let ground = f64::from(w[0].ground.x - w[1].ground.x);
                assert!(
                    (ground - per_frame).abs() <= 1.01,
                    "ground {ground} px, {hz} Hz, {fps} fps"
                );
                // The walker comes towards the running player.
                let walker = f64::from(w[0].walker.x - w[1].walker.x);
                assert!(
                    (walker - 2.0 * per_frame).abs() <= 2.01,
                    "walker {walker} px, {hz} Hz, {fps} fps"
                );
            }
        }
    }
}

#[test]
fn the_player_keeps_its_place_and_a_standing_unit_its_ground() {
    for hz in RATES {
        for fps in [60.0, 75.0, 144.0, 240.0] {
            for f in run(hz, fps, 333.0, 0.001) {
                assert_eq!(f.me, IVec2::ZERO, "{hz} Hz, {fps} fps");
                assert_eq!(
                    f.standing - f.ground,
                    IVec2::new(50, 50),
                    "{hz} Hz, {fps} fps"
                );
            }
        }
    }
}

/// Moving steadily, nothing ever steps back, at any display rate.
#[test]
fn nothing_steps_back_at_any_display_rate() {
    for hz in RATES {
        for fps in [
            24.0, 30.0, 45.0, 50.0, 59.94, 60.0, 75.0, 90.0, 120.0, 144.0, 165.0, 240.0, 360.0,
        ] {
            for w in run(hz, fps, 240.0, 0.001).windows(2) {
                assert!(w[1].ground.x <= w[0].ground.x, "{hz} Hz, {fps} fps: {w:?}");
                assert!(w[1].walker.x <= w[0].walker.x, "{hz} Hz, {fps} fps: {w:?}");
            }
        }
    }
}

/// The picture blends (more positions than ticks) only where the display
/// clearly outruns the ticks.
#[test]
fn the_picture_blends_only_when_the_display_outruns_the_ticks() {
    for hz in RATES {
        for (per_tick, blends) in [
            (0.5, false),
            (0.999, false),
            (1.0, false),
            (1.08, false),
            (1.5, true),
            (2.4, true),
            (4.0, true),
        ] {
            let fps = per_tick * f64::from(hz);
            let frames = run(hz, fps, 240.0, 0.0);
            let settled = &frames[frames.len() / 2..];
            assert!(
                settled.iter().all(|f| f.blends == blends),
                "{hz} Hz, {fps} fps: blend {blends}"
            );
            if blends {
                let places: BTreeSet<i32> = settled.iter().map(|f| f.ground.x).collect();
                let ticks = settled.len() as f64 / per_tick;
                assert!(places.len() as f64 > ticks * 1.2, "{hz} Hz, {fps} fps");
            }
        }
    }
}

#[test]
fn the_blend_switch_has_a_gap_and_ignores_one_hitch() {
    for hz in RATES {
        let mut s = camera(hz);
        let mut t = Duration::from_secs(1);
        let mut run = |s: &mut SmoothCamera, per_tick: f64, frames: u32| {
            for _ in 0..frames {
                t += Duration::from_secs_f64(1.0 / (per_tick * f64::from(hz)));
                s.note_frame(t);
            }
        };
        run(&mut s, 2.4, 200);
        assert!(s.blends());
        // Between the two thresholds.
        run(&mut s, 1.25, 200);
        assert!(s.blends());
        run(&mut s, 1.0, 200);
        assert!(!s.blends());
        run(&mut s, 1.25, 200);
        assert!(!s.blends());
        run(&mut s, 2.4, 200);
        assert!(s.blends());
        // One long hitch: still blending afterwards.
        run(&mut s, 0.05, 1);
        run(&mut s, 2.4, 1);
        assert!(s.blends());
    }
}

/// The blend takes one tick period per tick the drawn tick moved on.
#[test]
fn the_blend_takes_a_tick_period_per_tick() {
    for hz in RATES {
        let mut s = camera(hz);
        let period = Duration::from_secs_f64(1.0 / f64::from(hz));
        let mut now = Duration::from_secs(1);
        s.observe(1, None, now);
        assert_eq!(s.span, period);
        now += period;
        s.observe(2, None, now);
        assert_eq!(s.span, period);
        assert!((s.alpha(now + period / 4) - 0.25).abs() < 1e-3);
        now += period * 2;
        s.observe(4, None, now);
        assert_eq!(s.span, period * 2);
        s.observe(9, None, now + period * 5);
        assert_eq!(s.span, period * MAX_TICK_GAP as u32);
    }
}

#[test]
fn the_same_tick_seen_again_keeps_the_time_base() {
    let mut s = camera(25);
    s.observe(1, Some(at(0.0, 9000.0)), ms(0));
    s.observe(2, Some(at(4.0, 9000.0)), ms(40));
    s.observe(2, Some(at(4.0, 9000.0)), ms(60));
    assert_eq!(s.alpha(ms(60)), 0.5);
}

/// A jump, a missed tick and a panel that moves the picture aside show the
/// tick's frame at once; a step as long as the margin still slides.
#[test]
fn jumps_snap_and_steps_within_the_margin_slide() {
    let step = f64::from(SNAP_PX);
    let shift = |tick: u64, to: TickView| {
        let mut s = camera(25);
        s.observe(1, Some(at(1000.0, 9000.0)), ms(0));
        s.observe(tick, Some(to), ms(40 * tick));
        s.world_shift(0.0)
    };
    assert_eq!(shift(2, at(1000.0 + step, 9000.0)), IVec2::new(SNAP_PX, 0));
    assert_eq!(shift(2, at(1000.0, 9000.0 - step)), IVec2::new(0, -SNAP_PX));
    assert_eq!(shift(2, at(1002.0 + step, 9000.0)), IVec2::ZERO);
    assert_eq!(shift(3, at(1008.0, 9000.0)), IVec2::new(8, 0));
    assert_eq!(shift(4, at(1008.0, 9000.0)), IVec2::ZERO);
    let panel = view(sub(1008.0, 9000.0), (0, 0), OpenMode::new(1).unwrap());
    assert_eq!(shift(2, panel), IVec2::ZERO);
    let none = TickView::new(
        FrameAnchor {
            player: UnitPosition::Static { sx: 1, sy: 1 },
            shake: (0, 0),
        },
        ViewCamera::new(
            FrameSize::D2GAMMA,
            OpenMode::NONE,
            ClientPos { x: 0, y: 0 },
            (0, 0),
        ),
    );
    assert_eq!(shift(2, none), IVec2::ZERO);
}

/// A shake moves the whole picture, the player too, from one tick's offset
/// to the next.
#[test]
fn a_shake_blends_for_the_ground_and_the_player_alike() {
    let mut s = camera(25);
    let pos = sub(1000.0, 9000.0);
    s.observe(1, Some(view(pos, (0, 0), OpenMode::NONE)), ms(0));
    s.observe(2, Some(view(pos, (8, -4), OpenMode::NONE)), ms(40));
    for (alpha, want) in [(0.0, (8, -4)), (0.5, (4, -2)), (1.0, (0, 0))] {
        let want = IVec2::from(want);
        assert_eq!(s.world_shift(alpha), want);
        assert_eq!(s.player_shift(alpha), want);
    }
}
