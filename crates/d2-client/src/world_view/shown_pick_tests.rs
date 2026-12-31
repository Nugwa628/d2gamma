//! The pointer hits what is drawn under it, also between ticks.

use bevy::math::IVec2;

use super::*;
use crate::bridge::click::screen_to_world;
use crate::bridge::world::{ClientUnit, MONSTER, OBJECT};
use crate::rules::camera::static_to_client;

const CHEST: UnitKey = UnitKey {
    unit_type: OBJECT,
    guid: 1,
};
const RUNNER: UnitKey = UnitKey {
    unit_type: MONSTER,
    guid: 2,
};

fn camera(own: (u32, u32), shake: (i32, i32)) -> Camera {
    let at = moving_to_client(own.0, own.1);
    Camera::new(FrameSize::D2GAMMA, OpenMode::NONE, at, shake)
}

/// A click on ground that the picture shows `shift` pixels away from the
/// last tick's frame reaches the same subtile, wherever the player has got
/// to since that frame.
#[test]
fn a_click_reaches_the_ground_drawn_under_it() {
    let drawn = camera((5000 << 16, 5000 << 16), (3, -2));
    let own = ((5000 << 16) + 0x9000, (5001 << 16) + 0x3000);
    for shift in [(0, 0), (-7, 4), (12, -5), (64, 64)] {
        let shake = click_shake(&drawn, shift, FrameSize::D2GAMMA, OpenMode::NONE, own);
        let click = camera(own, shake);
        for (sx, sy) in [(4990, 5003), (5010, 4992), (5000, 5000)] {
            // The middle of the subtile, where the frame draws it.
            let c = static_to_client(sx, sy);
            let (x, y) = (
                c.x - drawn.unit.x + drawn.view.shift_x,
                c.y + 8 - drawn.unit.y,
            );
            let on_screen = (x + shift.0, y + shift.1);
            assert_eq!(
                screen_to_world(&click, on_screen.0, on_screen.1),
                (sx, sy),
                "shift {shift:?}"
            );
        }
    }
}

#[test]
fn the_slid_camera_puts_units_where_the_picture_shows_them() {
    let drawn = camera((5000 << 16, 5000 << 16), (0, 0));
    let at = static_to_client(5004, 4998);
    let (x, y) = drawn.unit_draw(at, (0, 0));
    assert_eq!(drawn.slid((-7, 4)).unit_draw(at, (0, 0)), (x - 7, y + 4));
}

/// The hover follows each thing's own movement: a chest goes with the
/// ground, a running monster with its own blend.
#[test]
fn the_hover_is_what_is_drawn_under_the_pointer() {
    let mut world = ClientWorld::default();
    for key in [CHEST, RUNNER] {
        let mut unit = ClientUnit::new(key);
        // Standing: mode 0 is a dying monster.
        unit.mode = 1;
        world.units.insert(key, unit);
    }
    let boxed = |x: i32| (x, 100, x + 40, 160);
    let set = PickSet {
        rects: [(CHEST, boxed(100)), (RUNNER, boxed(300))].into(),
        ..PickSet::default()
    };
    let shown = Shown {
        world: IVec2::new(-60, 0),
        units: [(RUNNER, IVec2::new(60, 0))].into(),
        blends: true,
    };
    let pick = |shown: &Shown, x: i32| set.pick(&world, shown, (x, 130), None);
    let tick = Shown::default();
    assert_eq!(
        (pick(&tick, 120), pick(&tick, 320)),
        (Some(CHEST), Some(RUNNER))
    );
    assert_eq!(
        (pick(&shown, 60), pick(&shown, 380)),
        (Some(CHEST), Some(RUNNER))
    );
    assert_eq!((pick(&shown, 130), pick(&shown, 310)), (None, None));
}
