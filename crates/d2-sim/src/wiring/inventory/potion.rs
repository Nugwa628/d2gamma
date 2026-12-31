//! Potion use from the belt (C→S 0x26) and the grid (C→S 0x20): the
//! `use_item` / `remove_used` / `consume_item` seams.
//!
//! Healing and mana potions (`hp1`–`hp5`, `mp1`–`mp5`, use entry 3) run
//! the entry 3 body from the item's
//! `misc.txt` use fields: a `healthpot` (100) / `manapot` (106) list
//! whose stat 74 / 26 is the amount over `len` base ticks (extended by what
//! is left of a running one), event 12 at its expiry, and the default
//! remove callback (state off). The regeneration tick
//! frees the list when the bar fills.
//!
//! The stamina (`vps`, entry 9) and rejuvenation (`rvs`, `rvl`, entry 5)
//! potions keep their earlier answers: their entry bodies are not settled;
//! D2Gamma's own.

use super::{InvDesk, InvError, InvRest};
use crate::items::moves::{mode, unequip_detached, Guid, MovePending, MoveUnits, Owner};
use crate::rng::Seed;
use crate::rules::Ruleset;
use crate::skills::calc::{self, CalcContext};
use crate::stats::lists::{flag, RemoveCallback, StatLists};
use crate::tick::events::event;
use crate::units::lifecycle::LifecycleHooks;
use crate::units::{UnitId, UnitType};
use d2_data::calc::Family;

/// States of the potion lists (`states.txt`).
pub const STATE_HEALTHPOT: u32 = 100;
pub const STATE_MANAPOT: u32 = 106;
/// The stamina state (the shrine's, `states.txt` 136).
pub const STATE_STAMINA: u32 = 136;
const STAT_STAMINARECOVERYBONUS: u16 = 28;
const STAT_STAMINA: u16 = 10;
const STAT_VALUE: u16 = 71;
const STAT_HPREGEN: u16 = 74;
const STAT_MANARECOVERY: u16 = 26;
const STAT_LIFE: u16 = 6;
const STAT_MANA: u16 = 8;
const STAT_ENERGY: u16 = 1;
const STAT_VITALITY: u16 = 3;
const POTION_LIST_FLAGS: u32 = flag::NEWLENGTH;
pub const POTION_REMOVE_CALLBACK: RemoveCallback = RemoveCallback(0x0056_E900);
const REMOVED_FLAG: u32 = 0x20;
const BELT_REMOVED_ACTION: u8 = 0x0F;

/// Life factor: a player of class
/// 0 / 3 / 6 (Amazon, Paladin, Assassin) ×1.5 (v + (v >> 1)), class 4 (Barbarian) ×2, other classes ×1; a
/// non-player ×2.
pub fn life_factor(player: Option<u32>, v: i32) -> i32 {
    match player {
        Some(0 | 3 | 6) => v.wrapping_add(v >> 1),
        Some(4) | None => v.wrapping_mul(2),
        Some(_) => v,
    }
}

/// Mana factor: a player of class
/// 0 / 3 / 6 ×1.5, class 1 / 2 / 5 (Sorceress, Necromancer, Druid) ×2, others and non-players ×1.
pub fn mana_factor(player: Option<u32>, v: i32) -> i32 {
    match player {
        Some(0 | 3 | 6) => v.wrapping_add(v >> 1),
        Some(1 | 2 | 5) => v.wrapping_mul(2),
        _ => v,
    }
}

/// The items formula context: the unit the item acts on, every parameter
/// 0, functions `min`, `max`, `rand` (the unit's seed) and `stat`, then a
/// mod game's items functions from the game's rules.
struct ItemCalc<'x> {
    stats: &'x StatLists,
    seed: &'x mut Seed,
    rules: &'x Ruleset,
    unit: UnitId,
    /// `stat(19, …)` was asked: the attack-rating getter is
    /// not reachable from the inventory desk.
    unwritten: bool,
}

impl CalcContext for ItemCalc<'_> {
    fn function_count(&self) -> u8 {
        4
    }
    fn arity(&self, _index: u8) -> u8 {
        2
    }
    fn param(&mut self, _c: i32) -> i32 {
        0
    }
    fn call(&mut self, index: u8, a: &[i32]) -> i32 {
        match index {
            0 => a[0].min(a[1]),
            1 => a[0].max(a[1]),
            2 => calc::rand(self.seed, a[0], a[1]),
            _ => {
                let n = self.stats.data().stats.len();
                let Some(s) = u16::try_from(a[0]).ok().filter(|&s| usize::from(s) < n) else {
                    return 0;
                };
                match (s, a[1]) {
                    (19, _) => {
                        self.unwritten = true;
                        0
                    }
                    (_, 1) => self.stats.unit_base(self.unit, s, 0),
                    _ => self.stats.unit_total(self.unit, s, 0),
                }
            }
        }
    }
    fn mod_calc(&self) -> Option<(Family, Ruleset)> {
        calc::mod_calc(self.rules, Family::Items)
    }
}

struct TimedBlend {
    u: UnitId,
    ty: UnitType,
    guid: u32,
    state: u32,
    frame: i32,
    rem: i32,
    len: i32,
    base_len: i32,
    stat: u16,
    v: i32,
    schedule_remove: bool,
}

impl<H: LifecycleHooks, R: InvRest + ?Sized> InvDesk<'_, '_, H, R> {
    fn send_hp_fraction(&mut self, u: UnitId, threshold: bool) {
        if self.econ.units.get(u).map(|r| r.ty) != Some(UnitType::Player) {
            return;
        }
        let hp = self.econ.stats.unit_total(u, STAT_LIFE, 0);
        let max = self.econ.stats.max_life(u);
        let f = crate::stats::life_fraction(hp, max);
        let last = self
            .econ
            .stats
            .unit_total(u, crate::stats::stat::LAST_SENT_HP_PCT, 0);
        if !threshold || crate::stats::fraction_changed(f, last) {
            let e = &mut *self.econ;
            let mut sim = crate::units::hooks::Sim {
                game: &mut *e.game,
                units: &mut *e.units,
                stats: &mut *e.stats,
                data: e.data,
            };
            e.hooks.send_life_fraction(&mut sim, u, f);
            sim.stats
                .unit_set(e.hooks, u, crate::stats::stat::LAST_SENT_HP_PCT, f, 0);
        }
    }

    fn item_record_copy(
        &self,
        item: Guid,
    ) -> Option<(usize, crate::items::inventory::tables::InvItemRec)> {
        let i = self.item_unit(item)?;
        let idx = self.state.items.get(&i)?.record;
        Some((idx, *self.tables.item(idx)?))
    }

    /// `eval(calc)` of the items family (`(U, I, calc)`).
    fn item_calc(&mut self, u: UnitId, offset: u32) -> i32 {
        let Some(rec) = self.econ.units.get_mut(u) else {
            return 0;
        };
        let mut ctx = ItemCalc {
            stats: &*self.econ.stats,
            seed: &mut rec.seed,
            rules: self.econ.hooks.rules(),
            unit: u,
            unwritten: false,
        };
        let v = calc::eval(&self.tables.item_use.code, offset, &mut ctx);
        if ctx.unwritten {
            self.state
                .errors
                .push(InvError::Unwritten("items calc stat 19 (attack rating)"));
        }
        v
    }

    fn apply_timed_blend(&mut self, list: &mut Option<crate::stats::lists::ListId>, b: TimedBlend) {
        let e = b.frame.wrapping_add(b.rem).wrapping_add(b.len);
        let l = match *list {
            Some(l) => l,
            None => {
                let s = &mut *self.econ.stats;
                let l = s.alloc(POTION_LIST_FLAGS, e, b.ty.index() as u32, b.guid);
                s.set_state(l, b.state);
                s.toggle_state(b.u, b.state, true);
                let r = self.econ.game.lists.queue_update(b.u);
                self.note_list(r);
                if b.ty != UnitType::Player {
                    let g = &mut *self.econ.game;
                    g.timers.cancel_unit_events(b.u, event::STAT_REGEN, None);
                    let r = g.schedule_event(
                        b.u,
                        u32::from(event::STAT_REGEN),
                        b.frame.wrapping_add(1),
                        None,
                        0,
                        0,
                    );
                    if let Err(err) = r {
                        self.state.errors.push(InvError::Economy(err.into()));
                    }
                }
                let s = &mut *self.econ.stats;
                s.set_remove_callback(l, Some(POTION_REMOVE_CALLBACK));
                s.attach(&mut *self.econ.hooks, b.u, l, true);
                *list = Some(l);
                l
            }
        };
        let s = &mut *self.econ.stats;
        s.set_expire(l, e);
        if b.schedule_remove {
            let r =
                self.econ
                    .game
                    .schedule_event(b.u, u32::from(event::REMOVE_STATE), e, None, 0, 0);
            if let Err(err) = r {
                self.state.errors.push(InvError::Economy(err.into()));
            }
        }
        let s = &mut *self.econ.stats;
        let old = s.base(l, b.stat, 0);
        let base_rem = self.econ.game.tick_rate.base_ticks(b.rem);
        let d = b.base_len.wrapping_add(base_rem);
        if d > 0 {
            let value = old.wrapping_mul(base_rem).wrapping_add(b.v).wrapping_div(d);
            s.set(&mut *self.econ.hooks, l, b.stat, value, 0, Some(b.u));
        }
    }

    pub fn use_entry3(&mut self, u: UnitId, item: Guid) -> bool {
        self.use_consumable(u, item, true)
    }

    pub fn use_entry4(&mut self, u: UnitId, item: Guid) -> bool {
        self.use_consumable(u, item, false)
    }

    fn use_consumable(&mut self, u: UnitId, item: Guid, with_class_bonus: bool) -> bool {
        let Some((_, rec)) = self.item_record_copy(item) else {
            return false;
        };
        let Some((ty, guid, class)) = self.econ.units.get(u).map(|r| (r.ty, r.guid, r.class))
        else {
            return false;
        };
        let player = (ty == UnitType::Player).then_some(class);
        let frame = self.econ.game.frame;
        let base_len = self.item_calc(u, rec.use_len);
        let len = self.econ.game.ticks(base_len);
        let state = i32::from(rec.use_state);
        let mut list = None;
        let mut rem = 0i32;
        if len > 0 {
            let count = self.econ.stats.data().states.count();
            if state < 1 || state as usize >= count {
                return false;
            }
            list = self.econ.stats.list_by_state_flags(u, state as u32, 0);
            if let Some(l) = list {
                rem = self.econ.stats.expire(l).wrapping_sub(frame);
            }
        }
        let n_stats = self.econ.stats.data().stats.len();
        let mut used = false;
        let mut life_restored = false;
        for k in 0..3 {
            let Some(stat) = u16::try_from(rec.use_stat[k])
                .ok()
                .filter(|&s| usize::from(s) < n_stats)
            else {
                break;
            };
            let mut v = self.item_calc(u, rec.use_calc[k]);
            if with_class_bonus {
                let draw = match stat {
                    STAT_HPREGEN | STAT_LIFE => {
                        if stat == STAT_HPREGEN {
                            v = v.wrapping_shl(8);
                        }
                        v = life_factor(player, v);
                        Some(STAT_VITALITY)
                    }
                    STAT_MANARECOVERY | STAT_MANA => {
                        if stat == STAT_MANARECOVERY {
                            v = v.wrapping_shl(8);
                        }
                        v = mana_factor(player, v);
                        Some(STAT_ENERGY)
                    }
                    _ => None,
                };
                if let Some(c) = draw {
                    let a = self.econ.stats.unit_total(u, c, 0);
                    if a > 0 {
                        if let Some(r) = self.econ.units.get_mut(u) {
                            let r1 = r.seed.roll(a) as i32;
                            let r2 = r.seed.roll(100) as i32;
                            if r2 < r1 >> 1 {
                                v = v.wrapping_mul(2);
                            }
                        }
                    }
                }
            } else if matches!(stat, STAT_HPREGEN | STAT_MANARECOVERY) {
                v = v.wrapping_shl(8);
            }
            let shift = u32::from(self.econ.stats.data().stats.valshift(stat));
            v = v.wrapping_shl(shift);
            if v <= 0 {
                continue;
            }
            if stat == STAT_LIFE {
                life_restored = true;
            }
            if player.is_some() && matches!(stat, STAT_LIFE | STAT_HPREGEN) {
                v = golem_share(self, u, v);
            }
            if len <= 0 {
                let cur = self.econ.stats.unit_total(u, stat, 0);
                let max = self.tables.item_use.maxstat.get(usize::from(stat));
                if let Some(max) = max
                    .and_then(|&m| u16::try_from(m).ok())
                    .filter(|&m| usize::from(m) < n_stats)
                {
                    let m = self.econ.stats.unit_total(u, max, 0);
                    if cur.wrapping_add(v) > m {
                        v = m.wrapping_sub(cur);
                    }
                }
                let s = &mut *self.econ.stats;
                s.unit_add(&mut *self.econ.hooks, u, stat, v, 0);
            } else {
                self.apply_timed_blend(
                    &mut list,
                    TimedBlend {
                        u,
                        ty,
                        guid,
                        state: state as u32,
                        frame,
                        rem,
                        len,
                        base_len,
                        stat,
                        v,
                        schedule_remove: k == 0,
                    },
                );
            }
            used = true;
        }
        if life_restored {
            self.send_hp_fraction(u, true);
        }
        used
    }

    pub fn use_entry5(&mut self, u: UnitId, item: Guid) -> bool {
        let Some((_, rec)) = self.item_record_copy(item) else {
            return false;
        };
        let Some((ty, guid)) = self.econ.units.get(u).map(|r| (r.ty, r.guid)) else {
            return false;
        };
        let frame = self.econ.game.frame;
        let base_len = self.item_calc(u, rec.use_len);
        let len = self.econ.game.ticks(base_len);
        let state = i32::from(rec.use_state);
        let mut list = None;
        let mut rem = 0i32;
        if len > 0 {
            let count = self.econ.stats.data().states.count();
            if state < 1 || state as usize >= count {
                return false;
            }
            list = self.econ.stats.list_by_state_flags(u, state as u32, 0);
            if let Some(l) = list {
                rem = self.econ.stats.expire(l).wrapping_sub(frame);
            }
        }
        let n_stats = self.econ.stats.data().stats.len();
        let mut applied = false;
        let mut hp_modified = false;
        for k in 0..3 {
            let Some(stat) = u16::try_from(rec.use_stat[k])
                .ok()
                .filter(|&s| usize::from(s) < n_stats)
            else {
                continue;
            };
            let Some(max_stat) = self
                .tables
                .item_use
                .maxstat
                .get(usize::from(stat))
                .and_then(|&m| u16::try_from(m).ok())
                .filter(|&m| usize::from(m) < n_stats)
            else {
                continue;
            };
            let pct = self.item_calc(u, rec.use_calc[k]);
            if pct <= 0 {
                continue;
            }
            let max_val = self.econ.stats.unit_total(u, max_stat, 0);
            let mut add_val = if pct == 100 {
                max_val
            } else {
                (i64::from(max_val) * i64::from(pct) / 100) as i32
            };
            if stat == STAT_LIFE {
                hp_modified = true;
            }
            if ty == UnitType::Player && matches!(stat, STAT_LIFE | STAT_HPREGEN) {
                add_val = golem_share(self, u, add_val);
            }
            if len <= 0 {
                let cur = self.econ.stats.unit_total(u, stat, 0);
                if cur.wrapping_add(add_val) > max_val {
                    add_val = max_val.wrapping_sub(cur);
                }
                let s = &mut *self.econ.stats;
                s.unit_add(&mut *self.econ.hooks, u, stat, add_val, 0);
            } else {
                self.apply_timed_blend(
                    &mut list,
                    TimedBlend {
                        u,
                        ty,
                        guid,
                        state: state as u32,
                        frame,
                        rem,
                        len,
                        base_len,
                        stat,
                        v: add_val,
                        schedule_remove: k == 0,
                    },
                );
            }
            applied = true;
        }
        if hp_modified {
            self.send_hp_fraction(u, false);
        }
        applied
    }

    pub fn use_entry6(&mut self, u: UnitId, item: Guid) -> bool {
        let Some((idx, _)) = self.item_record_copy(item) else {
            return false;
        };
        let cstates = self
            .tables
            .item_use
            .cstate
            .get(idx)
            .copied()
            .unwrap_or([-1, -1]);
        let state_count = self.econ.stats.data().states.count();
        let mut applied = false;
        for cs in cstates {
            if cs > 0 && (cs as usize) < state_count {
                let st = cs as u32;
                if self.econ.stats.list_by_state_flags(u, st, 0).is_some() {
                    let s = &mut *self.econ.stats;
                    s.free_state_list(&mut *self.econ.hooks, u, st);
                }
                if self.econ.stats.has_state(u, st) {
                    self.econ.stats.toggle_state(u, st, false);
                    let r = self.econ.game.lists.queue_update(u);
                    self.note_list(r);
                }
                applied = true;
            }
        }
        if self.use_entry9(u, item) {
            applied = true;
        }
        applied
    }

    pub fn use_entry8(&mut self, u: UnitId, item: Guid) -> bool {
        let Some(iu) = self.item_unit(item) else {
            return false;
        };
        let n_stats = self.econ.stats.data().stats.len();
        let Some(stat) = self
            .econ
            .items
            .get(iu)
            .and_then(|d| u16::try_from(d.file_index).ok())
            .filter(|&s| usize::from(s) < n_stats)
        else {
            return false;
        };
        let v = self.econ.stats.unit_total(iu, STAT_VALUE, 0);
        if v == 0 {
            return false;
        }
        let s = &mut *self.econ.stats;
        s.unit_add(&mut *self.econ.hooks, u, stat, v, 0);
        true
    }

    pub fn use_entry9(&mut self, u: UnitId, item: Guid) -> bool {
        let Some((_, rec)) = self.item_record_copy(item) else {
            return false;
        };
        let Some((ty, guid)) = self.econ.units.get(u).map(|r| (r.ty, r.guid)) else {
            return false;
        };
        let state = i32::from(rec.use_state);
        let state_count = self.econ.stats.data().states.count();
        if state < 1 || state as usize >= state_count {
            return false;
        }
        let base_len = self.item_calc(u, rec.use_len);
        if base_len <= 0 {
            return false;
        }
        let len = self.econ.game.ticks(base_len);
        let frame = self.econ.game.frame;
        let existing = self.econ.stats.list_by_state_flags(u, state as u32, 0);
        let rem = existing.map_or(0, |l| self.econ.stats.expire(l).wrapping_sub(frame));
        let expire = frame.wrapping_add(rem).wrapping_add(len);
        let l = match existing {
            Some(l) => l,
            None => {
                let s = &mut *self.econ.stats;
                let l = s.alloc(POTION_LIST_FLAGS, 0, ty.index() as u32, guid);
                s.set_state(l, state as u32);
                s.toggle_state(u, state as u32, true);
                let r = self.econ.game.lists.queue_update(u);
                self.note_list(r);
                let s = &mut *self.econ.stats;
                s.set_remove_callback(l, Some(POTION_REMOVE_CALLBACK));
                s.attach(&mut *self.econ.hooks, u, l, true);
                l
            }
        };
        if expire != 0 {
            self.econ.stats.set_expire(l, expire);
            let r = self.econ.game.schedule_event(
                u,
                u32::from(event::REMOVE_STATE),
                expire,
                None,
                0,
                0,
            );
            if let Err(err) = r {
                self.state.errors.push(InvError::Economy(err.into()));
            }
        }
        let n_stats = self.econ.stats.data().stats.len();
        for k in 0..3 {
            let Some(stat) = u16::try_from(rec.use_stat[k])
                .ok()
                .filter(|&s| usize::from(s) < n_stats)
            else {
                continue;
            };
            let v = self.item_calc(u, rec.use_calc[k]);
            if v != 0 {
                let s = &mut *self.econ.stats;
                s.set(&mut *self.econ.hooks, l, stat, v, 0, Some(u));
                if stat == STAT_STAMINARECOVERYBONUS && v > 0 {
                    let max_stam = self.econ.stats.max_stamina(u);
                    let cur_stam = self.econ.stats.unit_total(u, STAT_STAMINA, 0);
                    if cur_stam < max_stam {
                        let s = &mut *self.econ.stats;
                        s.unit_set(
                            &mut *self.econ.hooks,
                            u,
                            STAT_STAMINA,
                            max_stam.wrapping_add(0x100),
                            0,
                        );
                    }
                }
            }
        }
        true
    }

    /// `remove_used` of a belt item:
    /// S→C 0x9C action 0xF with the bit-stream flag
    /// 0x20, sent now, then the item leaves the belt and is freed
    /// (the belt potion is gone the frame it is drunk). The client sees `3F`, then `9C 0F 14 …` with
    /// item flags 0x30, in the 0x26's own frame.
    pub fn remove_belt_item(&mut self, player: Owner, item: Guid) {
        let Some(u) = self.item_unit(item) else {
            return;
        };
        let Some(p) = self.unit_of(player) else {
            return;
        };
        let _ = self.send_item_world(p, u, BELT_REMOVED_ACTION, REMOVED_FLAG);
        self.free_item(item);
    }

    /// The consumption of a stored item (a used scroll or a
    /// potion drunk from the grid): the removal message (0x9D action 5,
    /// flag 0x20) with the stored page, then the item leaves the
    /// inventory and is freed.
    pub fn remove_used_item(&mut self, player: Owner, item: Guid) {
        let Some(u) = self.item_unit(item) else {
            return;
        };
        let Some(p) = self.unit_of(player) else {
            return;
        };
        let page = self.page(item);
        let _ = self.send_item_page(p, u, REMOVED_FLAG, page);
        self.free_item(item);
    }

    /// Deletes a held item by the item's mode: 0 stored: the
    /// removal message (flag 0x20) with the stored page, unlink, freed;
    /// 1 equipped: the detached take-off `(.., 1)`
    /// ([`unequip_detached`]; not freed, the next unit update sends the
    /// removal); 4 cursor: the cursor consume; any other
    /// mode (belt, ground): nothing.
    pub fn delete_held_item(&mut self, player: UnitId, item: UnitId) {
        let g = self.guid_of(item);
        match self.mode(g) {
            mode::STORED => {
                let page = self.page(g);
                let _ = self.send_item_page(player, item, REMOVED_FLAG, page);
                self.free_item(g);
            }
            mode::EQUIPPED => {
                if let Some(o) = self.owner_of(player) {
                    let loc = self.body_loc(g);
                    let _ = unequip_detached(self, o, loc);
                }
            }
            mode::CURSOR => {
                self.take_cursor(player, item);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The potion factors: life ×1.5 for classes 0 / 3 / 6, ×2 for 4 and
    /// non-players; mana ×1.5 for 0 / 3 / 6, ×2 for 1 / 2 / 5.
    #[test]
    fn class_factors() {
        let v = 7680;
        let life: Vec<i32> = (0..7).map(|c| life_factor(Some(c), v)).collect();
        assert_eq!(life, [11520, 7680, 7680, 11520, 15360, 7680, 11520]);
        assert_eq!(life_factor(None, v), 15360);
        let mana: Vec<i32> = (0..7).map(|c| mana_factor(Some(c), v)).collect();
        assert_eq!(mana, [11520, 15360, 15360, 11520, 7680, 15360, 11520]);
        assert_eq!(mana_factor(None, v), 7680);
    }

    #[test]
    fn pspell_4_5_6_8_9_data_driven() {
        use crate::items::inventory::tables::InvItemRec;
        use crate::wiring::inventory::tests::{insert, inv_tables, item_tables, msg, World};

        let mut inv = inv_tables();
        // Bytecode constants: 0=35, 3=100, 6=750, 10=5000, 14=50, 17=10, 20=20.
        inv.item_use.code = vec![
            0x07, 35, 0x00, // 0: 35
            0x07, 100, 0x00, // 3: 100
            0x08, 0xEE, 0x02, 0x00, // 6: 750
            0x08, 0x88, 0x13, 0x00, // 10: 5000
            0x07, 50, 0x00, // 14: 50
            0x07, 10, 0x00, // 17: 10
            0x07, 20, 0x00, // 20: 20
        ];
        inv.item_use.maxstat = vec![-1; 100];
        inv.item_use.maxstat[6] = 7;
        inv.item_use.maxstat[8] = 9;
        inv.item_use.maxstat[10] = 11;
        inv.item_use.cstate = vec![[-1, -1]; inv.items.len()];

        let push_item = |inv: &mut crate::items::inventory::InvTables,
                         rec: InvItemRec,
                         cs: [i16; 2]|
         -> usize {
            let idx = inv.items.len();
            inv.items.push(rec);
            inv.item_use.cstate.push(cs);
            idx
        };

        let rvl = push_item(
            &mut inv,
            InvItemRec {
                code: *b"rvl ",
                type_: 0,
                invwidth: 1,
                invheight: 1,
                useable: 1,
                pspell: 5,
                use_stat: [6, 8, -1],
                use_calc: [3, 3, u32::MAX],
                use_len: u32::MAX,
                ..Default::default()
            },
            [-1, -1],
        );
        let vps = push_item(
            &mut inv,
            InvItemRec {
                code: *b"vps ",
                type_: 0,
                invwidth: 1,
                invheight: 1,
                useable: 1,
                pspell: 9,
                use_state: STATE_STAMINA as i16,
                use_stat: [STAT_STAMINARECOVERYBONUS as i16, -1, -1],
                use_calc: [10, u32::MAX, u32::MAX],
                use_len: 6,
                ..Default::default()
            },
            [-1, -1],
        );
        let yps = push_item(
            &mut inv,
            InvItemRec {
                code: *b"yps ",
                type_: 0,
                invwidth: 1,
                invheight: 1,
                useable: 1,
                pspell: 6,
                use_state: 101,
                use_stat: [45, 46, -1],
                use_calc: [14, 17, u32::MAX],
                use_len: 6,
                ..Default::default()
            },
            [2, -1],
        );
        let elx = push_item(
            &mut inv,
            InvItemRec {
                code: *b"elx ",
                type_: 0,
                invwidth: 1,
                invheight: 1,
                useable: 1,
                pspell: 8,
                ..Default::default()
            },
            [-1, -1],
        );
        let hpo = push_item(
            &mut inv,
            InvItemRec {
                code: *b"hpo ",
                type_: 0,
                invwidth: 1,
                invheight: 1,
                useable: 1,
                pspell: 4,
                use_stat: [6, -1, -1],
                use_calc: [20, u32::MAX, u32::MAX],
                use_len: u32::MAX,
                ..Default::default()
            },
            [-1, -1],
        );

        let mut it = item_tables();
        while it.items.len() < inv.items.len() {
            it.items.push(crate::items::tables::ItemRec {
                code: inv.items[it.items.len()].code,
                ..Default::default()
            });
        }
        let mut w = World::with_tables(inv);
        w.tables = it;
        let p = w.player;
        w.stats.unit_set(&mut w.hooks, p, 7, 1000 << 8, 0);
        w.stats.unit_set(&mut w.hooks, p, 6, 1 << 8, 0);
        w.stats.unit_set(&mut w.hooks, p, 9, 100 << 8, 0);
        w.stats.unit_set(&mut w.hooks, p, 8, 10 << 8, 0);
        w.stats.unit_set(&mut w.hooks, p, 11, 80 << 8, 0);
        w.stats.unit_set(&mut w.hooks, p, 10, 1 << 8, 0);

        // pSpell 4: simple flat heal (no class multiplier).
        let g_hpo = w.cursor_item(hpo);
        assert_eq!(w.handle(&insert(g_hpo, 0, 0, 0)), Ok(0));
        assert_eq!(w.handle(&msg(0x20, &[g_hpo, 0, 0])), Ok(0));
        assert_eq!(w.stats.unit_total(p, 6, 0), (1 << 8) + 20);
        assert!(w.unit(g_hpo).is_none());

        // pSpell 5: rvl restores 100% life & mana.
        let g_rvl = w.cursor_item(rvl);
        assert_eq!(w.handle(&insert(g_rvl, 0, 0, 0)), Ok(0));
        assert_eq!(w.handle(&msg(0x20, &[g_rvl, 0, 0])), Ok(0));
        assert_eq!(w.stats.unit_total(p, 6, 0), 1000 << 8);
        assert_eq!(w.stats.unit_total(p, 8, 0), 100 << 8);
        assert!(w.unit(g_rvl).is_none());

        // pSpell 9: vps refills stamina and stacks 750 base ticks twice = 1500.
        let g_v1 = w.cursor_item(vps);
        assert_eq!(w.handle(&insert(g_v1, 0, 0, 0)), Ok(0));
        assert_eq!(w.handle(&msg(0x20, &[g_v1, 0, 0])), Ok(0));
        assert_eq!(w.stats.unit_total(p, 10, 0), (80 << 8) + 0x100);
        let l = w
            .stats
            .list_by_state_flags(p, STATE_STAMINA, 0)
            .expect("stamina list");
        let exp1 = w.stats.expire(l);
        assert_eq!(exp1 - w.game.frame, w.game.ticks(750));
        let g_v2 = w.cursor_item(vps);
        assert_eq!(w.handle(&insert(g_v2, 0, 0, 0)), Ok(0));
        assert_eq!(w.handle(&msg(0x20, &[g_v2, 0, 0])), Ok(0));
        assert_eq!(w.stats.expire(l) - w.game.frame, w.game.ticks(1500));

        // pSpell 6: yps clears poison (state 2) and grants +50 poison res, +10 max poison res.
        w.stats.toggle_state(p, 2, true);
        let g_yps = w.cursor_item(yps);
        assert_eq!(w.handle(&insert(g_yps, 0, 0, 0)), Ok(0));
        assert_eq!(w.handle(&msg(0x20, &[g_yps, 0, 0])), Ok(0));
        assert!(!w.stats.has_state(p, 2));
        assert!(w.stats.has_state(p, 101));
        assert_eq!(w.stats.unit_total(p, 45, 0), 50);
        assert_eq!(w.stats.unit_total(p, 46, 0), 10);
        assert!(w.unit(g_yps).is_none());

        // pSpell 8: elx adds item's STAT_VALUE (71) to stat indexed by file_index.
        let g_elx = w.cursor_item(elx);
        let u_elx = w.unit(g_elx).unwrap();
        w.items.get_mut(u_elx).unwrap().file_index = 13;
        w.stats.unit_set(&mut w.hooks, u_elx, STAT_VALUE, 5, 0);
        assert_eq!(w.handle(&insert(g_elx, 0, 0, 0)), Ok(0));
        assert_eq!(w.handle(&msg(0x20, &[g_elx, 0, 0])), Ok(0));
        assert_eq!(w.stats.unit_total(p, 13, 0), 5);
        assert!(w.unit(g_elx).is_none());
    }
}

/// The desk's answers: the pet and the table value from the rest, the
/// unit records and the heal on the desk's stats.
impl<H: LifecycleHooks, R: InvRest + ?Sized> GolemWorld for InvDesk<'_, '_, H, R> {
    type Unit = UnitId;
    fn first_pet(&mut self, player: UnitId, t: i32) -> Option<UnitId> {
        let o = self.owner_of(player)?;
        let pet = self.rest.first_pet(o, t)?;
        self.unit_of(pet)
    }
    fn is_monster(&self, u: UnitId) -> bool {
        self.econ
            .units
            .get(u)
            .is_some_and(|r| r.ty == UnitType::Monster)
    }
    fn class(&self, u: UnitId) -> u16 {
        self.econ.units.get(u).map_or(u16::MAX, |r| r.class as u16)
    }
    fn golem_param6(&self) -> Option<i32> {
        self.rest.monster_skill1_param6(BLOOD_GOLEM)
    }
    fn heal(&mut self, u: UnitId, x: i32) -> i32 {
        if x <= 0 {
            return 0;
        }
        let mut x = x;
        let mut life = self.econ.stats.unit_total(u, STAT_LIFE, 0).wrapping_add(x);
        let max = self.econ.stats.max_life(u);
        if life > max {
            x = x.wrapping_sub(life.wrapping_sub(max));
            life = max;
        }
        let s = &mut *self.econ.stats;
        s.unit_set(&mut *self.econ.hooks, u, STAT_LIFE, life, 0);
        x
    }
    fn fill_life(&mut self, u: UnitId) {
        let max = self.econ.stats.max_life(u);
        let s = &mut *self.econ.stats;
        s.unit_set(&mut *self.econ.hooks, u, STAT_LIFE, max, 0);
    }
}

/// The monstats row of the Blood Golem (`bloodgolem`, class 290).
pub const BLOOD_GOLEM: u16 = 290;
/// The pet type of a golem (`pettype.txt` row 3).
pub const PET_GOLEM: i32 = 3;

/// What the Blood Golem share reads and writes.
pub trait GolemWorld {
    type Unit: Copy;
    /// The player's first pet of type `t` (`(game, P, t, 0)`,
    /// `player/pets.rs` `first_pet`).
    fn first_pet(&mut self, player: Self::Unit, t: i32) -> Option<Self::Unit>;
    /// The unit is a monster (type 1).
    fn is_monster(&self, u: Self::Unit) -> bool;
    /// The unit's class (monstats row).
    fn class(&self, u: Self::Unit) -> u16;
    /// `Param6` of the skill in `Skill1`
    /// of monstats row 290; none without the row or with
    /// `Skill1` < 0.
    fn golem_param6(&self) -> Option<i32>;
    /// `Heal(G, x)`: life += x up
    /// to the max, the amount applied (x ≤ 0 → 0).
    fn heal(&mut self, u: Self::Unit, x: i32) -> i32;
    /// Life (stat 6) := the max.
    fn fill_life(&mut self, u: Self::Unit);
}

/// The Blood Golem share `(game, U, v)`: G := the player's
/// first type-3 pet; none, not a monster or not class 290 → `v`. v = 0 →
/// G's life := its max, 0. Else p := `Param6` of row 290's `Skill1` (none
/// or < 0 → `v`); the golem heals by (p · v) / 100 (toward zero) and the
/// player keeps `v` − what the heal applied.
pub fn golem_share<W: GolemWorld>(w: &mut W, player: W::Unit, v: i32) -> i32 {
    let Some(g) = w.first_pet(player, PET_GOLEM) else {
        return v;
    };
    if !w.is_monster(g) || w.class(g) != BLOOD_GOLEM {
        return v;
    }
    if v == 0 {
        w.fill_life(g);
        return v;
    }
    let Some(p) = w.golem_param6() else {
        return v;
    };
    let x = p.wrapping_mul(v) / 100;
    v.wrapping_sub(w.heal(g, x))
}

#[cfg(test)]
mod golem_tests {
    use super::*;

    struct G {
        pet: Option<usize>,
        monster: bool,
        class: u16,
        skill1: Option<i16>,
        param6: i32,
        life: i32,
        max: i32,
    }
    impl GolemWorld for G {
        type Unit = usize;
        fn first_pet(&mut self, _: usize, t: i32) -> Option<usize> {
            assert_eq!(t, PET_GOLEM);
            self.pet
        }
        fn is_monster(&self, _: usize) -> bool {
            self.monster
        }
        fn class(&self, _: usize) -> u16 {
            self.class
        }
        fn golem_param6(&self) -> Option<i32> {
            self.skill1.filter(|&s| s >= 0).map(|_| self.param6)
        }
        fn heal(&mut self, _: usize, x: i32) -> i32 {
            if x <= 0 {
                return 0;
            }
            let applied = x.min(self.max - self.life);
            self.life += applied;
            applied
        }
        fn fill_life(&mut self, _: usize) {
            self.life = self.max;
        }
    }
    fn golem() -> G {
        G {
            pet: Some(7),
            monster: true,
            class: BLOOD_GOLEM,
            skill1: Some(75),
            param6: 25,
            life: 100 << 8,
            max: 200 << 8,
        }
    }

    #[test]
    fn the_blood_golem_takes_param6_percent_up_to_its_missing_life() {
        let mut w = golem();
        // 25 % of 400 life (8.8): 100 to the golem, 300 to the player.
        assert_eq!(golem_share(&mut w, 0, 400 << 8), 300 << 8);
        assert_eq!(w.life, 200 << 8);
        // Full golem: nothing applied, the player keeps all.
        assert_eq!(golem_share(&mut w, 0, 400 << 8), 400 << 8);
        // Partly hurt: only what fits.
        w.life = (200 << 8) - 10;
        assert_eq!(golem_share(&mut w, 0, 400 << 8), (400 << 8) - 10);
        // Toward zero: 25 · 3 / 100 = 0.
        w.life = 0;
        assert_eq!(golem_share(&mut w, 0, 3), 3);
    }

    #[test]
    fn no_blood_golem_leaves_the_amount() {
        let mut w = golem();
        w.pet = None;
        assert_eq!(golem_share(&mut w, 0, 1000), 1000);
        let mut w = golem();
        w.class = 289;
        assert_eq!(golem_share(&mut w, 0, 1000), 1000);
        let mut w = golem();
        w.monster = false;
        assert_eq!(golem_share(&mut w, 0, 1000), 1000);
        let mut w = golem();
        w.skill1 = Some(-1);
        assert_eq!(golem_share(&mut w, 0, 1000), 1000);
        assert_eq!(w.life, 100 << 8);
        // v = 0: the golem's life is filled, 0 stays.
        let mut w = golem();
        assert_eq!(golem_share(&mut w, 0, 0), 0);
        assert_eq!(w.life, w.max);
    }
}
