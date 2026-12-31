//! The picture between ticks on real maps: the wider draw list it is made
//! from shows the tick's frame when nothing has moved, has ground beyond
//! every edge when the camera has, and changes nothing the game draws.

use std::time::Duration;

use bevy::math::IVec2;
use bevy::prelude::World;
use d2_client::app::autoplay_host::{Host, HostArgs};
use d2_client::bridge::BridgeResource;
use d2_client::scene::{self, DrawItem, Rect};
use d2_client::world_view::native_ui::is_ui;
use d2_client::world_view::node::{ComposeJob, NodeComposed};
use d2_client::world_view::present::WorldViewGpu;
use d2_client::world_view::smooth::{set_enabled, SmoothCamera, SNAP_PX};
use d2_client::world_view::unit_motion::{between, Shown, TickFrame};
use d2_client::world_view::WorldViewState;

/// What a tick's frame drew.
type Drawn = (u64, Vec<DrawItem>);

fn compose(w: &World, items: &[DrawItem], view: Rect) -> Vec<u8> {
    let assets = &w.resource::<WorldViewState>().assets;
    scene::compose(items, &assets.frames, &assets.maps, view).unwrap()
}

/// The last tick's picture, without the UI, against the one made from the
/// wider list at several shifts.
fn check_picture(w: &World) {
    let tick = w.resource::<TickFrame>();
    let wide = tick.wide.as_ref().expect("the picture moves between ticks");
    let view = tick.packed.view;
    let frames = &w.resource::<WorldViewState>().assets.frames;
    let shown = |world: IVec2| Shown {
        world,
        blends: true,
        ..Shown::default()
    };
    let ground: Vec<DrawItem> = tick.items.iter().filter(|i| !is_ui(i)).copied().collect();
    let still = compose(w, &ground, view);
    let same = compose(w, &between(tick, wide, &shown(IVec2::ZERO), frames), view);
    let off = still.iter().zip(&same).filter(|(a, b)| a != b).count();
    assert_eq!(off, 0, "tick {}: pixels off when nothing moved", tick.tick);

    let (width, height) = (view.width as i32, tick.tiles.height as i32);
    for d in [
        IVec2::new(13, -7),
        IVec2::new(SNAP_PX, SNAP_PX),
        IVec2::new(-SNAP_PX, -SNAP_PX),
    ] {
        let moved = compose(w, &between(tick, wide, &shown(d), frames), view);
        // A lit tile block cut by the frame's edge starts its light at the
        // cut, so it is lit otherwise once it is whole.
        let cut: Vec<Rect> = wide
            .iter()
            .filter_map(|(i, _)| i.shade.gradient())
            .map(|g| g.block())
            .filter(|r| {
                let there = Rect::new(r.x + d.x, r.y + d.y, r.width, r.height);
                [*r, there]
                    .iter()
                    .any(|r| r.intersect(&tick.tiles).is_some_and(|c| c != *r))
            })
            .collect();
        let cut_light = |x: i32, y: i32| {
            cut.iter()
                .any(|r| r.intersect(&Rect::new(x, y, 1, 1)).is_some())
        };
        let (mut off, mut bare, mut edge) = (0, 0, 0);
        for y in 0..height {
            for x in 0..width {
                let at = (y * width + x) as usize;
                let (fx, fy) = (x - d.x, y - d.y);
                if (0..width).contains(&fx) && (0..height).contains(&fy) {
                    let differs = moved[at] != still[(fy * width + fx) as usize];
                    off += usize::from(differs && !cut_light(fx, fy));
                } else {
                    edge += 1;
                    bare += usize::from(moved[at] == 0);
                }
            }
        }
        assert_eq!(off, 0, "tick {}: {d}: pixels off inside", tick.tick);
        // Shadows and dark art are black too; one missing floor tile is
        // 7% of the edge.
        assert!(
            bare * 100 <= edge * 5,
            "tick {}: {d}: {bare} of {edge} edge pixels bare",
            tick.tick
        );
    }
}

/// A run in town, with the picture between ticks on or off.
fn walk(smooth: bool) -> Vec<Drawn> {
    set_enabled(smooth);
    let mut host = Host::start(&HostArgs {
        new: Some(("sorceress".into(), "Smooth".into())),
        seed: Some(7),
        ..Default::default()
    })
    .unwrap();
    host.app_mut()
        .insert_resource(WorldViewGpu::new().unwrap())
        .init_resource::<NodeComposed>();
    let mut out = Vec::new();
    let mut clock = Duration::from_secs(3600);
    for n in 0..240 {
        if n % 60 == 40 {
            // C->S 0x03: run to a point, as a click on the floor sends.
            let world = host.app_mut().world_mut();
            let mut bridge = world.resource_mut::<BridgeResource>();
            let (x, y) = bridge.0.world().local().and_then(|u| u.position).unwrap();
            let (dx, dy) = [(12, 0), (0, 12), (-12, 0), (0, -12)][n / 60];
            let mut m = vec![0x03];
            m.extend_from_slice(&((i32::from(x) + dx) as u16).to_le_bytes());
            m.extend_from_slice(&((i32::from(y) + dy) as u16).to_le_bytes());
            bridge.0.send_bytes(&m).unwrap();
        }
        // A display that shows many frames a tick.
        let mut camera = host.app_mut().world_mut().resource_mut::<SmoothCamera>();
        for _ in 0..50 {
            clock += Duration::from_millis(1);
            camera.note_frame(clock);
        }
        host.step(1);
        let w = host.app_mut().world();
        let Some(job) = w.get_resource::<ComposeJob>() else {
            continue;
        };
        w.resource::<NodeComposed>()
            .0
            .store(job.seq, std::sync::atomic::Ordering::Release);
        let tick = w.resource::<TickFrame>();
        assert_eq!(tick.wide.is_some(), smooth, "tick {}", tick.tick);
        out.push((tick.tick, tick.items.to_vec()));
        if smooth && n % 30 == 29 {
            check_picture(w);
        }
    }
    set_enabled(true);
    out
}

#[test]
#[ignore = "real data: needs D2_GAME_DIR (tools/realdata-gate.sh)"]
fn the_wider_world_moves_whole_and_leaves_the_games_frames_alone() {
    let on = walk(true);
    let off = walk(false);
    assert!(on.len() > 200);
    assert_eq!(on.len(), off.len());
    for (a, b) in on.iter().zip(&off) {
        assert!(a == b, "tick {} draws something else", a.0);
    }
}
