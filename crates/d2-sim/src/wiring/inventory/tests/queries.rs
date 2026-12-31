//! Tests for the item queries and socket effects the desk answers itself
//! (`queries.rs`): two-handed, ammo type, spell, the inputs gathered for the
//! level requirement, and the runeword step of socketing (matching a runes
//! row, running its properties, scheduling the replenish event).

use super::*;
use crate::items::tables::{AffixRec, RuneRec, SetItemRec, SkillRec, UniqueRec};
use crate::items::{flag, stat};
use crate::wiring::inventory::queries::{STAT_LEVELREQ, STAT_SINGLESKILL};

/// Two-handed (items `2handed`) and the ammo type (the primary type's
/// `shoots`), from the tables.
#[test]
fn two_handed_and_ammo_from_the_tables() {
    let mut w = World::new();
    let s = w.ground_item(TWO_HANDER, 20, 20);
    let u = w.unit(s).unwrap();
    assert!(!w.desk(|d| d.is_two_handed(u)));
    w.inv.items[TWO_HANDER].twohanded = 1;
    assert!(w.desk(|d| d.is_two_handed(u)));
    assert_eq!(w.desk(|d| d.ammo_of(u)), Some(-1), "the link's miss");
    w.tables.itemtypes[usize::from(T_SWOR)].shoots = 0;
    assert_eq!(w.desk(|d| d.ammo_of(u)), None, "blank shoots: no ammo type");
    w.tables.itemtypes[usize::from(T_SWOR)].shoots = 5;
    assert_eq!(w.desk(|d| d.ammo_of(u)), Some(5));
}

/// The book / scroll spell is the item's suffix slot 0.
#[test]
fn spell_is_suffix_slot_0() {
    let mut w = World::new();
    let k = w.ground_item(KEY, 20, 20);
    let u = w.unit(k).unwrap();
    w.items.get_mut(u).unwrap().suffix[0] = 9;
    assert_eq!(w.desk(|d| d.spell_of(u)), 9);
    assert_eq!(w.desk(|d| moves::MoveUnits::spell(d, k)), 9);
    assert_eq!(w.desk(|d| moves::MoveUnits::spell(d, 0xDEAD)), 0);
}

fn affix(levelreq: i32, class: u8, classlevelreq: i32) -> AffixRec {
    AffixRec {
        levelreq,
        class,
        classlevelreq,
        ..AffixRec::default()
    }
}

/// Level requirement inputs: items `levelreq`, the magic affix rows by id (combined
/// index + 1; the class value for the player's class), the unique and
/// set `lvl req` of the file index, the fillers (recursive), stat 92;
/// the result runs `items::inventory::level_requirement`.
#[test]
fn level_requirement_gathers_its_inputs() {
    let mut w = World::new();
    let p = w.player;
    w.tables.magic = vec![
        affix(7, 0xFF, 0),
        affix(20, CLASS as u8, 15),
        affix(30, 0, 1),
    ];
    let c = w.ground_item(CAP, 20, 20);
    let u = w.unit(c).unwrap();
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 0);
    w.inv.items[CAP].levelreq = 3;
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 3);
    // Magic: prefix 0, suffix 0, automagic; the class value for class 4.
    {
        let it = w.items.get_mut(u).unwrap();
        it.quality = q::MAGIC;
        it.prefix[0] = 2;
        it.suffix[0] = 1;
    }
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 15);
    assert_eq!(w.desk(|d| d.item_level_requirement(u, None)), 20);
    // An unknown id is skipped.
    w.items.get_mut(u).unwrap().prefix[0] = 99;
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 7);
    // Unique and set rows of the file index.
    w.tables.uniques = vec![UniqueRec {
        lvl_req: 41,
        ..UniqueRec::default()
    }];
    w.tables.setitems = vec![SetItemRec {
        lvl_req: -5,
        ..SetItemRec::default()
    }];
    {
        let it = w.items.get_mut(u).unwrap();
        it.quality = q::UNIQUE;
        it.file_index = 0;
    }
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 41);
    w.items.get_mut(u).unwrap().quality = q::SET;
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 3);
    // A filler with a higher requirement, then stat 92 on top.
    w.items.get_mut(u).unwrap().quality = q::NORMAL;
    w.state.add_inventory(u, UnitKind::Item, c);
    let f = w.ground_item(KEY, 21, 20);
    let fu = w.unit(f).unwrap();
    w.inv.items[KEY].levelreq = 25;
    w.desk(|d| {
        let mut inv = d.state.inventories.remove(&u).unwrap();
        inv.link(d, fu, None);
        d.state.inventories.insert(u, inv);
    });
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 25);
    w.set_stat(u, STAT_LEVELREQ, 4);
    assert_eq!(w.desk(|d| d.item_level_requirement(u, Some(p))), 29);
    // The InvWorld seam answers the same for the player.
    assert_eq!(
        w.desk(|d| crate::items::inventory::InvWorld::level_requirement(d, u, p)),
        29
    );
}

/// Stat 107 entries count only from an extended list; the item's plain
/// list gives none (the layer is the skill id).
#[test]
fn single_skill_entries_need_an_extended_list() {
    let mut w = World::new();
    w.tables.skills = vec![SkillRec {
        itypea1: -1,
        reqlevel: 18,
        maxlvl: 20,
        charclass: 0xFF,
    }];
    let c = w.ground_item(CAP, 20, 20);
    let u = w.unit(c).unwrap();
    w.stats.unit_set(&mut w.hooks, u, STAT_SINGLESKILL, 1, 0);
    let extended = w.stats.unit_list(u).is_some_and(|l| w.stats.is_extended(l));
    let want = if extended { 18 } else { 0 };
    assert_eq!(
        w.desk(|d| d.level_req_item(u).single_skills.len()),
        usize::from(extended)
    );
    assert_eq!(w.desk(|d| d.item_level_requirement(u, None)), want);
}

/// A sword with two keys socketed and a runes row naming them.
fn runeword_world(server: u8) -> (World, UnitId) {
    let mut w = World::new();
    w.tables.runes = vec![RuneRec {
        complete: 1,
        server,
        itype: [T_WEAP as i16, 0, 0, 0, 0, 0],
        runes: [KEY as i32, KEY as i32, 0, 0, 0, 0],
        ..RuneRec::default()
    }];
    let s = w.ground_item(SWORD, 20, 20);
    let u = w.unit(s).unwrap();
    w.set_stat(u, stat::NUMSOCKETS, 2);
    w.state.add_inventory(u, UnitKind::Item, s);
    for x in 0..2 {
        let k = w.ground_item(KEY, 30 + x, 20);
        let ku = w.unit(k).unwrap();
        w.desk(|d| {
            let mut inv = d.state.inventories.remove(&u).unwrap();
            inv.link(d, ku, None);
            d.state.inventories.insert(u, inv);
        });
    }
    (w, u)
}

/// The matching row runs, sets item flag 0x4000000 (also in the inventory
/// copy) and, with stat 252 set, schedules the replenish event 3. A
/// `server` row needs a ladder game; a socket count other than the filler
/// count matches no row.
#[test]
fn runeword_activation_on_the_socketed_item() {
    let (mut w, u) = runeword_world(0);
    w.set_stat(u, stat::REPLENISH_DURABILITY, 10);
    assert!(w.desk(|d| d.activate_runeword_on(u)));
    assert_ne!(w.items.get(u).unwrap().flags & flag::RUNEWORD, 0);
    assert_ne!(w.state.items[&u].flags & flag::RUNEWORD, 0);
    let events: Vec<_> = w
        .game
        .timers
        .unit_timers(u)
        .into_iter()
        .filter_map(|id| w.game.timers.event(id))
        .filter(|&(e, _, _)| e == 3)
        .collect();
    assert_eq!(events.len(), 1);
    assert!(w.state.errors.is_empty());

    let (mut w, u) = runeword_world(1);
    assert!(
        !w.desk(|d| d.activate_runeword_on(u)),
        "server row, no ladder"
    );
    assert_eq!(w.items.get(u).unwrap().flags & flag::RUNEWORD, 0);
    w.fields.ladder = true;
    assert!(w.desk(|d| d.activate_runeword_on(u)));
    // Fewer sockets than fillers: no row.
    let (mut w, u) = runeword_world(0);
    w.set_stat(u, stat::NUMSOCKETS, 3);
    let (me, g) = (w.me(), w.units.get(u).unwrap().guid);
    assert!(!w.desk(|d| moves::MovePending::runeword(d, me, g)));
}

#[test]
fn repair_broken_worn_item_restores_stats_and_weapon_link() {
    use crate::items::moves::iflag;

    let mut w = World::new();
    w.state.link_item_stats = true;
    w.state.equip_rules = true;
    let p = w.player;
    let base_str = w.stats.unit_total(p, 0, 0);

    let g = w.cursor_item(SWORD);
    let u = w.unit(g).unwrap();
    w.set_stat(u, 0, 25);
    assert_eq!(w.handle(&body(0x1A, g, 4)), Ok(0));
    assert_eq!(w.stats.unit_total(p, 0, 0), base_str + 25);
    assert_eq!(w.inventory().weapon_guid, g);

    w.desk(|d| d.break_item(u));
    assert_ne!(w.data(g).flags & iflag::BROKEN, 0);
    assert_eq!(w.stats.unit_total(p, 0, 0), base_str);

    w.desk(|d| d.repair_broken_item(u));
    assert_eq!(w.data(g).flags & iflag::BROKEN, 0);
    assert_ne!(w.data(g).flags & iflag::REPAIRED, 0);
    assert_eq!(w.stats.unit_total(p, 0, 0), base_str + 25);
    assert_eq!(w.inventory().weapon_guid, g);
}

#[test]
fn weapon_cleanup_breaks_zero_durability_weapon() {
    use crate::items::moves::iflag;

    let mut w = World::new();
    w.state.link_item_stats = true;
    w.state.equip_rules = true;
    w.tables.items[SWORD].durability = 10;
    w.tables.items[SWORD].nodurability = 0;
    let p = w.player;
    let base_str = w.stats.unit_total(p, 0, 0);

    let g = w.cursor_item(SWORD);
    let u = w.unit(g).unwrap();
    w.set_stat(u, 0, 15);
    w.set_stat(u, stat::MAXDURABILITY, 10);
    w.set_stat(u, stat::DURABILITY, 1);
    assert_eq!(w.handle(&body(0x1A, g, 4)), Ok(0));
    assert_eq!(w.stats.unit_total(p, 0, 0), base_str + 15);

    w.desk(|d| d.weapon_cleanup(p));
    assert_eq!(w.data(g).flags & iflag::BROKEN, 0);

    w.set_stat(u, stat::DURABILITY, 0);
    w.desk(|d| d.weapon_cleanup(p));
    assert_ne!(w.data(g).flags & iflag::BROKEN, 0);
    assert_eq!(w.stats.unit_total(p, 0, 0), base_str);
    assert_eq!(w.game.sounds.get(p).map(|s| s.event), Some(9));
}

#[test]
fn attack_cleanup_replaces_empty_stack_and_breaks_magic_throwable() {
    use crate::items::moves::iflag;

    let mut w = World::new();
    w.state.link_item_stats = true;
    w.state.equip_rules = true;
    w.inv.items[SWORD].stackable = 1;
    w.inv.items[SWORD].maxstack = 20;
    w.tables.itemtypes[usize::from(T_SWOR)].reload = 1;
    w.tables.itemtypes[usize::from(T_SWOR)].throwable = 1;
    let p = w.player;

    // Normal stackable weapon at qty 0 is removed and replaced by a reserve stack from inventory.
    let g1 = w.cursor_item(SWORD);
    let u1 = w.unit(g1).unwrap();
    w.set_stat(u1, stat::QUANTITY, 0);
    assert_eq!(w.handle(&body(0x1A, g1, 4)), Ok(0));

    let g2 = w.cursor_item(SWORD);
    let u2 = w.unit(g2).unwrap();
    w.set_stat(u2, stat::QUANTITY, 12);
    assert_eq!(w.handle(&insert(g2, 0, 0, 0)), Ok(0));
    w.drain();

    w.desk(|d| d.attack_cleanup(p));
    assert_eq!(w.inventory().body_item(4), Some(u2));
    assert_eq!(w.mode(g2), 1);

    // Magic+ throwable weapon at qty 0 breaks instead of being deleted.
    let g3 = w.cursor_item(SWORD);
    let u3 = w.unit(g3).unwrap();
    w.items.get_mut(u3).unwrap().quality = crate::items::q::MAGIC;
    w.set_stat(u3, stat::QUANTITY, 0);
    assert_eq!(w.handle(&body(0x1A, g3, 5)), Ok(0));
    w.drain();

    w.desk(|d| d.attack_cleanup(p));
    assert_eq!(w.inventory().body_item(5), Some(u3));
    assert_ne!(w.data(g3).flags & iflag::BROKEN, 0);
}

#[test]
fn item_replenish_repairs_durability_and_refills_broken_quantity() {
    use crate::items::moves::iflag;

    let mut w = World::new();
    w.state.link_item_stats = true;
    w.state.equip_rules = true;
    w.tables.items[SWORD].durability = 10;
    w.tables.items[SWORD].nodurability = 0;
    w.inv.items[SWORD].stackable = 1;
    w.inv.items[SWORD].maxstack = 20;
    let p = w.player;
    let base_str = w.stats.unit_total(p, 0, 0);

    // Self-repairing durability (stat 252).
    let g1 = w.cursor_item(SWORD);
    let u1 = w.unit(g1).unwrap();
    w.set_stat(u1, stat::MAXDURABILITY, 10);
    w.set_stat(u1, stat::DURABILITY, 4);
    w.set_stat(u1, stat::REPLENISH_DURABILITY, 20);
    assert_eq!(w.handle(&body(0x1A, g1, 4)), Ok(0));
    w.drain();

    w.desk(|d| d.run_item_replenish(u1));
    assert_eq!(w.stats.unit_total(u1, stat::DURABILITY, 0), 5);
    assert!(w.rest.sent.iter().any(|(_, m)| m.first() == Some(&0x3E)));
    assert!(w.game.timers.unit_timers(u1).into_iter().any(|id| w
        .game
        .timers
        .event(id)
        .is_some_and(|(e, _, _)| e == 3)));

    // Broken replenishing stack (stat 253) refills to 1 and repairs stats.
    let g2 = w.cursor_item(SWORD);
    let u2 = w.unit(g2).unwrap();
    w.set_stat(u2, 0, 12);
    w.set_stat(u2, stat::QUANTITY, 0);
    w.set_stat(u2, stat::REPLENISH_QUANTITY, 20);
    assert_eq!(w.handle(&body(0x1A, g2, 5)), Ok(0));
    w.desk(|d| d.break_item(u2));
    assert_ne!(w.data(g2).flags & iflag::BROKEN, 0);
    assert_eq!(w.stats.unit_total(p, 0, 0), base_str);
    w.drain();

    w.desk(|d| d.run_item_replenish(u2));
    assert_eq!(w.stats.unit_total(u2, stat::QUANTITY, 0), 1);
    assert_eq!(w.data(g2).flags & iflag::BROKEN, 0);
    assert_eq!(w.stats.unit_total(p, 0, 0), base_str + 12);
}
