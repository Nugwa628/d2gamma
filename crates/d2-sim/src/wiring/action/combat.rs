//! Combat ↔ stats and unit fields: [`CombatView`] implements
//! [`CombatWorld`] and [`SkillUnits`] on the unit records
//! ([`crate::units::record`]), the stat lists ([`crate::stats`]), the
//! unit lists and timers ([`Game`]) and the DRLG town test. Unit handles
//! are [`UnitId`]s; items are unit ids too (no item provider yet: every
//! item query goes to [`Pending`]).

use crate::combat::{CombatEntry, CombatWorld, DamageRecord, RoomKind};
use crate::game::Game;
use crate::missiles::damage::SetupWorld;
use crate::rng::Seed;
use crate::skills::{SkillEntry, SkillUnits};
use crate::stats::key_layer;
use crate::units::hooks::Sim;
use crate::units::{UnitId, UnitType};

use super::monsters::umod_mode;
use super::{Pending, View};

/// Hireling monster classes.
pub const HIRELING_CLASSES: [u32; 5] = [271, 338, 359, 560, 561];

/// The unit event iteration (`event`, `unit`, `other`, `record`) installed in
/// [`super::ActionHooks::unit_events`]: the last matching function's
/// result, 0 when none matched.
pub type UnitEventFn<X> = fn(
    &mut CombatView<'_, X>,
    u8,
    Option<UnitId>,
    Option<UnitId>,
    Option<&mut DamageRecord>,
) -> i32;

/// The curse helper (`apply_state`) installed in [`super::ActionHooks::apply_state`]: (target,
/// owner, state, stat, value, frames, skill, level).
pub type ApplyStateFn<X> = fn(&mut CombatView<'_, X>, UnitId, UnitId, u16, u16, i32, i32, i32, i32);

/// Combat's view of a game: the game (frame, lists, timers) and a
/// [`View`] of the unit side.
pub struct CombatView<'a, X> {
    /// The game.
    pub game: &'a mut Game,
    /// The view of the unit side.
    pub v: View<'a, X>,
}

impl<X: Pending> CombatView<'_, X> {
    fn ty(&self, u: UnitId) -> UnitType {
        self.game
            .lists
            .unit(u)
            .map(|e| e.ty)
            .or_else(|| self.v.units.get(u).map(|r| r.ty))
            .unwrap_or(UnitType::Tile)
    }

    /// The weapon picked by the used skill's `weapsel`: `Some(None)` when the skill
    /// takes none (a dual-capable class's weapsel 4, the kicks); `None`
    /// when the host does not answer.
    fn skill_weapon(&self, u: UnitId) -> Option<Option<UnitId>> {
        self.v.h.skill_weapon_of(u)
    }

    fn primary_and_secondary_weapon(&self, u: UnitId) -> (Option<UnitId>, Option<UnitId>) {
        let primary = self.v.h.x.weapon_in_use(u).or_else(|| self.v.h.x.weapon(u));
        let secondary = primary.and_then(|p| {
            [4u8, 5]
                .into_iter()
                .filter_map(|loc| self.v.h.x.item_at(u, loc))
                .find(|&i| i != p && self.v.h.x.item_is(i, 45))
        });
        (primary, secondary)
    }

    fn set_weapon_stat_active(&mut self, u: UnitId, item: UnitId, active: bool) {
        if let Some(l) = self.v.stats.unit_list(item) {
            if self.v.stats.attached_unit(l) == Some(u) {
                self.v
                    .stats
                    .equip(&mut *self.v.h, u, Some(l), false, active);
            }
        }
    }

    fn is_dual_capable(&self, u: UnitId) -> bool {
        self.v.units.get(u).is_some_and(|r| match r.ty {
            UnitType::Player => matches!(r.class, 4 | 6),
            UnitType::Monster => matches!(r.class, 417 | 418),
            _ => false,
        })
    }

    fn apply_dual_wield_active(&mut self, u: UnitId) {
        if !self.is_dual_capable(u) {
            return;
        }
        let (primary, secondary) = self.primary_and_secondary_weapon(u);
        let chosen = self.v.h.attack_weapon_of(u);
        match (chosen, primary) {
            (None, Some(p)) => self.set_weapon_stat_active(u, p, true),
            (Some(c), Some(p)) if c == p => {
                self.set_weapon_stat_active(u, p, true);
                if let Some(s) = secondary {
                    self.set_weapon_stat_active(u, s, false);
                }
            }
            (Some(c), p) => {
                self.set_weapon_stat_active(u, c, true);
                if let Some(p) = p {
                    self.set_weapon_stat_active(u, p, false);
                }
            }
            (None, None) => {}
        }
    }
}

impl<X: Pending> CombatView<'_, X> {
    /// Fires a unit event: the registry
    /// ([`super::ActionHooks::unit_events`]) when installed, else
    /// [`Pending::unit_event`].
    pub fn fire_unit_event(
        &mut self,
        event: u8,
        unit: Option<UnitId>,
        other: Option<UnitId>,
        record: Option<&mut DamageRecord>,
    ) {
        match self.v.h.unit_events {
            Some(run) => {
                run(self, event, unit, other, record);
            }
            None => self.v.h.x.unit_event(event, unit, other, record),
        }
    }
}

impl<X: Pending> SkillUnits for CombatView<'_, X> {
    type Unit = UnitId;
    type Item = UnitId;

    fn rules(&self) -> &crate::rules::Ruleset {
        &self.v.h.rules
    }

    fn unit_type(&self, u: UnitId) -> UnitType {
        self.ty(u)
    }
    fn class_id(&self, u: UnitId) -> i32 {
        self.v.units.get(u).map_or(0, |r| r.class as i32)
    }
    fn stat(&self, u: UnitId, stat: u16, layer: u16) -> i32 {
        self.v.stats.unit_total(u, stat, layer)
    }
    /// The total of the unit's stat list.
    fn item_stat(&self, u: UnitId, stat: u16, layer: u16) -> i32 {
        self.v.stats.unit_total(u, stat, layer)
    }
    fn base_stat(&self, u: UnitId, stat: u16, layer: u16) -> i32 {
        self.v.stats.unit_base(u, stat, layer)
    }
    fn formula_stat(&self, u: UnitId, stat: u16, mode: i32) -> i32 {
        // TODO: the getters of modes 2 (`mod`) and 0 (`accr`) are not
        // modelled; mode 1 reads the base, every other mode the total.
        if mode == 1 {
            self.v.stats.unit_base(u, stat, 0)
        } else {
            self.v.stats.unit_total(u, stat, 0)
        }
    }
    fn stat_entries(&self, u: UnitId, stat: u16, max: usize) -> Vec<(u16, i32)> {
        // The unit list's full entries of `stat`, in key (list) order.
        let Some(l) = self.v.stats.unit_list(u) else {
            return Vec::new();
        };
        self.v
            .stats
            .full_entries(l)
            .into_iter()
            .filter(|&(k, _)| crate::stats::key_stat(k) == stat)
            .map(|(k, v)| (key_layer(k), v))
            .take(max)
            .collect()
    }
    fn has_state(&self, u: UnitId, state: u16) -> bool {
        self.v.stats.has_state(u, u32::from(state))
    }
    fn state_stat(&self, u: UnitId, state: u16, stat: u16) -> Option<i32> {
        self.v.state_stat(u, state, stat)
    }
    fn seed(&mut self, u: UnitId) -> &mut Seed {
        self.v.seed(u)
    }
    fn skill_list(&self, u: UnitId) -> Vec<SkillEntry> {
        self.v.h.skill_list_of(u)
    }
    fn used_skill(&self, u: UnitId) -> Option<SkillEntry> {
        self.v.h.used_skill_of(u)
    }
    /// The damage weapon by the used skill's `weapsel`, so a kick (weapsel
    /// 4) has none; else the host's weapon.
    fn current_weapon(&self, u: UnitId) -> Option<UnitId> {
        if let Some(w) = self.skill_weapon(u) {
            return w;
        }
        self.v.h.x.current_weapon(u)
    }
    fn weapon(&self, u: UnitId) -> Option<UnitId> {
        self.v.h.x.weapon(u)
    }
    fn item_at(&self, u: UnitId, loc: u8) -> Option<UnitId> {
        self.v.h.x.item_at(u, loc)
    }
    fn item_is(&self, item: UnitId, itype: i32) -> bool {
        self.v.h.x.item_is(item, itype)
    }
    fn itype_is(&self, itype: i32, parent: i32) -> bool {
        self.v.h.x.itype_is(itype, parent)
    }
    fn wield_type(&self, item: UnitId) -> i32 {
        self.v.h.x.wield_type(item)
    }
    fn item_damage(&self, item: UnitId, max: bool) -> i32 {
        self.v.h.x.item_damage(item, max)
    }
    fn str_dex_bonus(&self, item: UnitId) -> (i32, i32) {
        self.v.h.x.str_dex_bonus(item)
    }
    fn item_one_or_two(&self, item: UnitId) -> bool {
        self.v.h.x.item_one_or_two(item)
    }
    fn item_unit_stat(&self, item: UnitId, stat: u16, layer: u16) -> i32 {
        self.v.stats.unit_total(item, stat, layer)
    }
    /// The monsters in the unit's pet lists whose class is `class`.
    fn pets_of_class(&self, u: UnitId, class: i32) -> i32 {
        let Some(lists) = self.v.h.pet_lists.get(&u) else {
            return 0;
        };
        let pets = lists.entries.iter().flat_map(|e| &e.nodes);
        pets.filter_map(|n| {
            let guid = u32::try_from(n.guid).ok()?;
            self.game.lists.find_unit(UnitType::Monster, guid)
        })
        .filter(|&m| self.class_id(m) == class)
        .count() as i32
    }
    fn unit_level_id(&self, u: UnitId) -> i32 {
        self.game
            .lists
            .unit(u)
            .and_then(|e| e.room())
            .and_then(|r| self.v.h.drlg.level_id(self.game, r))
            .map_or(0, |l| l as i32)
    }
    fn current_mode(&self, u: UnitId) -> i32 {
        self.v.units.get(u).map_or(0, |r| r.mode as i32)
    }
    fn item_flag_throw(&self, item: UnitId) -> bool {
        self.v.h.x.item_flag_throw(item)
    }
    fn missile_level(&self, u: UnitId) -> i32 {
        // The missile data's level field (u16).
        self.v
            .h
            .missiles
            .as_ref()
            .and_then(|s| s.get(u))
            .map_or(0, |d| i32::from(d.level as u16))
    }
}

impl<X: Pending> CombatWorld for CombatView<'_, X> {
    fn frame(&self) -> i32 {
        self.game.frame
    }
    fn tick_rate(&self) -> crate::tick::TickRate {
        self.game.tick_rate
    }
    fn expansion(&self) -> bool {
        self.v.data.expansion
    }
    fn difficulty(&self) -> usize {
        usize::from(self.v.data.difficulty)
    }
    fn hit_class_counter(&mut self) -> &mut u8 {
        &mut self.v.h.hit_class
    }
    fn ident(&self, u: UnitId) -> (UnitType, u32) {
        self.game
            .lists
            .unit(u)
            .map_or((UnitType::Tile, u32::MAX), |e| (e.ty, e.guid))
    }
    fn mode(&self, u: UnitId) -> i32 {
        self.v.units.get(u).map_or(0, |r| r.mode as i32)
    }
    /// Whether the unit is moving: a player in mode 2, 3 or 6 (walk, run,
    /// town walk), a monster in mode 2 or 15, or one in mode 8 / 9 whose
    /// `BaseId` is 110 (vulture). A unit with a shapeshift record is not
    /// modelled: its mode is used. Another unit type: the host's.
    fn moving_mode(&self, u: UnitId) -> bool {
        let Some(r) = self.v.units.get(u) else {
            return self.v.h.x.moving_mode(u);
        };
        match r.ty {
            UnitType::Player => matches!(r.mode, 2 | 3 | 6),
            UnitType::Monster => match r.mode {
                2 | 15 => true,
                8 | 9 => usize::try_from(r.class)
                    .ok()
                    .and_then(|c| self.v.h.tables.combat.monstats.get(c))
                    .is_some_and(|m| m.baseid == 110),
                _ => false,
            },
            _ => false,
        }
    }
    /// The lent monster world's type flags
    /// ([`super::ActionHooks::monster_flag`]).
    fn monster_flag(&self, u: UnitId, mask: u32) -> bool {
        self.v.h.monster_flag(u, mask)
    }
    fn is_boss(&self, u: UnitId) -> bool {
        self.v.h.is_boss(u)
    }
    fn is_hireling(&self, u: UnitId) -> bool {
        self.v.is_hireling(self.game, u)
    }
    fn is_demon(&self, u: UnitId) -> bool {
        self.v.h.is_demon(u)
    }
    fn is_undead(&self, u: UnitId) -> bool {
        self.v.h.is_undead(u)
    }
    fn is_prime_evil(&self, u: UnitId) -> bool {
        self.v.h.is_prime_evil(u)
    }
    /// Unit flag bit 31 (set by the summon finish).
    fn is_revived(&self, u: UnitId) -> bool {
        self.v
            .units
            .get(u)
            .is_some_and(|r| r.flags & 0x8000_0000 != 0)
    }
    fn alignment(&self, u: UnitId) -> i32 {
        i32::from(self.v.h.x.alignment(u))
    }
    /// Hostility of attacker `a` toward defender `d`. A missile attacker
    /// (the Grim Ward's ward casting Curse) stands for its source-unit link
    /// when it has one; else it stays itself: the defender climbs its
    /// minion owners, the same unit is not hostile, and the missile's
    /// alignment is good (2: any type but player and monster), so it is
    /// hostile to all but good units. Other attackers: read live
    /// (`View::hostile_live`: owners and current alignments).
    fn hostile(&self, a: UnitId, d: UnitId) -> bool {
        if self.ty(a) != UnitType::Missile {
            return self.v.hostile_live(self.game, None, a, d);
        }
        let linked = self.v.h.unit_source.get(&a).copied();
        if let Some(src) = linked.filter(|&s| self.v.units.get(s).is_some()) {
            return src != d && self.v.h.x.may_attack(src, d);
        }
        let mut d = d;
        // A minion's owner is a player or an unowned monster: the bound
        // only guards a loop.
        for _ in 0..8 {
            let owner = self
                .v
                .h
                .ai
                .as_ref()
                .and_then(|s| s.control(d))
                .and_then(|c| c.minion_owner)
                .and_then(|r| self.game.lists.find_unit(r.ty, r.guid));
            match owner {
                Some(o) if o != d && self.ty(d) == UnitType::Monster => d = o,
                _ => break,
            }
        }
        a != d && self.alignment(d) != 2
    }
    fn melee_range(&self, u: UnitId) -> i32 {
        self.v.h.x.melee_range(u)
    }
    /// A monster attacker with the path provider takes the exact test
    /// (reach `MeleeRng` + `range` + 1 against the unit distance, then the
    /// collision line, `View::monster_in_melee_range`); else the host's.
    fn in_melee_range(&self, a: UnitId, d: UnitId, range: i32) -> bool {
        self.v
            .monster_in_melee_range(self.game, a, d, range)
            .unwrap_or_else(|| self.v.h.x.in_melee_range(a, d, range))
    }
    fn has_shield(&self, u: UnitId) -> bool {
        self.v.h.x.has_shield(u)
    }
    fn composit_shield(&self, u: UnitId) -> bool {
        self.v.h.x.composit_shield(u)
    }
    fn weapon_class(&self, u: UnitId) -> i32 {
        self.v.h.x.weapon_class(u)
    }
    /// A monster's is its monstats2 `HitClass` (through monstats
    /// `MonStatsEx`; no row → 0); a player's (its weapon's item hit class, 1 without one)
    /// and other types: [`Pending::weapon_hit_class`].
    fn weapon_hit_class(&self, u: UnitId) -> u32 {
        if self.ty(u) == UnitType::Monster {
            let t = &self.v.h.tables.combat;
            return self
                .v
                .units
                .get(u)
                .and_then(|r| t.monstats.get(r.class as usize))
                .and_then(|m| t.monstats2.get(usize::from(m.monstatsex)))
                .map_or(0, |m2| u32::from(m2.hitclass));
        }
        // A kick (weapsel 4) has no weapon: 1 (ass-dragon-tail-fallen, the
        // 0x69 death e byte 0x21, not the katar's 3).
        if self.skill_weapon(u) == Some(None) {
            return 1;
        }
        self.v.h.x.weapon_hit_class(u)
    }
    fn montype_matches(&self, layer: u16, montype: i32) -> bool {
        self.v.h.x.montype_matches(layer, montype)
    }
    fn room(&self, u: UnitId) -> RoomKind {
        match self.game.lists.unit(u).and_then(|e| e.room()) {
            None => RoomKind::None,
            Some(r) if self.v.h.drlg.in_town(self.game, r) => RoomKind::Town,
            Some(_) => RoomKind::Field,
        }
    }
    fn is_dead(&self, u: UnitId) -> bool {
        self.v.units.is_dead(u)
    }
    fn monster_has_mode(&self, u: UnitId, mode: i32) -> bool {
        u8::try_from(mode).is_ok_and(|m| self.v.h.x.class_has_mode(self.class_id(u), m))
    }
    fn converted_type(&self, u: UnitId) -> i32 {
        self.v
            .h
            .x
            .converted_type(u)
            .unwrap_or(self.ty(u).index() as i32)
    }
    fn item_has_durability(&self, item: UnitId) -> bool {
        self.v.item_has_durability(item)
    }
    fn player_count_bonus(&self, players: i32) -> i32 {
        const TABLE: [i32; 9] = [0, 0, 50, 100, 150, 200, 250, 300, 350];
        if players < 0 {
            0
        } else if (players as usize) < TABLE.len() {
            TABLE[players as usize]
        } else {
            (players - 2).saturating_mul(50)
        }
    }

    fn set_stat(&mut self, u: UnitId, stat: u16, value: i32) {
        self.v.set_base(u, stat, value);
    }
    fn unit_event(&mut self, event: u8, unit: UnitId, other: UnitId, record: &mut DamageRecord) {
        self.fire_unit_event(event, Some(unit), Some(other), Some(record));
    }
    /// Toggles the state then queues the unit for update (as in `ai.rs`),
    /// so the state-change message
    /// ([`View::state_change_messages`]) goes out in the next client pass.
    fn set_state(&mut self, u: UnitId, state: u16, on: bool) {
        self.v.set_state(u, state, on);
        let _ = self.game.lists.queue_update(u);
    }
    fn curse(
        &mut self,
        target: UnitId,
        owner: UnitId,
        state: u16,
        stat: u16,
        value: i32,
        frames: i32,
        skill: i32,
        level: i32,
    ) {
        match self.v.h.apply_state {
            Some(run) => run(
                self, target, owner, state, stat, value, frames, skill, level,
            ),
            None => self
                .v
                .h
                .x
                .curse(target, owner, state, stat, value, frames, skill, level),
        }
    }
    fn state_list_expiry(&self, u: UnitId, state: u16) -> Option<i32> {
        let l = self.v.state_list(u, state)?;
        Some(self.v.stats.expire(l))
    }
    fn set_state_list_expiry(&mut self, u: UnitId, state: u16, expiry: i32) {
        if let Some(l) = self.v.state_list(u, state) {
            self.v.stats.set_expire(l, expiry);
        }
    }
    fn create_state_list(&mut self, u: UnitId, state: u16, owner: UnitId, expiry: i32) {
        let owner = self.game.lists.unit(owner).map(|e| (e.ty, e.guid));
        let l = self.v.create_state_list(u, state, owner, expiry);
        // The remove callback of the list: cold's own, freeze's own, and the
        // default (state off) for stun (21), poison (2) and burn (115).
        // Without it the state outlived its list.
        use crate::skills::use_::bodies::callback;
        let cb = match state {
            1 => Some(callback::FREEZE_END),
            11 => Some(callback::COLD),
            2 | 21 | 115 => Some(callback::DEFAULT),
            _ => None,
        };
        if let (Some(l), Some(cb)) = (l, cb) {
            self.v
                .stats
                .set_remove_callback(l, Some(crate::stats::lists::RemoveCallback(cb)));
        }
    }
    fn set_state_list_stat(&mut self, u: UnitId, state: u16, stat: u16, value: i32) {
        if let Some(l) = self.v.state_list(u, state) {
            self.v.set_list_stat(l, stat, value);
        }
    }
    fn schedule_timer(&mut self, u: UnitId, ty: u8, frame: i32) {
        // No callback, args 0.
        if let Err(e) = self
            .game
            .schedule_event(u, u32::from(ty), frame, None, 0, 0)
        {
            self.v.unit_error(e.into());
        }
    }
    fn cancel_timers(&mut self, u: UnitId, ty: u8) {
        self.game.timers.cancel_unit_events(u, ty, None);
    }
    /// Sets an overlay on the unit:
    /// 0 ≤ id < the overlay count; the unit's overlay list (flag 0x80) is
    /// created and attached when missing (owner = the unit); flag 0x100 on
    /// the unit's list; stat 178 := id in the overlay list; the unit is
    /// queued for update.
    fn overlay(&mut self, u: UnitId, id: i32) {
        use crate::stats::lists::flag;
        if id < 0 || id >= self.v.h.tables.overlay_count {
            return;
        }
        let Some((ty, guid)) = self.v.units.get(u).map(|r| (r.ty, r.guid)) else {
            return;
        };
        let Some(r) = self.v.stats.unit_list(u) else {
            return;
        };
        let existing = self.v.stats.list_by_flags(r, flag::OVERLAY);
        let o = match existing {
            Some(o) => o,
            None => {
                let o = self
                    .v
                    .stats
                    .alloc(flag::OVERLAY, 0, ty.index() as u32, guid);
                self.v.stats.attach(&mut *self.v.h, u, o, true);
                o
            }
        };
        self.v.stats.set_flags(r, flag::REMOVE_OVERLAY, true);
        self.v.stats.set(&mut *self.v.h, o, 178, id, 0, None);
        let _ = self.game.lists.queue_update(u);
        self.v.h.x.overlay(u, id);
    }
    /// The speed of the unit's current mode recomputed
    /// (`ActionHooks::rate_refresh`: a shape state changes the draw
    /// identity, a stat fill the rate stats), then the host's hook.
    fn refresh_anim_rate(&mut self, u: UnitId) {
        let mut sim = Sim {
            game: &mut *self.game,
            units: &mut *self.v.units,
            stats: &mut *self.v.stats,
            data: self.v.data,
        };
        let speed = self.v.h.rate_refresh(&mut sim, u);
        if let (Some(s), Some(r)) = (speed, sim.units.get_mut(u)) {
            r.anim.speed = s;
        }
        // The velocity half of the same refresh.
        self.v.h.monster_mode_velocity(&mut sim, u);
        self.v.h.x.refresh_anim_rate(u);
    }
    fn set_last_attacker(&mut self, d: UnitId, a: UnitId) {
        let link = self.v.units.get(a).map(|r| (r.ty.index() as u32, r.guid));
        if let Some(r) = self.v.units.get_mut(d) {
            match link {
                Some(l) => {
                    r.last_attacker = l;
                    r.flags2 |= crate::units::record::flags2::STORE_LAST_ATTACKER;
                }
                None => {
                    r.last_attacker = (0, 0);
                    r.flags2 &= !crate::units::record::flags2::STORE_LAST_ATTACKER;
                }
            }
        }
    }
    /// The umod dispatcher in mode 3 on the lent monster world;
    /// without one, [`Pending::monster_hit_hook`].
    fn monster_hit_hook(&mut self, a: UnitId) {
        let mut sim = Sim {
            game: &mut *self.game,
            units: &mut *self.v.units,
            stats: &mut *self.v.stats,
            data: self.v.data,
        };
        if !self.v.h.run_umods(&mut sim, a, None, umod_mode::HIT) && !self.v.h.defer_umod_hit(a) {
            self.v.h.x.monster_hit_hook(a);
        }
    }
    fn monster_damaged_hook(&mut self, d: UnitId) {
        const REMHIT_GROUP: usize = 6;
        if !self.v.stats.has_group(d, REMHIT_GROUP) {
            return;
        }
        let count = self.v.stats.data().states.count() as u32;
        let to_clear: Vec<u32> = (0..count)
            .filter(|&s| {
                self.v.stats.data().states.has_flag(s, REMHIT_GROUP) && self.v.stats.has_state(d, s)
            })
            .collect();
        for s in to_clear {
            self.v.stats.free_state_list(&mut *self.v.h, d, s);
            if let Ok(s16) = u16::try_from(s) {
                self.v.set_state(d, s16, false);
            }
        }
        let _ = self.game.lists.queue_update(d);
    }
    fn dual_wield_switch(&mut self, a: UnitId, offhand: bool, on: bool) {
        if on {
            if offhand {
                let (primary, secondary) = self.primary_and_secondary_weapon(a);
                if let Some(p) = primary {
                    self.set_weapon_stat_active(a, p, false);
                }
                if let Some(s) = secondary {
                    self.set_weapon_stat_active(a, s, false);
                }
            }
            self.apply_dual_wield_active(a);
        } else if offhand {
            let (primary, secondary) = self.primary_and_secondary_weapon(a);
            if let Some(p) = primary {
                self.set_weapon_stat_active(a, p, true);
            }
            if let Some(s) = secondary {
                self.set_weapon_stat_active(a, s, false);
            }
        }
    }
    fn combat_list(&mut self, u: UnitId) -> &mut Vec<CombatEntry> {
        self.v.h.combat_lists.entry(u).or_default()
    }
    /// Durability loss after the draw: durability (stat 72) − 1. At 1 or more: capped at the
    /// maximum (stat 73), the replenish timer, the base value set and S→C 0x3E to the owner's
    /// client. A broken result (0 or less) is the host's.
    fn durability_loss(&mut self, owner: UnitId, item: UnitId) {
        const DURABILITY: u16 = 72;
        const MAX_DURABILITY: u16 = 73;
        const REPLENISH_DURABILITY: u16 = 252;
        const EVENT_REPLENISH: u32 = 3;
        let new = self.v.stats.unit_total(item, DURABILITY, 0).wrapping_sub(1);
        if new < 1 {
            // A result below 1, not a stack: stat 72 := 0 and its S->C 0x3E;
            // an armor piece is broken first (the host's inventory pass), a
            // weapon breaks later in the attack-mode cleanup.
            self.v
                .stats
                .unit_set(&mut *self.v.h, item, DURABILITY, 0, 0);
            let guid = self.v.units.get(item).map_or(0, |r| r.guid);
            let msg = crate::units::messages::update_item_stat(guid, DURABILITY, 0, 0);
            self.v.h.x.send(owner, &msg);
            if self.v.h.x.item_is(item, 50) {
                let mut mark = [super::ITEM_BREAK_MARK; 5];
                mark[1..].copy_from_slice(&guid.to_le_bytes());
                self.v.h.x.send(owner, &mark);
            }
            self.v.h.x.durability_loss(owner, item);
            return;
        }
        let new = new.min(self.v.stats.unit_total(item, MAX_DURABILITY, 0));
        let scheduled = self.game.timers.unit_timers(item).into_iter().any(|id| {
            self.game
                .timers
                .event(id)
                .is_some_and(|(e, _, _)| u32::from(e) == EVENT_REPLENISH)
        });
        let rate = self.v.stats.unit_total(item, REPLENISH_DURABILITY, 0);
        if !scheduled && rate != 0 {
            let at = (self.game.frame as u32).wrapping_add(self.game.ticks(2500 / rate + 1) as u32);
            if let Err(e) = self
                .game
                .schedule_event(item, EVENT_REPLENISH, at as i32, None, 0, 0)
            {
                self.v.unit_error(e.into());
            }
        }
        self.v
            .stats
            .unit_set(&mut *self.v.h, item, DURABILITY, new, 0);
        let guid = self.v.units.get(item).map_or(0, |r| r.guid);
        let msg = crate::units::messages::update_item_stat(guid, DURABILITY, new, 0);
        self.v.h.x.send(owner, &msg);
    }
    fn thorns(&mut self, a: UnitId, d: UnitId, record: &mut DamageRecord) {
        const THORNS_PERCENT: u16 = 131;
        let mut pct = self.v.stats.unit_total(d, THORNS_PERCENT, 0);
        if pct <= 0 {
            return;
        }
        if self.ty(a) == UnitType::Player || self.is_hireling(a) {
            pct = pct.wrapping_add(4) / 8;
        }
        if pct <= 0 {
            return;
        }
        let mut refl = DamageRecord {
            physical: crate::combat::pct(record.physical, pct, 100),
            hit_class: 0x8D,
            result: 0x4021,
            ..DamageRecord::default()
        };
        let ct = self.v.h.tables.combat.clone();
        crate::combat::damage::apply(self, &ct, d, a, true, &mut refl);
        CombatWorld::reaction(self, d, a, &mut refl);
    }
    /// The hit reaction ([`super::reaction::reaction`]).
    fn reaction(&mut self, a: UnitId, d: UnitId, record: &mut DamageRecord) {
        super::reaction::reaction(self, a, d, record);
    }
}

/// The missile damage setup on the unit records; the item queries go to
/// [`Pending`].
impl<X: Pending> SetupWorld for CombatView<'_, X> {
    /// A player's attack weapon, or a monster-with-inventory's (both
    /// [`Pending::attack_weapon`]).
    fn setup_weapon(&self, owner: UnitId) -> Option<UnitId> {
        match self.ty(owner) {
            UnitType::Player => self.v.h.attack_weapon_of(owner),
            UnitType::Monster if self.v.h.x.has_inventory(owner) => {
                self.v.h.attack_weapon_of(owner)
            }
            _ => None,
        }
    }
    fn has_inventory(&self, u: UnitId) -> bool {
        self.v.h.x.has_inventory(u)
    }
    fn two_handed(&self, item: UnitId) -> bool {
        self.v.h.x.item_two_handed(item)
    }
    fn set_layer_stat(&mut self, u: UnitId, stat: u16, layer: u16, value: i32) {
        self.v.stats.unit_set(&mut *self.v.h, u, stat, value, layer);
    }
    fn dual_wield_toggle(&mut self, owner: UnitId) {
        self.apply_dual_wield_active(owner);
    }
}

#[cfg(test)]
mod dual_wield_tests {
    use super::*;
    use crate::combat::{damage, DamageRecord};
    use crate::skills::SkillEntry;
    use crate::units::lifecycle::AllocRequest;
    use crate::wiring::action::{ActionHooks, ActionSim};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    #[derive(Default)]
    struct DualPending {
        weapons: BTreeMap<UnitId, UnitId>,
        in_use: BTreeMap<UnitId, UnitId>,
        items_at: BTreeMap<(UnitId, u8), UnitId>,
        item_types: BTreeMap<UnitId, i32>,
        damage_weapons: BTreeMap<(UnitId, u8, bool), Option<UnitId>>,
        used: BTreeMap<UnitId, SkillEntry>,
    }

    impl Pending for DualPending {
        fn weapon(&self, u: UnitId) -> Option<UnitId> {
            self.weapons.get(&u).copied()
        }
        fn weapon_in_use(&self, u: UnitId) -> Option<UnitId> {
            self.in_use.get(&u).copied()
        }
        fn current_weapon(&self, u: UnitId) -> Option<UnitId> {
            self.weapons.get(&u).copied()
        }
        fn item_at(&self, u: UnitId, loc: u8) -> Option<UnitId> {
            self.items_at.get(&(u, loc)).copied()
        }
        fn item_is(&self, item: UnitId, itype: i32) -> bool {
            self.item_types.get(&item) == Some(&itype)
        }
        fn damage_weapon(&self, u: UnitId, weapsel: u8, flag: bool) -> Option<Option<UnitId>> {
            self.damage_weapons.get(&(u, weapsel, flag)).copied()
        }
        fn used_skill(&self, u: UnitId) -> Option<SkillEntry> {
            self.used.get(&u).copied()
        }
    }

    #[test]
    fn offhand_attack_rolls_damage_from_offhand_weapon_stats() {
        let fx = crate::wiring::action::tests::Fx::new();
        let mut tables = (*fx.sim.sys.hooks.tables).clone();
        tables.skills.skills[0].weapsel = 1;
        let hooks = ActionHooks::new(
            Arc::new(tables),
            fx.sim.sys.hooks.drlg,
            Seed::init_low(1234),
            DualPending::default(),
        );
        let mut sim = ActionSim::new(crate::stats::tests::data(), fx.sim.sys.data, hooks);
        let mut game = fx.game;
        let room = fx.a;
        let spawn =
            |game: &mut Game, sim: &mut ActionSim<DualPending>, ty: UnitType, class: u32| {
                let req = AllocRequest {
                    ty,
                    class,
                    room: Some(room),
                    add: true,
                    fixed_guid: None,
                    mode: 1,
                    allied: ty == UnitType::Player,
                };
                sim.with(game, |g, v| {
                    if ty != UnitType::Player {
                        return v.allocate(g, &req, 10, 10);
                    }
                    let u = v.allocate_unadded(g, &req)?;
                    v.units.get_mut(u).unwrap().mode = 1;
                    v.add_allocated(g, u, &req, 10, 10).then_some(u)
                })
                .expect("allocated")
            };
        let barb = spawn(&mut game, &mut sim, UnitType::Player, 4);
        let mon = spawn(&mut game, &mut sim, UnitType::Monster, 0);
        let main_w = spawn(&mut game, &mut sim, UnitType::Item, 0);
        let off_w = spawn(&mut game, &mut sim, UnitType::Item, 1);
        sim.sys.stats.unit_set(&mut sim.sys.hooks, main_w, 21, 2, 0);
        sim.sys.stats.unit_set(&mut sim.sys.hooks, main_w, 22, 2, 0);
        sim.sys
            .stats
            .unit_set(&mut sim.sys.hooks, off_w, 21, 100, 0);
        sim.sys
            .stats
            .unit_set(&mut sim.sys.hooks, off_w, 22, 100, 0);
        let ml = sim.sys.stats.unit_list(main_w);
        let ol = sim.sys.stats.unit_list(off_w);
        sim.sys
            .stats
            .equip(&mut sim.sys.hooks, barb, ml, false, true);
        sim.sys
            .stats
            .equip(&mut sim.sys.hooks, barb, ol, false, false);
        assert_eq!(sim.sys.stats.unit_total(barb, 21, 0), 2);
        sim.sys.hooks.x.weapons.insert(barb, main_w);
        sim.sys.hooks.x.in_use.insert(barb, main_w);
        sim.sys.hooks.x.items_at.insert((barb, 4), main_w);
        sim.sys.hooks.x.items_at.insert((barb, 5), off_w);
        sim.sys.hooks.x.item_types.insert(main_w, 45);
        sim.sys.hooks.x.item_types.insert(off_w, 45);
        sim.sys
            .hooks
            .x
            .damage_weapons
            .insert((barb, 1, false), Some(off_w));
        sim.sys.hooks.x.used.insert(
            barb,
            SkillEntry {
                skill: 0,
                base: 1,
                owner_guid: -1,
                ..SkillEntry::default()
            },
        );
        let mut rec = DamageRecord::default();
        let st = sim.sys.hooks.tables.skills.clone();
        let ct = sim.sys.hooks.tables.combat.clone();
        sim.combat(&mut game, |w, _| {
            damage::fill(w, &st, &ct, barb, mon, &mut rec, false, 128);
        });
        assert!(
            (100 << 8..=101 << 8).contains(&rec.physical),
            "expected off-hand physical damage 100..=101, got {}",
            rec.physical >> 8
        );
        // Switching back to main hand restores main-hand stats.
        sim.sys
            .hooks
            .x
            .damage_weapons
            .insert((barb, 1, false), Some(main_w));
        sim.combat(&mut game, |w, _| {
            SetupWorld::dual_wield_toggle(w, barb);
        });
        assert_eq!(sim.sys.stats.unit_total(barb, 21, 0), 2);
    }

    #[test]
    fn thorns_reflects_physical_damage_with_pvp_penalty() {
        let mut fx = crate::wiring::action::tests::Fx::new();
        let pal = fx.spawn(UnitType::Player, 3, fx.a, 10, 10);
        let mon = fx.spawn(UnitType::Monster, 0, fx.a, 11, 10);
        let p2 = fx.spawn(UnitType::Player, 4, fx.a, 11, 10);
        // Paladin has 200% thorns (stat 131); monster and player2 have 1000 life (256000).
        fx.stats(pal, &[(6, 256_000), (7, 256_000), (131, 200)]);
        fx.stats(mon, &[(6, 256_000), (7, 256_000)]);
        fx.stats(p2, &[(6, 256_000), (7, 256_000)]);
        let mut rec = DamageRecord {
            physical: 100 << 8,
            ..DamageRecord::default()
        };
        fx.sim.combat(&mut fx.game, |w, _| {
            CombatWorld::thorns(w, mon, pal, &mut rec);
        });
        // Monster takes 200% of 100 = 200 life lost (51200).
        assert_eq!(
            fx.stat(mon, 6),
            256_000 - (200 << 8),
            "monster attacker must take full thorns reflection"
        );
        // Player attacker takes (200 + 4) / 8 = 25% of 100 = 25, then 17% PvP scaling = 1088.
        fx.sim.combat(&mut fx.game, |w, _| {
            CombatWorld::thorns(w, p2, pal, &mut rec);
        });
        assert_eq!(
            fx.stat(p2, 6),
            256_000 - crate::combat::pct(25 << 8, 17, 100),
            "player attacker must take 1/8 thorns reflection with PvP scaling"
        );
    }

    #[test]
    fn player_count_bonus_scales_crushing_blow() {
        let mut fx = crate::wiring::action::tests::Fx::new();
        let got: Vec<i32> = fx.sim.combat(&mut fx.game, |w, _| {
            (1..=9)
                .map(|n| CombatWorld::player_count_bonus(w, n))
                .collect()
        });
        assert_eq!(got, vec![0, 50, 100, 150, 200, 250, 300, 350, 350]);
    }

    #[test]
    fn monster_damaged_hook_clears_remhit_charge_states() {
        use std::sync::Arc;

        use crate::stats::{StatLists, StateTable};

        let mut fx = crate::wiring::action::tests::Fx::new();
        let mut data = (*crate::stats::tests::data()).clone();
        data.states = StateTable::synthetic(185, &[(134, 6)]);
        fx.sim.sys.stats = StatLists::new(Arc::new(data));
        let m = fx.spawn(UnitType::Monster, 0, fx.a, 10, 10);
        let l = fx.sim.sys.stats.alloc(0, 0, 1, 0);
        fx.sim.sys.stats.set_state(l, 134);
        fx.sim
            .sys
            .stats
            .set(&mut fx.sim.sys.hooks, l, 31, 40, 0, None);
        fx.sim.sys.stats.attach(&mut fx.sim.sys.hooks, m, l, true);
        fx.sim.with(&mut fx.game, |_, v| {
            v.set_state(m, 134, true);
            v.set_state(m, 50, true);
        });
        assert!(fx.sim.sys.stats.has_state(m, 134));
        assert_eq!(fx.stat(m, 31), 40);

        fx.sim
            .combat(&mut fx.game, |w, _| CombatWorld::monster_damaged_hook(w, m));

        assert!(!fx.sim.sys.stats.has_state(m, 134), "remhit state cleared");
        assert_eq!(fx.stat(m, 31), 0, "remhit stat list detached");
        assert!(fx.sim.sys.stats.has_state(m, 50), "non-remhit state kept");
    }
}
