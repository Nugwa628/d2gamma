//! Monster init on the real unit records, AI store and population
//! regions, reached through population's seams.

use super::population::{isle, monsters};
use super::*;
use crate::monsters::init::type_flag;
use crate::monsters::population::{preset, MonsterInit};

/// Monster class 0 with two component choices (3 and 2 pieces): its
/// region entries get appearance variants.
fn composite(t: &mut WorldTables) {
    let m2 = &mut t.pop.monstats2[0];
    m2.components[0] = 3;
    m2.components[1] = 2;
    m2.composit_total = 2;
    m2.total_pieces = 3;
}

#[test]
fn components_come_from_the_region_entry_on_the_unit_seed() {
    let mut fx = Fx::with_tables(isle_ds1s(), composite);
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    let entry = {
        let r = fx.sim.world.pop.regions.get(ISLE as i32).unwrap();
        assert_eq!(r.entries[0].class, 0);
        r.entries[0]
    };
    assert!(entry.variant_count > 1);
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    fx.assert_clean();
    let u = monsters(&fx)[0];
    // The type init's first unit-seed draw picks the variant.
    let rec = fx.sim.action.sys.units.get(u).unwrap();
    let i = Seed::init_low(rec.init_seed).roll(i32::from(entry.variant_count));
    let md = fx.sim.world.monsters.get(u).unwrap();
    assert_eq!(md.components, entry.variants[i as usize]);
    // The found entry is not added again.
    let r = fx.sim.world.pop.regions.get(ISLE as i32).unwrap();
    assert_eq!(r.entry_count, 1);
}

#[test]
fn champion_pack_member_counts_in_the_real_region() {
    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let u = monsters(&fx)[0];
    let bosses = fx.sim.world.pop.regions.get(ISLE as i32).unwrap().bosses;
    let seed = fx.sim.action.sys.units.get(u).unwrap().seed;
    // Population's modifier 16 call, with the regions it
    // holds.
    fx.sim
        .population(&mut fx.game, |cx| cx.host.add_modifier(u, 16, cx.state));
    fx.assert_clean();
    let md = fx.sim.world.monsters.get(u).unwrap();
    assert!(md.has_flag(type_flag::BOSS | type_flag::CHAMPION));
    assert!(md.has_flag(type_flag::UNIQUE));
    assert!(md.has_umod(16));
    // The boss counter of the monster's region.
    assert_eq!(
        fx.sim.world.pop.regions.get(ISLE as i32).unwrap().bosses,
        bosses + 1
    );
    // The boss-modifier init's step 2 ran umod 1 (the name seed draw) on the unit seed.
    let mut s = seed;
    let v = s.step() as u16;
    assert_eq!(md.name_seed, v);
    // A second call does nothing (type flag 4).
    fx.sim
        .population(&mut fx.game, |cx| cx.host.add_modifier(u, 16, cx.state));
    assert_eq!(
        fx.sim.world.pop.regions.get(ISLE as i32).unwrap().bosses,
        bosses + 1
    );
}

/// A montype matrix of 4 rows: 1 and 2 are their
/// own types, 2 is nested in 1, 3 in 2 (so in 1 too); row and column 0
/// empty.
fn montype_matrix() -> d2_data::fixup::maps::EquivMatrix {
    let row = |cols: &[usize]| cols.iter().fold(0u32, |w, &c| w | 1 << c);
    d2_data::fixup::maps::EquivMatrix {
        n: 4,
        words: 1,
        bits: vec![0, row(&[1]), row(&[1, 2]), row(&[1, 2, 3])],
    }
}

#[test]
fn montype_nesting_reads_the_montype_matrix() {
    use crate::monsters::init::InitHost;
    let mut fx = Fx::with_tables(isle_ds1s(), |t| t.montype_equiv = montype_matrix());
    let got = fx.sim.host(&mut fx.game, |h| {
        [
            (1, 1),
            (2, 1),
            (3, 1),
            (3, 2),
            (1, 2),
            (2, 3),
            (0, 0),
            (0, 1),
            (1, 0),
            (4, 4),
            (0xFFFF, 1),
        ]
        .map(|(m, t)| h.montype_is(m, t))
    });
    // Nested types answer yes; parents are not of a child's type; row 0,
    // column 0 and out-of-range rows are no (unlike plain equality).
    assert_eq!(
        got,
        [true, true, true, true, false, false, false, false, false, false, false]
    );
}

#[test]
fn init_host_answers_from_the_wired_world() {
    use crate::monsters::init::InitHost;
    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    fx.assert_clean();
    let u = monsters(&fx)[0];
    let (level, before, after, inv, item) = fx.sim.host(&mut fx.game, |h| {
        let before = h.minions(u);
        h.link_minion(u, UnitId(900));
        h.link_minion(u, UnitId(901));
        (
            h.level_id(u),
            before,
            h.minions(u),
            h.has_inventory(u),
            h.has_item_at(u, 4),
        )
    });
    // The level of the unit's room; a unit in no room is in level 0.
    assert_eq!(level, ISLE as i32);
    assert_eq!(fx.sim.host(&mut fx.game, |h| h.level_id(UnitId(999))), 0);
    // The minion list, in link order; other units have none.
    assert!(before.is_empty());
    assert_eq!(after, [UnitId(900), UnitId(901)]);
    assert!(fx
        .sim
        .host(&mut fx.game, |h| h.minions(UnitId(900)))
        .is_empty());
    // No monster inventory exists in this wiring (`new_inventory` pending).
    assert!(!inv && !item);
}

#[test]
fn init_host_state_reaches_the_action_systems() {
    use crate::monsters::init::InitHost;
    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let u = monsters(&fx)[0];
    fx.sim.action.sys.hooks.x.log.clear();
    let (base, info) = fx.sim.host(&mut fx.game, |h| {
        // Base stats (layer 0) round-trip through the unit's stat list.
        h.set_stat(u, 7, 1234);
        h.set_stat(u, 6, 77);
        h.set_difficulty(2);
        InitHost::set_alignment(h, u, 1);
        ([h.stat(u, 7), h.stat(u, 6)], h.info())
    });
    fx.assert_clean();
    assert_eq!(base, [1234, 77]);
    assert_eq!(fx.sim.action.sys.stats.unit_base(u, 7, 0), 1234);
    // The type init's difficulty 2 is the game's for init, population
    // and the AI.
    assert_eq!(info.difficulty, 2);
    assert_eq!(fx.sim.world.pop_info.difficulty, 2);
    assert_eq!(fx.sim.action.sys.hooks.ai_info.difficulty, 2);
    // The alignment value goes to its pending provider
    // and into the unit's state-105 list (stat 172),
    // which the monster's 0xAA sends.
    assert_eq!(fx.sim.action.sys.hooks.x.log, [format!("align {} 1", u.0)]);
    let st = &fx.sim.action.sys.stats;
    let l = st
        .unit_list(u)
        .and_then(|r| st.list_of_state(r, 105))
        .expect("state-105 list");
    assert_eq!(st.base(l, 172, 0), 1);
    assert!(st.has_state(u, 105));
}

#[test]
fn a_lent_world_spawns_like_population() {
    // `MonsterWorld::spawn_at` (a quest's spawn from inside a timer
    // event or tick hook, world lent): the same unit as population's own
    // `place_at` (seed draws, position, monster data); Jerhyn's unit seed
    // at the start of `act-travel-lut-ama` is the case.
    let run = |lent: bool| {
        let mut fx = Fx::new(isle_ds1s());
        let (a, _) = isle(&mut fx);
        fx.sim.create_regions();
        let u = if lent {
            let game = &mut fx.game;
            fx.sim.lend(|act| {
                let s = &mut act.sys;
                let mut sim = crate::units::hooks::Sim {
                    game,
                    units: &mut s.units,
                    stats: &mut s.stats,
                    data: &s.data,
                };
                s.hooks
                    .with_monster_world(|w, h| {
                        w.spawn_at(&mut sim, h, a, 40010, 40010, 0, 1, -1, 0)
                    })
                    .flatten()
                    .flatten()
            })
        } else {
            fx.sim.population(&mut fx.game, |cx| {
                crate::monsters::population::placement::place_at(
                    cx, a, None, 40010, 40010, 0, 1, -1, 0,
                )
                .unit()
            })
        }
        .expect("placed");
        fx.assert_clean();
        let r = fx.sim.action.sys.units.get(u).unwrap();
        let seed = (r.seed, r.init_seed);
        let pos = fx.sim.action.sys.hooks.path_position(u);
        let md = fx.sim.world.monsters.get(u).is_some();
        (seed, pos, md, fx.sim.action.sys.hooks.game_seed)
    };
    let direct = run(false);
    assert!(direct.2, "type init ran");
    assert_eq!(run(true), direct);
}

#[test]
fn death_counts_in_the_region_unless_flag_2_or_aligned() {
    use crate::wiring::action::MonsterWorld;
    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let u = monsters(&fx)[0];
    let killed = |fx: &Fx| {
        fx.sim
            .world
            .pop
            .regions
            .get(ISLE as i32)
            .unwrap()
            .evil_killed
    };
    assert_eq!(killed(&fx), 0);
    // Summons and hirelings have non-hostile alignment.
    MonsterWorld::<TestPending>::count_death(&mut fx.sim.world, u, 2);
    assert_eq!(killed(&fx), 0);
    assert!(!fx.sim.world.monsters.get(u).unwrap().death_counted);
    fx.sim.world.monsters.entry(u).not_counted = true;
    MonsterWorld::<TestPending>::count_death(&mut fx.sim.world, u, 0);
    assert_eq!(killed(&fx), 0);
    assert!(!fx.sim.world.monsters.get(u).unwrap().death_counted);
    fx.sim.world.monsters.entry(u).not_counted = false;
    // An aligned (non-evil) monster does not count.
    MonsterWorld::<TestPending>::count_death(&mut fx.sim.world, u, 1);
    assert_eq!(killed(&fx), 0);
    MonsterWorld::<TestPending>::count_death(&mut fx.sim.world, u, 0);
    assert_eq!(killed(&fx), 1);
    // Repeated death notifications and a raised unit dying again do not count.
    MonsterWorld::<TestPending>::count_death(&mut fx.sim.world, u, 0);
    assert_eq!(killed(&fx), 1);
    // Flag 2 (not counted) does not count.
    fx.sim.world.monsters.entry(u).not_counted = true;
    MonsterWorld::<TestPending>::count_death(&mut fx.sim.world, u, 0);
    assert_eq!(killed(&fx), 1);
}

#[test]
fn creation_links_the_level_quest_chain() {
    let chains = |quest: u8| {
        let mut fx = Fx::with_tables(isle_ds1s(), |t| {
            t.pop.levels[ISLE as usize].quest = quest;
        });
        let (a, _) = isle(&mut fx);
        fx.sim.create_regions();
        fx.sim
            .population(&mut fx.game, |cx| preset::place_presets(cx, a));
        let u = monsters(&fx)[0];
        let want = format!("chain {} 1", u.0);
        fx.sim
            .action
            .sys
            .hooks
            .x
            .log
            .iter()
            .filter(|l| **l == want)
            .count()
    };
    assert_eq!(chains(1), 1);
    assert_eq!(chains(0), 0);
}

#[test]
fn an_event_host_spawns_a_monster_next_to_a_unit() {
    // `EventHost::spawn_monster` (a mod game's event hook, world lent): the
    // monster is placed in the room of the unit it is spawned next to; the
    // host reads the game's difficulty.
    use crate::rules::EventHost;
    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    let game = &mut fx.game;
    let (near, spawned, difficulty) = fx.sim.lend(|act| {
        act.combat(game, |cv, _| {
            let near = {
                let mut sim = crate::units::hooks::Sim {
                    game: &mut *cv.game,
                    units: &mut *cv.v.units,
                    stats: &mut *cv.v.stats,
                    data: cv.v.data,
                };
                cv.v.h
                    .with_monster_world(|w, h| {
                        w.spawn_at(&mut sim, h, a, 40010, 40010, 0, 1, -1, 0)
                    })
                    .flatten()
                    .flatten()
                    .expect("placed")
            };
            let spawned = cv.spawn_monster(0, near, 5);
            // The units near it, and the auto pickup's refusals of
            // units that are no player, item or waypoint.
            let found = spawned.map(|s| {
                (
                    cv.units_near(near, crate::units::UnitType::Monster, 10),
                    cv.units_near(near, crate::units::UnitType::Object, 10),
                    cv.pick_up(near, s),
                    cv.learn_waypoint(near, s),
                    s,
                )
            });
            if let Some((monsters, objects, picked, learned, s)) = found {
                assert!(monsters.contains(&s) && !monsters.contains(&near));
                assert!(objects.is_empty());
                assert!(!picked && !learned);
                assert!(cv.v.h.mod_pickups.is_empty());
            }
            (near, spawned, cv.difficulty())
        })
    });
    let spawned = spawned.expect("spawned");
    assert_ne!(spawned, near);
    assert_eq!(fx.game.lists.unit(spawned).and_then(|e| e.room()), Some(a));
    assert_eq!(difficulty, fx.sim.action.sys.data.difficulty);
    // Nothing lent: the plain allocation at the unit's point, in its room.
    let plain = fx
        .sim
        .action
        .combat(&mut fx.game, |cv, _| cv.spawn_monster(0, near, 5))
        .expect("allocated");
    assert_eq!(fx.game.lists.unit(plain).and_then(|e| e.room()), Some(a));
}

#[test]
fn umod_is_undead_and_finder_read_monstats() {
    use crate::monsters::init::find::{find_flag, FindQuery};
    use crate::monsters::init::InitHost;

    let mut fx = Fx::with_tables(isle_ds1s(), |t| {
        t.monstats[0].lundead = true;
        let mut living = monster_class();
        living.lundead = false;
        living.hundead = false;
        t.monstats.push(living);
        t.monstats2.push(blank());
        t.monstats_extra.push(MonstatsExtra::default());
        t.components.push([0; 16]);
        t.pop = PopTables::from_records(&t.levels, &t.monstats, &t.monstats2, &[]);
    });
    let m0 = fx.sim.action.sys.data.monsters[0];
    fx.sim.action.sys.data.monsters.push(m0);
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    let undead = fx
        .sim
        .population(&mut fx.game, |cx| {
            crate::monsters::population::placement::place_at(cx, a, None, 40010, 40010, 0, 1, -1, 0)
                .unit()
        })
        .expect("undead");
    let living = fx
        .sim
        .population(&mut fx.game, |cx| {
            crate::monsters::population::placement::place_at(cx, a, None, 40015, 40010, 1, 1, -1, 0)
                .unit()
        })
        .expect("living");
    let (is_u, is_l, found) = fx.sim.host(&mut fx.game, |h| {
        let q = FindQuery {
            x: 40010,
            y: 40010,
            r: 20,
            flags: find_flag::MONSTERS | find_flag::UNDEAD,
            exclude: None,
            limit: 0,
            line_from: (0, 0),
        };
        (
            h.is_undead(undead),
            h.is_undead(living),
            h.find_units(undead, q),
        )
    });
    assert!(is_u);
    assert!(!is_l);
    assert_eq!(found, vec![undead]);
}

#[test]
fn umod_missile_range_reads_missiles_table_and_radament_uses_347() {
    use crate::monsters::init::{callbacks, InitHost};
    use d2_data::tables::Missiles;

    let mut fx = Fx::with_tables(isle_ds1s(), |t| {
        t.monstats2[0].isatt = true;
        t.pop = PopTables::from_records(&t.levels, &t.monstats, &t.monstats2, &[]);
    });
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    let mut missiles: Vec<Missiles> = vec![blank(); 350];
    missiles[347].range = 400;
    missiles[348].range = 21;
    let mut tables = (*fx.sim.action.sys.hooks.tables).clone();
    tables.missiles = missiles;
    fx.sim.action.sys.hooks.tables = Arc::new(tables);

    let (r347, r348, r_oob) = fx.sim.host(&mut fx.game, |h| {
        (
            h.missile_range(347),
            h.missile_range(348),
            h.missile_range(999),
        )
    });
    assert_eq!(r347, Some(400));
    assert_eq!(r348, Some(21));
    assert_eq!(r_oob, None);

    // Radament death callback reads row 347 range 400 -> max(400 - 100, 100) = 300.
    let radament = fx
        .sim
        .population(&mut fx.game, |cx| {
            crate::monsters::population::placement::place_at(cx, a, None, 40010, 40010, 0, 1, -1, 0)
                .unit()
        })
        .expect("radament");
    let victim = fx
        .sim
        .population(&mut fx.game, |cx| {
            crate::monsters::population::placement::place_at(cx, a, None, 40015, 40010, 0, 1, -1, 0)
                .unit()
        })
        .expect("victim");
    let mut seed = fx.sim.action.sys.units.get(radament).unwrap().seed;
    let frame = fx.game.frame;
    fx.sim.init(&mut fx.game, |cx, h| {
        callbacks::quest_death(cx, h, radament, 0x005D_FE20);
    });
    let expected_at = frame + 40 + seed.roll(260) as i32;
    assert!(
        fx.game.timers.unit_timers(victim).into_iter().any(|id| {
            fx.game.timers.event(id).map(|e| e.0) == Some(crate::monsters::init::EVENT_UMOD as u8)
                && fx.game.timers.expire(id) == Some(expected_at)
        }),
        "expected Radament purge timer at {expected_at}"
    );
}

#[test]
fn umod_ai_param0_and_set_ai_param0_use_ai_control() {
    use crate::monsters::init::InitHost;

    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let u = monsters(&fx)[0];
    let (before, after) = fx.sim.host(&mut fx.game, |h| {
        let b = h.ai_param0(u);
        h.set_ai_param0(u, 2);
        (b, h.ai_param0(u))
    });
    assert_eq!(before, 0);
    assert_eq!(after, 2);
    assert_eq!(
        fx.sim
            .action
            .sys
            .hooks
            .ai_store()
            .control(u)
            .unwrap()
            .params[0],
        2
    );
}

#[test]
fn umod_can_raise_matches_corpse_consumable_rules() {
    use crate::monsters::init::{mode, InitHost};

    let mut fx = Fx::with_tables(isle_ds1s(), |t| {
        t.monstats[0].velocity = 6;
        t.monstats2[0].corpsesel = true;
        let mut immob = monster_class();
        immob.velocity = 0;
        t.monstats.push(immob);
        let mut m2 = blank::<Monstats2>();
        m2.corpsesel = true;
        t.monstats2.push(m2);
        t.monstats[1].monstatsex = 1;
        t.monstats_extra.push(MonstatsExtra::default());
        t.components.push([0; 16]);
        t.pop = PopTables::from_records(&t.levels, &t.monstats, &t.monstats2, &[]);
    });
    let m0 = fx.sim.action.sys.data.monsters[0];
    fx.sim.action.sys.data.monsters.push(m0);
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let u = monsters(&fx)[0];

    // Alive (NEUTRAL) and DEATH (0) are not consumable; DEAD (12) is.
    let alive = fx.sim.host(&mut fx.game, |h| h.can_raise(u));
    assert!(!alive);
    fx.sim.action.sys.units.get_mut(u).unwrap().mode = mode::DEATH;
    let dying = fx.sim.host(&mut fx.game, |h| h.can_raise(u));
    assert!(!dying);
    fx.sim.action.sys.units.get_mut(u).unwrap().mode = mode::DEAD;
    let dead = fx.sim.host(&mut fx.game, |h| h.can_raise(u));
    assert!(dead);

    // Zero velocity blocks raising.
    let immob = fx
        .sim
        .population(&mut fx.game, |cx| {
            crate::monsters::population::placement::place_at(
                cx,
                a,
                None,
                40015,
                40010,
                1,
                mode::DEAD as u8,
                -1,
                0,
            )
            .unit()
        })
        .expect("immob");
    assert!(!fx.sim.host(&mut fx.game, |h| h.can_raise(immob)));
}

#[test]
fn umod_ai_use_skill_starts_skill_mode() {
    use crate::monsters::init::{mode, InitHost};

    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let u = monsters(&fx)[0];
    fx.sim.host(&mut fx.game, |h| {
        h.ai_use_skill(u, mode::SKILL1, 340);
    });
    let want = format!("skill {} 340", u.0);
    assert!(
        fx.sim.action.sys.hooks.x.log.iter().any(|l| l == &want),
        "log: {:?}",
        fx.sim.action.sys.hooks.x.log
    );
    let rec = fx.sim.action.sys.units.get(u).unwrap();
    assert_ne!(rec.flags & crate::units::record::flags::ATTACK_PENDING, 0);
    assert_ne!(rec.flags & crate::units::record::flags::MODE_CHANGING, 0);
}

#[test]
fn umod_skill_level_reads_owner_skill_list() {
    use crate::monsters::init::InitHost;
    use crate::skills::list::{ListEntry, SkillList, NATIVE};
    use crate::units::lifecycle::AllocRequest;
    use crate::units::UnitType;

    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    let mut tables = (*fx.sim.action.sys.hooks.tables).clone();
    let mut skills = vec![skill_rec(); 280];
    skills[268].charclass = 6;
    skills[268].skilldesc = 0;
    tables.skills = skill_tables(skills);
    tables.skills.skilldesc.push(blank());
    fx.sim.action.sys.hooks.tables = Arc::new(tables);

    let req = AllocRequest {
        ty: UnitType::Player,
        class: 6,
        room: Some(a),
        add: true,
        fixed_guid: None,
        mode: 1,
        allied: true,
    };
    let owner = fx
        .sim
        .action
        .with(&mut fx.game, |g, v| v.allocate(g, &req, 40010, 40010))
        .expect("player");
    let mut list = SkillList::default();
    list.entries.push(ListEntry {
        skill: 268,
        base: 10,
        level_bonus: 2,
        owner: NATIVE,
        ..ListEntry::default()
    });
    fx.sim.action.sys.hooks.skill_lists.insert(owner, list);

    let (sw, missing) = fx.sim.host(&mut fx.game, |h| {
        (h.skill_level(owner, 268), h.skill_level(owner, 269))
    });
    assert_eq!(sw, Some(12));
    assert_eq!(missing, None);
}

#[test]
fn umod_spawn_near_places_monster_in_room() {
    use crate::monsters::init::{mode, InitHost};

    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let before = monsters(&fx);
    assert_eq!(before.len(), 1);
    let u = before[0];
    fx.sim.host(&mut fx.game, |h| {
        h.spawn_near(u, 0, mode::NEUTRAL, 1, 0);
    });
    fx.assert_clean();
    let after = monsters(&fx);
    assert_eq!(after.len(), 2);
}

#[test]
fn chaos_blocks_population_reads_quest_host() {
    use crate::monsters::population::PopWorld;
    use crate::wiring::action::{ObjectRoute, QuestObjectCall, QuestObjectHost, View};

    struct ChaosHost(bool);
    impl QuestObjectHost<TestPending> for ChaosHost {
        fn run(
            &mut self,
            _: &mut Game,
            _: &mut View<'_, TestPending>,
            _: QuestObjectCall,
        ) -> Option<ObjectRoute> {
            None
        }
        fn chaos_sanctum_cleared(&self) -> bool {
            self.0
        }
        fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
            self
        }
    }

    let mut fx = Fx::new(isle_ds1s());
    fx.sim.action.sys.hooks.quest_host = Some(Box::new(ChaosHost(true)));
    assert!(fx.sim.host(&mut fx.game, |h| h.chaos_blocks_population()));
    fx.sim.action.sys.hooks.quest_host = Some(Box::new(ChaosHost(false)));
    assert!(!fx.sim.host(&mut fx.game, |h| h.chaos_blocks_population()));
}

#[test]
fn monster_teardown_clears_combat_ai_minions_and_inventory() {
    use crate::combat::{CombatEntry, DamageRecord};
    use crate::monsters::init::InitHost;
    use crate::units::lifecycle::AllocRequest;
    use crate::units::UnitType;

    let mut fx = Fx::new(isle_ds1s());
    let (a, _) = isle(&mut fx);
    fx.sim.create_regions();
    fx.sim
        .population(&mut fx.game, |cx| preset::place_presets(cx, a));
    let u = monsters(&fx)[0];
    let item_req = AllocRequest {
        ty: UnitType::Item,
        class: 0,
        room: Some(a),
        add: true,
        fixed_guid: None,
        mode: 0,
        allied: false,
    };
    let item_keep = fx
        .sim
        .action
        .with(&mut fx.game, |g, v| v.allocate(g, &item_req, 40010, 40010))
        .expect("item");
    let entry = CombatEntry {
        attacker: (UnitType::Player, 1),
        defender: (UnitType::Monster, 1),
        record: DamageRecord::default(),
    };

    // With free_inventory = false (interact NPC), combat/AI/minions clear while equip stays.
    fx.sim.action.sys.hooks.combat_lists.insert(u, vec![entry]);
    fx.sim.world.minions.insert(u, vec![u]);
    fx.sim.world.owners.insert(u, u);
    fx.sim
        .action
        .sys
        .hooks
        .monster_equip
        .entry(u)
        .or_default()
        .insert(1, item_keep);
    assert!(fx.sim.action.sys.hooks.ai_store().control(u).is_some());
    fx.sim.host(&mut fx.game, |h| h.monster_teardown(u, false));
    assert!(!fx.sim.action.sys.hooks.combat_lists.contains_key(&u));
    assert!(fx.sim.action.sys.hooks.ai_store().control(u).is_none());
    assert!(!fx.sim.world.minions.contains_key(&u));
    assert!(!fx.sim.world.owners.contains_key(&u));
    assert!(fx.sim.action.sys.hooks.monster_equip.contains_key(&u));
    assert!(fx.sim.action.sys.units.get(item_keep).is_some());

    // With free_inventory = true, equip holdings and their item units are freed too.
    fx.sim.host(&mut fx.game, |h| h.monster_teardown(u, true));
    assert!(!fx.sim.action.sys.hooks.monster_equip.contains_key(&u));
    assert!(fx.sim.action.sys.units.get(item_keep).is_none());
}
