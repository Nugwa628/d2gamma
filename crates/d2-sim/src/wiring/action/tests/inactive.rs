//! Tests for the inactive store on the action wiring: the tick's compress of
//! freed rooms and the restore of the room's next population.

use super::*;
use crate::tick::TickHooks;
use crate::units::inactive::{AreaNode, InactiveStore};

fn node(fx: &Fx) -> Vec<AreaNode> {
    fx.sim.sys.hooks.inactive.as_ref().unwrap().acts[0].clone()
}

/// With the store off, nothing happens (the old behaviour).
#[test]
fn without_the_store_compress_does_nothing() {
    let mut fx = Fx::new();
    let a = fx.a;
    let m = fx.spawn(UnitType::Missile, 0, a, 5, 5);
    let mut g = std::mem::take(&mut fx.game);
    fx.sim.compress_unit(&mut g, m);
    fx.game = g;
    assert!(fx.game.lists.unit(m).is_some());
}

/// A missile is freed without a record; a monster with
/// `SaveMonsters` 0 is freed without a record; an object with S off is
/// freed; the node of the room holds nothing.
#[test]
fn missiles_and_unsaved_monsters_are_freed() {
    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    let m = fx.spawn(UnitType::Missile, 0, a, 5, 5);
    let mon = fx.spawn(UnitType::Monster, 0, a, 6, 6);
    let mut g = std::mem::take(&mut fx.game);
    fx.sim.compress_unit(&mut g, m);
    fx.sim.compress_unit(&mut g, mon);
    fx.game = g;
    assert!(fx.game.lists.unit(m).is_none());
    assert!(fx.game.lists.unit(mon).is_none());
    assert!(node(&fx).is_empty());
}

/// A living monster with node index < 8 is
/// stored (K := 1) and freed; the record carries its position, class,
/// GUID and frame; the restore of its room hands it to the host's
/// re-spawn, after the node is unlinked.
#[test]
fn a_stored_monster_is_restored_with_its_guid() {
    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    // monstats2 `restore` 1 (the monster is stored).
    std::sync::Arc::make_mut(&mut fx.sim.sys.hooks.tables)
        .combat
        .monstats2[0]
        .restore = 1;
    let mon = fx.spawn(UnitType::Monster, 0, a, 6, 6);
    fx.sim.sys.units.get_mut(mon).unwrap().node_index = 3;
    let guid = fx.sim.sys.units.get(mon).unwrap().guid;
    fx.game.frame = 77;
    let mut g = std::mem::take(&mut fx.game);
    fx.sim.compress_unit(&mut g, mon);
    fx.game = g;
    assert!(fx.game.lists.unit(mon).is_none());
    let n = node(&fx);
    assert_eq!(n.len(), 1);
    let rec = &n[0].monsters[0];
    assert_eq!((rec.class, rec.guid, rec.frame), (0, guid, 77));
    let mut g = std::mem::take(&mut fx.game);
    assert!(fx.sim.restore(&mut g, a));
    fx.game = g;
    assert!(node(&fx).is_empty());
    assert_eq!(fx.sim.sys.hooks.inactive, Some(InactiveStore::default()));
    // Spawned again with the stored GUID, in mode 1, at its place.
    let back = fx
        .game
        .lists
        .find_unit(UnitType::Monster, guid)
        .expect("the monster is back");
    assert_eq!(fx.game.lists.unit(back).and_then(|e| e.room()), Some(a));
    let r = fx.sim.sys.units.get(back).unwrap();
    assert_eq!((r.class, r.mode), (0, 1));
    assert_eq!(fx.sim.sys.hooks.path_position(back), (6, 6));
}

/// An object with unit flag 0x2000000 (S) is
/// stored and freed; the restore creates a new object (new GUID) of its
/// class and mode at its place, with unit flags 0x3000000.
#[test]
fn a_stored_object_comes_back_as_a_new_unit() {
    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    let o = fx.spawn(UnitType::Object, 3, a, 7, 4);
    fx.sim.sys.units.get_mut(o).unwrap().flags |= 0x200_0000;
    let guid = fx.sim.sys.units.get(o).unwrap().guid;
    let mut g = std::mem::take(&mut fx.game);
    fx.sim.compress_unit(&mut g, o);
    fx.game = g;
    assert!(fx.game.lists.unit(o).is_none());
    let n = node(&fx);
    assert_eq!((n[0].others[0].ty, n[0].others[0].class), (2, 3));
    let mut g = std::mem::take(&mut fx.game);
    assert!(fx.sim.restore(&mut g, a));
    fx.game = g;
    let back: Vec<_> = fx
        .game
        .lists
        .room_units(a)
        .into_iter()
        .filter(|&u| {
            fx.game
                .lists
                .unit(u)
                .is_some_and(|e| e.ty == UnitType::Object)
        })
        .collect();
    assert_eq!(back.len(), 1);
    let r = fx.sim.sys.units.get(back[0]).unwrap();
    assert_eq!((r.class, r.mode), (3, 1));
    assert_ne!(r.guid, guid);
    assert_eq!(r.flags & 0x300_0000, 0x300_0000);
    assert_eq!(fx.sim.sys.hooks.path_position(back[0]), (7, 4));
}

/// A portal (class 59) is kept: detached, not freed,
/// flags 2 |= 0x100; the restore places the same unit again with unit
/// flag 0x10.
#[test]
fn a_kept_portal_is_placed_again() {
    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    let p = fx.spawn(UnitType::Object, 59, a, 5, 3);
    let mut g = std::mem::take(&mut fx.game);
    fx.sim.compress_unit(&mut g, p);
    fx.game = g;
    assert!(fx.game.lists.unit(p).is_some_and(|e| e.room().is_none()));
    assert_ne!(fx.sim.sys.units.get(p).unwrap().flags2 & 0x100, 0);
    let mut g = std::mem::take(&mut fx.game);
    assert!(fx.sim.restore(&mut g, a));
    fx.game = g;
    assert_eq!(fx.game.lists.unit(p).and_then(|e| e.room()), Some(a));
    assert_ne!(fx.sim.sys.units.get(p).unwrap().flags & 0x10, 0);
}

/// The town round trip (q-fix-pc1-proto-items): the preset pass gives
/// every unit it creates unit flags 0x3000000, so in a level without
/// `SaveMonsters` a preset object (a waypoint, a stash; their objects
/// rows have `Restore` 1) is `S` (flag 0x2000000) and stored when its
/// room is freed, and a warp tile is stored as always; the room's restore
/// re-creates both at their places, as new units with the flags. Before
/// the fix the preset object had no flags, was freed without a record and
/// never came back.
#[test]
fn preset_objects_and_tiles_come_back_after_their_room_is_freed() {
    use crate::drlg::PresetUnit;
    use crate::world::objects::ObjectTables;
    use d2_data::tables::{Levels, Objects};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    const WAYPOINT: u32 = 0;
    const STASH: u32 = 1;
    const TILE: u32 = 3;
    let preset = |unit_type, class, x, y| PresetUnit {
        unit_type,
        class,
        x,
        y,
    };
    let mut presets = BTreeMap::new();
    presets.insert(
        (0, 0),
        vec![
            preset(2, WAYPOINT, 20, 20),
            preset(2, STASH, 12, 26),
            preset(5, TILE, 30, 10),
        ],
    );
    let mut fx = Fx::with_presets(
        &[
            (LEVEL, TileRect::new(0, 0, 8, 8)),
            (LEVEL, TileRect::new(8, 0, 8, 8)),
        ],
        presets,
    );
    // objects rows with `Restore` 1 (the waypoint and stash rows come back
    // in the live run, `test-fixtures/tests/town_round_trip.rs`); no
    // leveldefs, so `SaveMonsters` is the seam's answer (0).
    let row = |operatefn| {
        let mut o: Objects = crate::skills::fake::blank();
        o.operatefn = operatefn;
        o.restore = 1;
        o
    };
    fx.sim.create_objects(Arc::new(ObjectTables {
        objects: vec![row(23), row(0)],
        shrines: Vec::new(),
        levels: vec![crate::skills::fake::blank::<Levels>(); 150],
        objgroup: Vec::new(),
        leveldefs: Vec::new(),
    }));
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    let units_of = |fx: &Fx| {
        let mut v: Vec<(UnitType, u32, (i32, i32), u32)> = fx
            .game
            .lists
            .room_units(a)
            .into_iter()
            .map(|u| {
                let ty = fx.game.lists.unit(u).unwrap().ty;
                let r = fx.sim.sys.units.get(u).unwrap();
                (
                    ty,
                    r.class,
                    fx.sim.sys.hooks.path_position(u),
                    r.flags & 0x300_0000,
                )
            })
            .collect();
        v.sort_by_key(|e| (e.0 as u8, e.1, e.2));
        v
    };
    let made = fx.sim.with(&mut fx.game, |g, v| v.spawn_preset_units(g, a));
    assert_eq!(made, 3);
    let before = units_of(&fx);
    assert_eq!(
        before,
        vec![
            (UnitType::Object, WAYPOINT, (20, 20), 0x300_0000),
            (UnitType::Object, STASH, (12, 26), 0x300_0000),
            (UnitType::Tile, TILE, (30, 10), 0x300_0000),
        ]
    );
    // The tick frees the room: every unit compressed.
    let mut g = std::mem::take(&mut fx.game);
    for u in g.lists.room_units(a) {
        fx.sim.compress_unit(&mut g, u);
    }
    fx.game = g;
    assert!(fx.game.lists.room_units(a).is_empty());
    assert_eq!(node(&fx)[0].others.len(), 3, "three records");
    // The room's next population restores them.
    let mut g = std::mem::take(&mut fx.game);
    assert!(fx.sim.restore(&mut g, a));
    fx.game = g;
    assert_eq!(units_of(&fx), before);
    fx.assert_clean();
}

#[test]
fn monster_region_accounting_survives_unloading_and_restoring() {
    use crate::monsters::init::MonsterData;
    use crate::wiring::worldgen::tests::{Ds1s, Fx as WorldFx};
    for (not_counted, death_counted) in [(false, false), (true, false), (false, true)] {
        let mut fx = Fx::new();
        fx.sim.hooks().enable_inactive_store();
        std::sync::Arc::make_mut(&mut fx.sim.sys.hooks.tables)
            .combat
            .monstats2[0]
            .restore = 1;
        let a = fx.a;
        let mon = fx.spawn(UnitType::Monster, 0, a, 6, 6);
        fx.sim.sys.units.get_mut(mon).unwrap().node_index = 3;
        let guid = fx.sim.sys.units.get(mon).unwrap().guid;
        let mut world = WorldFx::new(Ds1s::default()).sim.world;
        *world.monsters.entry(mon) = MonsterData {
            not_counted,
            death_counted,
            ..MonsterData::default()
        };
        fx.sim.sys.hooks.monster_world = Some(Box::new(world));
        let mut game = std::mem::take(&mut fx.game);
        fx.sim.compress_unit(&mut game, mon);
        assert!(fx.sim.restore(&mut game, a));
        fx.game = game;
        let back = fx.game.lists.find_unit(UnitType::Monster, guid).unwrap();
        let data = fx.sim.sys.hooks.monster_data(back).unwrap();
        assert_eq!(
            (data.not_counted, data.death_counted),
            (not_counted, death_counted)
        );
    }
}

/// A player's hireling (unit flag bit 31, an AI owned by a player) lying
/// dead when her room goes inactive is kept: detached from the room and
/// its path, not freed, so her owner can still resurrect her in town.
#[test]
fn a_dead_hireling_is_kept_when_her_room_goes_inactive() {
    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    let merc = fx.spawn(UnitType::Monster, 0, a, 6, 6);
    {
        let r = fx.sim.sys.units.get_mut(merc).unwrap();
        r.flags |= 0x8000_0000;
        r.mode = 12;
    }
    fx.sim.sys.hooks.hireling_units.insert(merc);
    let mut g = std::mem::take(&mut fx.game);
    fx.sim.compress_unit(&mut g, merc);
    fx.game = g;
    let e = fx.game.lists.unit(merc).expect("the hireling is kept");
    assert_eq!(e.room(), None);
    let path = fx.sim.sys.hooks.paths.as_ref().and_then(|p| p.record(merc));
    assert_eq!(path.and_then(|p| p.room()), None);
    assert!(node(&fx).is_empty());
}

fn quiet(fx: &mut Fx, u: UnitId) {
    let mut g = std::mem::take(&mut fx.game);
    fx.sim.compress_unit(&mut g, u);
    fx.game = g;
}

fn wake(fx: &mut Fx, room: RoomId) {
    let mut g = std::mem::take(&mut fx.game);
    assert!(fx.sim.restore(&mut g, room));
    fx.game = g;
}

/// A monster stored because of its keep flag comes back every time, not
/// only the first, with what else is kept: "no drops" and bit 0x200.
#[test]
fn a_monster_with_a_keep_flag_survives_every_quiet_spell() {
    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    std::sync::Arc::make_mut(&mut fx.sim.sys.hooks.tables)
        .combat
        .monstats2[0]
        .restore = 1;
    let mon = fx.spawn(UnitType::Monster, 0, a, 6, 6);
    let r = fx.sim.sys.units.get_mut(mon).unwrap();
    r.flags |= 0x202_0000;
    r.flags2 |= 0x200;
    let guid = r.guid;
    let mut unit = mon;
    for round in 1..=3 {
        quiet(&mut fx, unit);
        assert!(fx.game.lists.unit(unit).is_none());
        wake(&mut fx, a);
        let back = fx.game.lists.find_unit(UnitType::Monster, guid);
        unit = back.unwrap_or_else(|| panic!("gone after round {round}"));
        let r = fx.sim.sys.units.get(unit).unwrap();
        assert_eq!(r.flags & 0x302_0000, 0x302_0000, "round {round}");
        assert_eq!(r.flags2 & 0x200, 0x200, "round {round}");
    }
}

/// A player's body is the same unit after its area was quiet, dead, on its
/// spot and still its owner's, any number of times.
#[test]
fn a_body_lies_where_it_was_after_every_quiet_spell() {
    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let a = fx.a;
    let p = fx.spawn(UnitType::Player, 1, a, 10, 10);
    let c = fx.sim.load_corpse(&mut fx.game, p).expect("a body");
    fx.sim
        .with(&mut fx.game, |g, v| v.lay_body(g, c, a, (7, 5)));
    for round in 1..=3 {
        quiet(&mut fx, c);
        let e = fx.game.lists.unit(c).expect("the body is kept");
        assert_eq!(e.room(), None);
        assert_ne!(fx.sim.sys.units.get(c).unwrap().flags2 & 0x100, 0);
        wake(&mut fx, a);
        assert_eq!(fx.game.lists.unit(c).unwrap().room(), Some(a));
        assert_eq!(fx.sim.hooks().path_position(c), (7, 5));
        let r = fx.sim.sys.units.get(c).unwrap();
        assert_eq!((r.mode, r.flags2 & 0x100), (17, 0), "round {round}");
        assert_eq!(fx.sim.bodies_of(p), [c]);
    }
    let players = fx.game.lists.units_of_type(UnitType::Player);
    assert_eq!(players.len(), 2, "the player and one body");
    fx.assert_clean();
}

#[test]
fn restored_superunique_relinks_quest_chain_and_corpse_state() {
    use crate::units::inactive::{mrec, MonsterRecord};
    use crate::wiring::action::objects::{ObjectRoute, QuestObjectCall, QuestObjectHost};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct LinkLog(Rc<RefCell<Vec<(UnitId, u8)>>>);
    impl QuestObjectHost<crate::wiring::action::tests::TestPending> for LinkLog {
        fn run(
            &mut self,
            _: &mut crate::game::Game,
            _: &mut crate::wiring::action::View<'_, crate::wiring::action::tests::TestPending>,
            _: QuestObjectCall,
        ) -> Option<ObjectRoute> {
            None
        }
        fn add_link(
            &mut self,
            _: &mut crate::game::Game,
            _: &mut crate::wiring::action::View<'_, crate::wiring::action::tests::TestPending>,
            unit: UnitId,
            chain: u8,
        ) -> bool {
            self.0.borrow_mut().push((unit, chain));
            true
        }
        fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
            self
        }
    }

    let mut fx = Fx::new();
    fx.sim.hooks().enable_inactive_store();
    let links = Rc::new(RefCell::new(Vec::new()));
    fx.sim.sys.hooks.quest_host = Some(Box::new(LinkLog(links.clone())));
    let a = fx.a;
    let rect = crate::path::CollisionRooms::subtile_rect(&fx.sim.sys.hooks.drlg, a).unwrap();

    let cases = [
        (101u32, 26u16, 19u8, false),
        (102, 6, 5, true),
        (103, 42, 31, true),
    ];
    {
        let store = fx.sim.sys.hooks.inactive.as_mut().unwrap();
        let node = store.node_mut(0, rect.x, rect.y);
        for &(guid, su, _, _) in &cases {
            node.monsters.push(MonsterRecord {
                x: 6,
                y: 6,
                class: 0,
                guid,
                bits: mrec::TYPE_FLAG_1 | mrec::SUPERUNIQUE,
                superunique: su,
                max_life: 2560,
                life: 2560,
                ..MonsterRecord::default()
            });
        }
    }

    wake(&mut fx, a);

    let recorded = links.borrow();
    for &(guid, su, chain, noselect) in &cases {
        let u = fx
            .game
            .lists
            .find_unit(UnitType::Monster, guid)
            .expect("superunique restored");
        assert!(
            recorded.contains(&(u, chain)),
            "superunique {su} must relink quest chain {chain}, got {:?}",
            *recorded
        );
        assert_eq!(
            fx.sim.sys.stats.has_state(u, 118),
            noselect,
            "superunique {su} corpse-noselect state mismatch"
        );
    }
}
