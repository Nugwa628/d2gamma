//! Monster AI on the action wiring: [`View`] implements
//! [`crate::monsters::ai::AiHost`]. It answers seeds, class, mode, states
//! (including clearing the uninterruptable state), the dead test, act,
//! the level of the unit's room, life and life writes, mode changes, the
//! attack flag, the town test and collision grids, door operation and
//! `MonsterOK` on the object state, and the game's rules (a mod game's
//! AI, `docs/plans/mods/seams.md` MS5). Path, targets, skills, sounds and
//! the monster data the lent monster world ([`super::monsters`]) doesn't
//! answer go to [`Pending`].

use crate::game::Game;
use crate::monsters::ai::{
    AiActs, AiModes, AiQuests, AiSummons, AiTargets, AiUnits, AiWorld, HireRow, ModeTarget,
    PortalNpc, QuestCall,
};
use crate::rng::Seed;
use crate::stats::stat;
use crate::units::hooks::Sim;
use crate::units::record::flags;
use crate::units::{RoomId, UnitId, UnitType};

use super::objects::{CainPortalAnswer, CainPortalCall, ObjectRoute};
use super::units::clear_uninterruptable;
use super::{Pending, View, WiringError};
use crate::world::objects::Dispatch;
use crate::world::quests::act2::q4::JerhynStep;

/// Monster mode 3, get-hit.
const MODE_GETHIT: u32 = 3;

/// The state of a monster that took another class.
const STATE_CHANGE_CLASS: u16 = 142;
/// The stat that holds that class.
const STAT_CHANGED_CLASS: u16 = 355;

impl<X: Pending> View<'_, X> {
    /// A dead (mode 12) prison
    /// door (class 434) among the units of the rooms adjacent to `u`'s
    /// room (the room itself included).
    fn dead_prison_door_near(&self, game: &Game, u: UnitId) -> bool {
        use crate::path::collision::CollisionRooms;
        let Some(room) = game.lists.unit(u).and_then(|e| e.room()) else {
            return false;
        };
        let d = &self.h.drlg;
        (0..d.adjacent_count(room))
            .filter_map(|i| d.adjacent(room, i))
            .flat_map(|r| game.lists.room_units(r))
            .any(|m| {
                self.units.get(m).is_some_and(|r| {
                    r.ty == crate::units::UnitType::Monster && r.class == 434 && r.mode == 12
                })
            })
    }
    /// A monster's class and its monstats `interact` flag; `None` for a non-monster.
    fn npc_interact(&self, unit: UnitId) -> Option<(u16, bool)> {
        let r = self
            .units
            .get(unit)
            .filter(|r| r.ty == crate::units::UnitType::Monster)?;
        let class = u16::try_from(r.class).ok()?;
        let interact = self
            .h
            .tables
            .combat
            .monstats
            .get(usize::from(class))
            .is_some_and(|m| m.interact);
        Some((class, interact))
    }
}

impl<X: Pending> View<'_, X> {
    /// [`super::MonsterWorld::spawn_point`] in `unit`'s room on the lent
    /// monster world: `None` when no world (or no room) can run it.
    fn spawn_point(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        class: i32,
    ) -> Option<Option<(i32, i32)>> {
        let room = game.lists.unit(unit).and_then(|e| e.room())?;
        let mut sim = Sim {
            game: &mut *game,
            units: &mut *self.units,
            stats: &mut *self.stats,
            data: self.data,
        };
        self.h
            .with_monster_world(|w, h| w.spawn_point(&mut sim, h, room, class))
            .flatten()
    }
}

impl<X: Pending> AiUnits for View<'_, X> {
    fn rules(&self) -> &crate::rules::Ruleset {
        &self.h.rules
    }
    fn seed(&mut self, unit: UnitId) -> &mut Seed {
        View::seed(self, unit)
    }
    fn class(&self, unit: UnitId) -> i32 {
        self.units.get(unit).map_or(-1, |r| r.class as i32)
    }
    fn anim_mode(&self, unit: UnitId) -> u8 {
        self.units.get(unit).map_or(0, |r| r.mode as u8)
    }
    fn has_state(&self, unit: UnitId, s: u16) -> bool {
        self.stats.has_state(unit, u32::from(s))
    }
    fn timed_state(&mut self, game: &mut Game, unit: UnitId, s: u16, ticks: i32) -> bool {
        crate::missiles::MissileBodies::apply_state(
            self,
            game,
            unit,
            unit,
            0,
            0,
            ticks,
            i32::from(s),
        )
    }
    fn state_stacks(&self, unit: UnitId, s: u16) -> u16 {
        match self.state_list(unit, s) {
            Some(l) => self.stats.stacks(l).max(1),
            None => 0,
        }
    }
    fn clear_uninterruptable(&mut self, game: &mut Game, unit: UnitId) {
        clear_uninterruptable(self, game, unit);
    }
    fn is_dead(&self, unit: UnitId) -> bool {
        self.units.is_dead(unit)
    }
    fn position(&self, unit: UnitId) -> (i32, i32) {
        self.h.path_position(unit)
    }
    fn size(&self, unit: UnitId) -> i32 {
        self.path_size(unit)
    }
    fn act(&self, unit: UnitId) -> u8 {
        self.units.get(unit).map_or(0, |r| r.act)
    }
    /// The level id of the unit's room (DRLG); 0 without a room.
    fn level_id(&self, game: &Game, unit: UnitId) -> i32 {
        game.lists
            .unit(unit)
            .and_then(|e| e.room())
            .and_then(|r| self.h.drlg.level_id(game, r))
            .map_or(0, |l| l as i32)
    }
    /// The monster level: stat 12 (`level`) of a
    /// monster with monster data in the lent monster world; else
    /// [`Pending::monster_level`].
    ///
    /// TODO: which getter the game uses for "level" is not known; the unit
    /// total (layer 0) is read.
    fn monster_level(&self, unit: UnitId) -> i32 {
        match self.h.monster_data(unit) {
            Some(_) => self.stats.unit_total(unit, stat::LEVEL, 0),
            None => self.h.x.monster_level(unit),
        }
    }
    fn life_percent(&self, unit: UnitId) -> i32 {
        let life = self.stats.unit_total(unit, stat::HITPOINTS, 0) >> 8;
        let max = self.stats.max_life(unit) >> 8;
        if max == 0 {
            0
        } else {
            (i64::from(life) * 100 / i64::from(max)) as i32
        }
    }
    /// Life += amount (8.8), capped at max life.
    fn add_life(&mut self, unit: UnitId, amount: i32) {
        let life = self
            .stats
            .unit_total(unit, stat::HITPOINTS, 0)
            .wrapping_add(amount)
            .min(self.stats.max_life(unit));
        self.set_base(unit, stat::HITPOINTS, life);
    }
    fn ai_state(&self, unit: UnitId) -> u32 {
        match self.h.monster_data(unit) {
            Some(m) => m.ai_state,
            None => self.h.x.ai_state(unit),
        }
    }
    fn source_unit(&self, unit: UnitId) -> Option<UnitId> {
        if self.units.get(unit)?.flags2 & 0x400 == 0 {
            return None;
        }
        self.h.unit_source.get(&unit).copied()
    }
    /// Alignment, read live: a confused monster's 1 sends it to scan 5.
    fn alignment(&self, unit: UnitId) -> u8 {
        self.alignment_stat(unit)
    }
    /// Type flag 8 ([`super::ActionHooks::monster_flag`]).
    fn is_unique(&self, unit: UnitId) -> bool {
        self.h.monster_flag(unit, 8)
    }
    /// Type flag 4.
    fn is_champion(&self, unit: UnitId) -> bool {
        self.h.monster_flag(unit, 4)
    }
    /// A monster whose monstats flags have the `boss` bit (0x40).
    fn is_boss(&self, unit: UnitId) -> bool {
        let Some(r) = self.units.get(unit) else {
            return false;
        };
        r.ty == UnitType::Monster
            && usize::try_from(r.class)
                .ok()
                .and_then(|c| self.h.tables.combat.monstats.get(c))
                .is_some_and(|m| m.boss)
    }
    /// The monster's vision record (a coordinate record) and its second
    /// word: a monster of the lent monster
    /// world reads [`super::ActionHooks::vision_seen`]; other units ask
    /// [`Pending`].
    fn vision_seen(&self, unit: UnitId) -> Option<u32> {
        match self.h.monster_data(unit) {
            Some(m) => m
                .vision
                .map(|r| self.h.vision_seen.get(&r).copied().unwrap_or(0)),
            None => self.h.x.vision_seen(unit),
        }
    }
    /// Marks the vision record seen: its second word := `value` (S == 0),
    /// written only when the record was loaded earlier in the search.
    fn mark_seen(&mut self, unit: UnitId, value: u32) {
        match self.h.monster_data(unit).map(|m| m.vision) {
            Some(Some(r)) => {
                self.h.vision_seen.insert(r, value);
            }
            Some(None) => {}
            None => self.h.x.mark_seen(unit, value),
        }
    }
    /// Clears the forced target on the wired monster data, then the host's part.
    fn ai_reset(&mut self, unit: UnitId) {
        self.clear_target_override(unit);
        self.h.x.ai_reset(unit);
    }
    /// Whether the NPC is interacting, from its interaction list, lent with the quest
    /// parts ([`super::ActionHooks::quest_host`]); else [`Pending`].
    fn interacting(&self, unit: UnitId) -> bool {
        self.h
            .quest_host
            .as_ref()
            .is_some_and(|h| h.npc_interacting(unit))
            || self.h.x.interacting(unit)
    }
    /// Whether the unit is busy: the interact info on the unit record
    /// (active), then [`Pending::busy`] (cursor).
    fn busy(&self, unit: UnitId) -> bool {
        self.units.get(unit).is_some_and(|r| r.interact.active) || self.h.x.busy(unit)
    }
    /// Every monster gets its interaction block at init, so any monster
    /// has one; other units ask [`Pending`].
    fn has_interaction_block(&self, unit: UnitId) -> bool {
        self.units
            .get(unit)
            .is_some_and(|r| r.ty == crate::units::UnitType::Monster)
            || self.h.x.has_interaction_block(unit)
    }
    /// Whether `player` is in the NPC's interaction list, as [`Self::interacting`].
    fn in_interaction_list(&self, npc: UnitId, player: UnitId) -> bool {
        self.h
            .quest_host
            .as_ref()
            .is_some_and(|h| h.npc_in_list(npc, player))
            || self.h.x.in_interaction_list(npc, player)
    }
    /// Life (stat 6) base := value.
    fn set_life(&mut self, unit: UnitId, value: i32) {
        self.set_base(unit, stat::HITPOINTS, value);
    }
    fn stat(&self, unit: UnitId, s: u16) -> i32 {
        View::stat(self, unit, s)
    }
    fn set_stat(&mut self, unit: UnitId, s: u16, value: i32) {
        self.set_base(unit, s, value);
    }
    /// Sets unit flags.
    fn set_unit_flag(&mut self, unit: UnitId, mask: u32) {
        if let Some(r) = self.units.get_mut(unit) {
            r.flags |= mask;
        }
    }
    /// Sets state `s` on or off: s outside 0 … states count − 1 → nothing;
    /// else the toggle, then the update-queue insert whether or not the bit
    /// changed.
    fn set_state(&mut self, game: &mut Game, unit: UnitId, s: u16, on: bool) {
        if usize::from(s) >= self.stats.data().states.count() {
            return;
        }
        View::set_state(self, unit, s, on);
        if let Err(e) = game.lists.queue_update(unit) {
            self.h
                .errors
                .push(WiringError::Unit(crate::units::modes::UnitError::Game(
                    e.into(),
                )));
        }
    }
    fn path_target(&self, unit: UnitId) -> Option<UnitId> {
        if self.h.paths.is_some() {
            return crate::wiring::path::monsters::path_target(self.h, unit);
        }
        self.h.x.path_target(unit)
    }
}

impl<X: Pending> AiModes for View<'_, X> {
    /// A monster mode change toward `target`. False when the mode set
    /// failed.
    ///
    /// TODO: the game falls into the neutral start itself when a start
    /// function fails and reports nothing; "failed" is read as the mode set
    /// returning an error (state 54, bad mode).
    fn change_mode(&mut self, game: &mut Game, unit: UnitId, mode: u8, target: ModeTarget) -> bool {
        self.h.x.set_mode_target(unit, target);
        crate::wiring::path::monsters::stage_request(self.h, unit, target, None);
        let r = self.monster_set_mode(game, unit, u32::from(mode));
        crate::wiring::path::monsters::drop_staged(self.h, unit);
        r
    }
    fn change_mode_path_byte(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        mode: u8,
        target: ModeTarget,
        path_byte: u8,
    ) -> bool {
        self.h.x.set_mode_target(unit, target);
        crate::wiring::path::monsters::stage_request(self.h, unit, target, Some(path_byte));
        let r = self.monster_set_mode(game, unit, u32::from(mode));
        crate::wiring::path::monsters::drop_staged(self.h, unit);
        r
    }
    /// The mode change with the velocity request: every mode but GH consumes it (staged for the
    /// movement set-up of [`crate::wiring::path::monsters`]; dropped without the provider,
    /// which has no path to give it to).
    fn change_mode_with(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        mode: u8,
        target: ModeTarget,
        path_byte: Option<u8>,
        velocity: &mut crate::monsters::ai::VelocityRequest,
    ) -> bool {
        if u32::from(mode) != MODE_GETHIT {
            let v = std::mem::take(velocity);
            crate::wiring::path::monsters::stage_velocity(self.h, unit, v);
        }
        match path_byte {
            Some(b) => self.change_mode_path_byte(game, unit, mode, target, b),
            None => self.change_mode(game, unit, mode, target),
        }
    }
    /// Sets the animation mode directly: no mode start.
    fn set_anim_mode(&mut self, game: &mut Game, unit: UnitId, mode: u8) {
        let r = {
            let mut sim = crate::units::hooks::Sim {
                game,
                units: self.units,
                stats: self.stats,
                data: self.data,
            };
            crate::units::modes::write_mode(&mut sim, &mut *self.h, unit, u32::from(mode))
        };
        if let Err(e) = r {
            self.unit_error(e);
        }
    }
    /// The path step count: the stop distance, with the path provider.
    fn set_path_steps(&mut self, unit: UnitId, steps: i32) {
        if crate::wiring::path::monsters::set_stop_distance(self.h, unit, steps).is_none() {
            self.h.x.set_path_steps(unit, steps);
        }
    }
    fn path_blocked(&self, unit: UnitId) -> bool {
        crate::wiring::path::monsters::path_blocked(self.h, unit)
            .unwrap_or_else(|| self.h.x.path_blocked(unit))
    }
    /// Stops the path, with the path provider.
    fn stop_path(&mut self, unit: UnitId) {
        if crate::wiring::path::monsters::stop_path(self.h, unit).is_none() {
            self.h.x.stop_path(unit);
        }
    }
    fn set_current_skill(&mut self, unit: UnitId, skill: i32) -> bool {
        self.h.x.set_current_skill(unit, skill)
    }
    fn clear_current_skill(&mut self, unit: UnitId) {
        self.h.clear_current_skill(unit);
    }
    /// Sets unit flag 0x40.
    fn set_skill_flag(&mut self, unit: UnitId) {
        if let Some(r) = self.units.get_mut(unit) {
            r.flags |= flags::ATTACK_PENDING;
        }
    }
    fn class_has_mode(&self, class: i32, mode: u8) -> bool {
        self.h.x.class_has_mode(class, mode)
    }
    /// Queues the sound ([`crate::units::sound::queue_sound`]: S→C 0x2C in
    /// the tick's client pass), then [`Pending::play_sound`]. Recorded:
    /// `a2-npc-warriv-talk` frame 41, Jerhyn's greeting
    /// `2c 01 01000000 1200`.
    fn play_sound(&mut self, game: &mut Game, unit: UnitId, sound: u32, to: Option<UnitId>) {
        if let Ok(event) = u16::try_from(sound) {
            if let Err(e) = crate::units::sound::queue_sound(game, unit, event, to) {
                self.unit_error(crate::game::GameError::from(e).into());
            }
        }
        self.h.x.play_sound(game, unit, sound, to);
    }
    /// The knockback get-hit branch: the unit's hit class := 0xA0, then the mode change to
    /// get-hit (3). The 0x69 code 6 it sends carries e = 0xA0, a class with no hit overlay, so
    /// the client keeps the knockback's hit overlay running (recorded probe `w5-a-probe-ovl`:
    /// hit class = 0xA0 at the client's code-6 mode set, f276; `draws-fx-bash-cast` t277
    /// `babash` frame 6).
    fn knockback_to_gethit(&mut self, game: &mut Game, unit: UnitId) {
        if let Some(r) = self.units.get_mut(unit) {
            r.hit_class = 0xA0;
        }
        self.monster_set_mode(game, unit, MODE_GETHIT);
    }
    /// Mode 2 (walk) to [`crate::monsters::ai::radius_point`] with path
    /// step count 1, as the walks to coordinates. A point on the unit's own
    /// cell (k = 0 or t on the unit) is still requested: no path, neutral, and the think
    /// at f + `aidel`.
    fn walk_in_radius(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        target: UnitId,
        a: i32,
        b: i32,
        velocity: &mut crate::monsters::ai::VelocityRequest,
    ) -> bool {
        let at = self.h.path_position(unit);
        let to = self.h.path_position(target);
        let size = self.path_size(unit);
        let (x, y) = crate::monsters::ai::radius_point(at, size, to, a, b);
        AiModes::set_path_steps(self, unit, 1);
        self.change_mode_with(game, unit, 2, ModeTarget::Point(x, y), None, velocity)
    }
    /// The operate entry with the monster as operator on the object state ([`super::objects`]);
    /// a quest, waypoint or `todo` route goes to [`Pending::object_route`]. A game without an
    /// object state: [`Pending::operate_door`].
    fn operate_door(&mut self, game: &mut Game, unit: UnitId, door: UnitId) {
        if self.h.objects.is_none() {
            self.h.x.operate_door(game, unit, door);
            return;
        }
        let Some(guid) = game.lists.unit(door).map(|e| e.guid) else {
            return;
        };
        if let Some((_, Some(d))) = self.operate_object(game, Some(unit), guid) {
            if !matches!(d, Dispatch::Done(_)) {
                let room = game.lists.unit(door).and_then(|e| e.room());
                let at = self.h.path_position(door);
                self.object_route(game, ObjectRoute::Operate(d), room, at);
            }
        }
    }
    fn start_overlay(&mut self, game: &mut Game, unit: UnitId, overlay: i32) {
        crate::combat::CombatWorld::overlay(&mut self.combat(game), unit, overlay);
    }
    fn set_facing(&mut self, unit: UnitId, dir: i32) {
        let ty = self.units.get(unit).map_or(UnitType::Monster, |r| r.ty);
        if let Some(p) = self.h.paths.as_mut() {
            let tables = p.tables.clone();
            if let Some(d) = p.dynamic_mut(unit) {
                crate::path::walk::geom::set_facing(&tables, d, ty, dir);
            }
        }
    }
}

/// The AI's line-of-sight mask.
const LINE_MASK_AI: u16 = 4;

impl<X: Pending> AiWorld for View<'_, X> {
    fn in_town(&self, game: &Game, room: RoomId) -> bool {
        self.h.drlg.in_town(game, room)
    }
    fn los_draw(&self, game: &Game, room: RoomId) -> bool {
        if self.h.paths.is_none() {
            return self.h.x.los_draw(game, room);
        }
        self.h.drlg.los_draw(game, room)
    }
    /// Whether the grid at the unit's position has a `mask` bit (with the
    /// path provider: the pattern test with the path's pattern and room).
    fn collides(&self, game: &Game, unit: UnitId, mask: u16) -> bool {
        if let Some(d) = self.h.paths.as_ref().and_then(|p| p.dynamic(unit)) {
            return crate::path::collision::pattern_collides(
                &self.h.drlg,
                d.room,
                d.x(),
                d.y(),
                d.pattern,
                mask,
            );
        }
        let (x, y) = self.h.path_position(unit);
        game.lists
            .unit(unit)
            .and_then(|e| e.room())
            .and_then(|r| self.h.drlg.collision(game, r, x, y))
            .is_some_and(|m| m & mask != 0)
    }
    /// The line-of-sight test (mask 4) with the path provider ([`View::units_line_blocked`]);
    /// else [`Pending`].
    fn line_blocked(&self, game: &Game, a: UnitId, b: UnitId) -> bool {
        self.units_line_blocked(game, a, b, LINE_MASK_AI)
            .unwrap_or_else(|| self.h.x.line_blocked(game, a, b))
    }
    fn in_melee_range(&self, game: &Game, a: UnitId, b: UnitId) -> bool {
        match self.monster_in_melee_range(game, a, b, 0) {
            Some(r) => r,
            None => self.h.x.in_melee_range(a, b, 0),
        }
    }
    /// Whether `unit` can reach `target` directly, with the path provider
    /// ([`crate::path::line::can_reach_directly`] on the path positions,
    /// `unit`'s size and room); else [`Pending`].
    fn can_reach_directly(&self, game: &Game, unit: UnitId, target: UnitId) -> bool {
        if self.h.paths.is_none() {
            return self.h.x.can_reach_directly(game, unit, target);
        }
        let (ax, ay) = self.h.path_position(unit);
        let size = self.path_size(unit);
        let b = self.h.path_position(target);
        let d = crate::monsters::ai::distance_full_size((ax, ay), size, b);
        let a = crate::path::line::LineUnit {
            room: game.lists.unit(unit).and_then(|e| e.room()),
            x: ax,
            y: ay,
            size,
        };
        crate::path::line::can_reach_directly(&self.h.drlg, &a, b, d)
    }
    /// The teleport precheck's spot: a spawn point of the unit's own room for its class, and
    /// that room; without a lent monster world, [`Pending::find_spot`].
    fn find_spot(&mut self, game: &mut Game, unit: UnitId) -> Option<(i32, i32, RoomId)> {
        let room = game.lists.unit(unit).and_then(|e| e.room());
        let class = self.units.get(unit).map(|r| r.class as i32);
        if let (Some(room), Some(class)) = (room, class) {
            if let Some(p) = self.spawn_point(game, unit, class) {
                return p.map(|(x, y)| (x, y, room));
            }
        }
        self.h.x.find_spot(game, unit)
    }
    /// The room's ring of the last dead monsters ([`super::monster_death`]):
    /// each slot's GUID as a monster.
    fn last_dead(&self, game: &Game, room: RoomId) -> [Option<UnitId>; 4] {
        game.lists.room(room).map_or([None; 4], |r| {
            r.dead_guids
                .map(|g| game.lists.find_unit(crate::units::UnitType::Monster, g))
        })
    }
    /// The footprint check for a birth at (x, y): by the class's `BaseId`
    /// the point tested and its mask; the room holding it (found from the
    /// unit's room) must exist and have no collision with a size-2 box.
    /// Other classes pass.
    /// Without the path provider the host's answer.
    fn footprint_ok(&self, game: &Game, class: i32, room: Option<RoomId>, x: i32, y: i32) -> bool {
        if self.h.paths.is_none() {
            return self.h.x.footprint_ok(game, class, room, x, y);
        }
        let base = usize::try_from(class)
            .ok()
            .and_then(|c| self.h.tables.combat.monstats.get(c))
            .map(|m| i32::from(m.baseid as i16));
        let (px, py, mask) = match base {
            Some(206) => (x, y + 3, 0x3C01),
            Some(228) => (x, y + 2, 0x3C01),
            Some(298) => (x, y, 0x3C01),
            Some(334) => (x - 2, y - 2, 0x1C0),
            Some(528) => (x + 2, y + 4, 0x3C01),
            _ => return true,
        };
        let Some(r) = room.and_then(|r| self.h.drlg.find_room(game, r, px, py)) else {
            return false;
        };
        crate::path::collision::size_value(&self.h.drlg, Some(r), px, py, 2, mask) == 0
    }
}

impl<X: Pending> AiTargets for View<'_, X> {
    /// The host's player heads, each at the head of the list its node
    /// index names (a head without a player list keeps the place the host
    /// gave it), followed by the nodes units joined to the lists
    /// ([`Game::target_nodes`]).
    fn target_nodes(&self, game: &Game) -> crate::game::TargetLists {
        use crate::game::node;
        let mut nodes = self.h.x.target_nodes(game);
        let host = std::mem::take(&mut nodes.players);
        for (k, list) in host.into_iter().enumerate() {
            let Some(&head) = list.first() else {
                continue;
            };
            let code = self.units.get(head).map_or(node::NONE, |r| r.node_index);
            let code = if node::player_list(code).is_some() {
                code
            } else {
                node::player(k as u32)
            };
            if let Some(dst) = nodes.list_mut(code) {
                if dst.is_empty() {
                    *dst = list;
                }
            }
        }
        let inserted = game.target_nodes.lists();
        for (i, list) in inserted.players.iter().enumerate() {
            if let Some(dst) = nodes.list_mut(crate::game::node::player(i as u32)) {
                dst.extend(list.iter().copied());
            }
        }
        nodes.good.extend(inserted.good.iter().copied());
        nodes.walls.extend(inserted.walls.iter().copied());
        nodes
    }
    /// The forced target on the wired units ([`super::ai_forced`]).
    fn forced_target(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        a: bool,
        s: bool,
        ai: &crate::monsters::ai::AiStore,
    ) -> Option<(UnitId, i32)> {
        self.forced(game, unit, a, s, Some(ai))
    }
    /// The not-evil main search on the wired units ([`super::ai_scan`]):
    /// room scan 5 and the alternative choice.
    fn good_target_search(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        los: bool,
        ai: &crate::monsters::ai::AiStore,
    ) -> Option<(UnitId, i32)> {
        self.good_search(game, unit, los, Some(ai))
    }
    /// The alternative choice on the wired units ([`super::ai_scan`]).
    fn choose_alternative(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        main: Option<(UnitId, i32)>,
        alt: (UnitId, i32),
        ai: &crate::monsters::ai::AiStore,
    ) -> Option<(UnitId, i32)> {
        let s = super::ai_scan::Scan6 {
            main,
            alt: Some(alt),
        };
        self.alternative_choice(game, unit, s, Some(ai))
    }
    /// The secondary search on the wired units ([`super::ai_scan`]).
    fn secondary_target(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        ai: &crate::monsters::ai::AiStore,
    ) -> (Option<UnitId>, i32, bool) {
        self.secondary_search(game, unit, Some(ai))
    }
    /// The nearest player: scan 2 (mode 1: the client players of the
    /// unit's room's near-room list, own room included, in list order)
    /// with d := the full-size distance (the NPC's size subtracted per
    /// axis, clamped at 0); d > 15 → skip. An NPC without the monstats
    /// `interact` flag takes the first such player; with it, the quest
    /// active test ([`AiSummons::npc_wants_interact`], which
    /// sends 0x8A on true) runs for each such player in scan order and
    /// the first true is taken. Taking stops the scan. "Close" when d < 4;
    /// the unit itself when none.
    fn nearest_player(&mut self, game: &mut Game, unit: UnitId) -> (UnitId, bool) {
        use crate::monsters::ai::AiSummons as _;
        use crate::path::collision::CollisionRooms;
        let Some(room) = game.lists.unit(unit).and_then(|e| e.room()) else {
            return (unit, false);
        };
        let d = &self.h.drlg;
        let mut rooms: Vec<RoomId> = (0..d.adjacent_count(room))
            .filter_map(|i| d.adjacent(room, i))
            .collect();
        if !rooms.contains(&room) {
            rooms.insert(0, room);
        }
        let players = super::dying::client_players(game);
        let at = self.h.path_position(unit);
        let size = self.path_size(unit);
        let interact = self.npc_interact(unit).is_some_and(|(_, i)| i);
        let mut scan = Vec::new();
        for r in rooms {
            scan.extend(
                game.lists
                    .room_units(r)
                    .into_iter()
                    .filter(|p| players.contains(p)),
            );
        }
        for p in scan {
            let dist = crate::monsters::ai::distance_full_size(at, size, self.h.path_position(p));
            if dist > 15 {
                continue;
            }
            if !interact || self.npc_wants_interact(game, p, unit) {
                return (p, dist < 4);
            }
        }
        (unit, false)
    }
    fn find_door(&mut self, game: &mut Game, unit: UnitId) -> Option<UnitId> {
        let (ux, uy) = self.h.path_position(unit);
        let mut best: Option<UnitId> = None;
        let mut best_d = 9;
        for c in self.near_room_units(game, unit) {
            let Some(r) = self.units.get(c) else {
                continue;
            };
            if r.ty != UnitType::Object || r.mode != 0 {
                continue;
            }
            let is_door = self.h.objects.as_ref().is_some_and(|st| {
                u16::try_from(r.class)
                    .ok()
                    .and_then(|id| st.tables.object(id).ok())
                    .is_some_and(|o| o.isdoor != 0)
            });
            if !is_door {
                continue;
            }
            let (cx, cy) = self.h.path_position(c);
            let dx = cx.wrapping_sub(ux);
            let dy = cy.wrapping_sub(uy);
            let d = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
            if d < best_d {
                best = Some(c);
                best_d = d;
            }
        }
        best
    }
    /// objects.txt `MonsterOK` from the object state; without one (or
    /// without object data for `door`) [`Pending::door_monster_ok`].
    fn door_monster_ok(&self, door: UnitId) -> bool {
        self.object_monster_ok(door)
            .unwrap_or_else(|| self.h.x.door_monster_ok(door))
    }
    fn special_walk_target(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        exclude: UnitId,
        ai: &crate::monsters::ai::AiStore,
    ) -> Option<(UnitId, i32)> {
        self.scan11(game, unit, exclude, Some(ai))
    }
    fn nearest_evil_monster(&mut self, game: &mut Game, unit: UnitId) -> Option<UnitId> {
        let (ux, uy) = self.h.path_position(unit);
        let mut best: Option<UnitId> = None;
        let mut best_dist = i32::MAX;
        for c in self.near_room_units(game, unit) {
            if c == unit {
                continue;
            }
            if !self.units.get(c).is_some_and(|r| r.ty == UnitType::Monster) {
                continue;
            }
            if self.alignment_stat(c) != 0 || self.units.is_dead(c) {
                continue;
            }
            let (cx, cy) = self.h.path_position(c);
            let dx = ux.wrapping_sub(cx);
            let dy = uy.wrapping_sub(cy);
            let d = dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy));
            if d < best_dist {
                best = Some(c);
                best_dist = d;
            }
        }
        best
    }
}

impl<X: Pending> AiQuests for View<'_, X> {
    fn portal_setup(&mut self, game: &mut Game, unit: UnitId, npc: PortalNpc) -> bool {
        match self.cain_portal(game, unit, npc, CainPortalCall::Setup) {
            Some(CainPortalAnswer::Ok(b)) => b,
            _ => true,
        }
    }
    fn spawn_town_portal(&mut self, game: &mut Game, unit: UnitId, npc: PortalNpc) {
        let _ = self.cain_portal(game, unit, npc, CainPortalCall::SpawnTown);
    }
    fn spawn_outside_portal(&mut self, game: &mut Game, unit: UnitId, npc: PortalNpc) -> bool {
        match self.cain_portal(game, unit, npc, CainPortalCall::SpawnOutside) {
            Some(CainPortalAnswer::Ok(b)) => b,
            _ => false,
        }
    }
    fn portal_coords(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        npc: PortalNpc,
    ) -> Option<(i32, i32)> {
        match self.cain_portal(game, unit, npc, CainPortalCall::Coords) {
            Some(CainPortalAnswer::Coords(c)) => c,
            _ => None,
        }
    }
    fn drehya_update(&mut self, game: &mut Game) {
        if let Some(mut host) = self.h.quest_host.take() {
            host.drehya_update(game, self);
            self.h.quest_host = Some(host);
        }
    }
    fn drehya_wait(&mut self, _game: &mut Game) -> bool {
        self.h.quest_host.as_ref().is_some_and(|q| q.drehya_wait())
    }
    /// The lent quest control's A2Q4 hooks; without one (a host without quests) [`Pending`]'s.
    fn jerhyn_palace_active(&mut self, game: &mut Game) -> bool {
        match self.h.quest_host.as_mut() {
            Some(q) => q.jerhyn_palace_active(),
            None => self.h.x.jerhyn_palace_active(game),
        }
    }
    fn jerhyn_npc_state(&mut self, game: &mut Game, unit: UnitId) -> JerhynStep {
        let Some(mut host) = self.h.quest_host.take() else {
            let (a, b) = self.h.x.jerhyn_npc_state(game, unit);
            return JerhynStep::Out(a, b);
        };
        let at = self.h.path_position(unit);
        let r = host.jerhyn_npc_state(game, self, at);
        self.h.quest_host = Some(host);
        r
    }
    fn jerhyn_placed(&mut self, _game: &mut Game) {
        if let Some(q) = self.h.quest_host.as_mut() {
            q.jerhyn_placed();
        }
    }
    fn guard_moving(&mut self, game: &mut Game, unit: UnitId) -> bool {
        match self.h.quest_host.as_mut() {
            Some(q) => q.guard_moving(),
            None => self.h.x.guard_moving(game, unit),
        }
    }
    fn alkor_bird(&mut self, game: &mut Game) -> bool {
        self.h.x.alkor_bird(game)
    }
    fn alkor_reset(&mut self, game: &mut Game) {
        self.h.x.alkor_reset(game);
    }
    fn ormus_altar(&mut self, game: &mut Game) -> Option<(i32, i32)> {
        self.h.x.ormus_altar(game)
    }
    fn ormus_set_altar_mode(&mut self, game: &mut Game) {
        self.h.x.ormus_set_altar_mode(game);
    }
    fn cain_town_coords(&mut self, game: &mut Game, unit: UnitId) -> Option<(i32, i32)> {
        self.h.x.cain_town_coords(game, unit)
    }
    fn cain_in_town_activated(&mut self, game: &mut Game, unit: UnitId) {
        self.h.x.cain_in_town_activated(game, unit);
    }
    /// On the lent quest control inside the think
    /// (`QuestObjectHost::anya_open_portal`), else the Pending.
    fn anya_open_portal(&mut self, game: &mut Game, unit: UnitId) {
        if let Some(mut host) = self.h.quest_host.take() {
            let done = host.anya_open_portal(game, self, unit);
            self.h.quest_host = Some(host);
            if done {
                return;
            }
        }
        self.h.x.anya_open_portal(game, unit);
    }
}

impl<X: Pending> View<'_, X> {
    /// `cain1`'s A1Q4 portal calls on the lent quest control (drehyaiced's
    /// Act V calls are not wired: `None`, the caller takes [`Pending`]'s).
    fn cain_portal(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        npc: PortalNpc,
        call: CainPortalCall,
    ) -> Option<CainPortalAnswer> {
        let mut host = self.h.quest_host.take()?;
        let r = match npc {
            PortalNpc::Cain => host.cain_portal(game, self, unit, call),
            PortalNpc::Drehya => host.drehya_portal(game, self, unit, call),
        };
        self.h.quest_host = Some(host);
        r
    }
}

/// The Act II–V seams: unit flags, max life, state groups and the states
/// count are real; the
/// move mask and the path stop go to the path seams of [`Pending`];
/// everything else to the `ai_*` calls of [`Pending`].
impl<X: Pending> AiActs for View<'_, X> {
    fn unit_flags(&self, unit: UnitId) -> u32 {
        self.units.get(unit).map_or(0, |r| r.flags)
    }
    fn clear_unit_flag(&mut self, unit: UnitId, mask: u32) {
        if let Some(r) = self.units.get_mut(unit) {
            r.flags &= !mask;
        }
    }
    fn max_life(&self, unit: UnitId) -> i32 {
        self.stats.max_life(unit)
    }
    fn max_mana(&self, unit: UnitId) -> i32 {
        self.stats.max_mana(unit)
    }
    fn has_state_group(&self, unit: UnitId, g: u8) -> bool {
        self.stats.has_group(unit, usize::from(g))
    }
    fn states_count(&self) -> i32 {
        self.stats.data().states.count() as i32
    }
    fn has_list_flag(&self, unit: UnitId, flags: u32) -> bool {
        // The unit's list must be extended; then the first list of the
        // active (or parked) chain sharing a flag.
        self.stats
            .unit_list(unit)
            .filter(|&r| self.stats.is_extended(r))
            .is_some_and(|r| self.stats.list_by_flags(r, flags).is_some())
    }
    fn hostile(&self, game: &Game, a: UnitId, b: UnitId) -> bool {
        self.h.x.ai_hostile(game, a, b)
    }
    /// The source-unit link (second flag word bit 0x400: the unit of the
    /// stored type and GUID), else the host's.
    fn owner(&self, game: &Game, unit: UnitId) -> Option<UnitId> {
        if let Some((ty, guid)) = self
            .units
            .get(unit)
            .filter(|r| r.flags2 & 0x400 != 0)
            .map(|r| r.source)
        {
            let ty = *crate::units::UnitType::ALL.get(ty as usize)?;
            return game.lists.find_unit(ty, guid);
        }
        self.h.x.ai_owner(game, unit)
    }
    fn owner_record(&self, unit: UnitId) -> Option<(i32, u32)> {
        let o = self.h.ai.as_ref()?.control(unit)?.minion_owner?;
        Some((o.ty.index() as i32, o.guid))
    }
    fn quest_flag(&mut self, player: UnitId, difficulty: u8, quest: i32, flag: i32) -> bool {
        let (Ok(q), Ok(f)) = (u8::try_from(quest), u8::try_from(flag)) else {
            return false;
        };
        self.h
            .quest_host
            .as_mut()
            .is_some_and(|h| h.player_quest_flag(player, difficulty, q, f))
    }
    fn portal_guid(&self, player: UnitId) -> Option<u32> {
        self.h.portals.player_portal(player)
    }
    /// Monster data `nComponent[i]` from the lent monster world;
    /// [`Pending::ai_component`] without one.
    fn component(&self, unit: UnitId, i: usize) -> u8 {
        match self.h.monster_data(unit) {
            Some(d) => d.components.get(i).copied().unwrap_or(0),
            None => self.h.x.ai_component(unit, i),
        }
    }
    fn target_unit(&self, game: &Game, unit: UnitId) -> Option<UnitId> {
        let r = self.units.get(unit)?;
        if r.flags2 & crate::units::record::flags2::STORE_LAST_ATTACKER == 0 {
            return None;
        }
        let ty = *UnitType::ALL.get(r.last_attacker.0 as usize)?;
        game.lists.find_unit(ty, r.last_attacker.1)
    }
    /// Sets the forced target on the wired monster data ([`super::ai_forced`]).
    fn set_target_override(&mut self, unit: UnitId, kind: i32, guid: u32) {
        View::set_target_override(self, unit, kind as u32, guid);
    }
    fn chain_index(&self, class: i32) -> i32 {
        self.h.monster_chain_position(class)
    }
    fn class_for_level(&self, game: &Game, room: Option<RoomId>, class: i32) -> i32 {
        self.h.x.ai_class_for_level(game, room, class)
    }
    /// A summoned monster's entry (`ActionHooks::monster_skills`): its
    /// base level (no bonus source on a monster entry); else the seam.
    fn skill_level(&self, unit: UnitId, skill: i32, highest: bool) -> Option<i32> {
        match self.h.monster_skills.get(&unit) {
            Some(m) => m.get(&skill).copied(),
            None => match self.h.natural_skills.get(&unit) {
                Some(m) => m.get(&skill).copied(),
                None => match self.h.skill_lists.get(&unit) {
                    // A player's list (`skill_lists`): the entry's base
                    // level plus bonus; the highest of the unit's entries
                    // of the skill when `highest`, else the native one
                    // (owner −1).
                    Some(l) => l
                        .view()
                        .iter()
                        .filter(|e| e.skill == skill && (highest || e.owner_guid == -1))
                        .map(|e| e.base + e.level_bonus)
                        .max(),
                    None => self.h.x.ai_skill_level(unit, skill, highest),
                },
            },
        }
    }
    /// A summoned monster's entry: the id and its mode, fixed when the
    /// entry is created (a monster's `monanim`).
    fn skill_entry(&self, unit: UnitId, skill: i32) -> Option<(i32, u8)> {
        match self.h.monster_skills.get(&unit) {
            Some(m) => {
                m.get(&skill)?;
                let mode = self.h.tables.skills.skill(skill)?.monanim;
                Some((skill, mode))
            }
            // The monster's init entries (the `Skill1..8` of monstats) are
            // found as well (recorded gen-su-60 draws of Nihlathak's steps
            // 6 and 7).
            None => match self.h.natural_skills.get(&unit) {
                Some(m) if m.contains_key(&skill) => {
                    let mode = self.h.tables.skills.skill(skill)?.monanim;
                    Some((skill, mode))
                }
                _ => self.h.x.ai_skill_entry(unit, skill),
            },
        }
    }
    /// A monster with a skill list (an assigned aura,
    /// [`Pending::monster_right_aura`]): its hand's entry, id and base
    /// level; else the seam.
    fn hand_skill(&self, unit: UnitId, right: bool) -> Option<(i32, i32)> {
        match self.h.skill_lists.get(&unit) {
            Some(l) => {
                let i = if right { l.right } else { l.left };
                i.and_then(|i| l.view().get(i).map(|e| (e.skill, e.base)))
            }
            None => self.h.x.ai_hand_skill(unit, right),
        }
    }
    /// Adds a right-hand skill: an aura goes to
    /// [`Pending::monster_right_aura`] (Duriel), any other skill to the
    /// seam.
    fn add_right_skill(&mut self, game: &mut Game, unit: UnitId, skill: i32, level: i32) {
        if self.h.tables.skills.skill(skill).is_some_and(|r| r.aura) {
            let mut sim = Sim {
                game,
                units: &mut *self.units,
                stats: &mut *self.stats,
                data: self.data,
            };
            X::monster_right_aura(&mut *self.h, &mut sim, unit, skill, level);
        } else {
            self.h.x.ai_add_right_skill(game, unit, skill, level);
        }
    }
    /// Assigns a skill: a monster's entry
    /// (`ActionHooks::assign_monster_skill`); else the seam.
    fn assign_skill(&mut self, game: &mut Game, unit: UnitId, skill: i32, level: i32) {
        if self
            .units
            .get(unit)
            .is_some_and(|r| r.ty == UnitType::Monster)
        {
            let mut sim = Sim {
                game,
                units: &mut *self.units,
                stats: &mut *self.stats,
                data: self.data,
            };
            self.h.assign_monster_skill(&mut sim, unit, skill, level);
            return;
        }
        self.h.x.ai_assign_skill(game, unit, skill, level);
    }
    fn set_skill_param(&mut self, unit: UnitId, skill: i32, value: i32) -> bool {
        self.h
            .monster_skills
            .get_mut(&unit)
            .is_some_and(|l| l.set_param(skill, value))
    }
    fn skill_check(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        skill: i32,
        target: Option<UnitId>,
        x: i32,
        y: i32,
    ) -> bool {
        if self.h.paths.is_none() {
            return self.h.x.ai_skill_check(game, unit, skill, target, x, y);
        }
        let world = SkillRooms { v: self, game };
        crate::monsters::ai::skill_check::skill_check(
            &world,
            &self.h.tables.skills.skills,
            unit,
            skill,
            target,
            x,
            y,
        )
    }
    /// The corpse search for unit U around S with `skill` at `level`: no S
    /// or level ≤ 0 → none. The unit find from S's room around S's
    /// position, radius 10, flags 0x1002 (monsters, dead only), with the
    /// corpse test as callback (a monster in mode 12, no `udead` state,
    /// monstats2 `corpseSel`), then the usual filter. The first unit
    /// found. No room for S: the host's answer.
    fn corpse_search(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        target: Option<UnitId>,
        skill: i32,
        level: i32,
    ) -> Option<UnitId> {
        use crate::monsters::init::find::{self, find_flag, FindQuery};
        let s = target?;
        if level <= 0 {
            return None;
        }
        let Some(room) = game.lists.unit(s).and_then(|e| e.room()) else {
            return self.h.x.ai_corpse_search(game, unit, target, skill, level);
        };
        let (x, y) = self.h.path_position(s);
        let q = FindQuery {
            flags: find_flag::MONSTERS | find_flag::DEAD_ONLY,
            x,
            y,
            r: 10,
            ..FindQuery::default()
        };
        let found = find::find_units(&mut AiFinder { v: self, game }, Some(room), &q);
        found.into_iter().find(|&k| self.corpse_any(k))
    }
    fn path_pattern(&self, unit: UnitId) -> i32 {
        self.h
            .paths
            .as_ref()
            .and_then(|p| p.dynamic(unit))
            .map_or(0, |d| d.pattern as i32)
    }
    fn set_path_pattern(&mut self, unit: UnitId, pattern: i32) {
        if let Some(d) = self.h.paths.as_mut().and_then(|p| p.dynamic_mut(unit)) {
            crate::path::footprint::set_pattern(d, pattern as u32);
        }
    }
    fn set_move_mask(&mut self, unit: UnitId, mask: u16) {
        self.h.path_set_move_mask(unit, mask);
    }
    fn place_unit(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        room: Option<RoomId>,
        x: i32,
        y: i32,
    ) -> bool {
        if self.h.paths.is_none() {
            return false;
        }
        crate::wiring::path::place::place_unit(
            crate::wiring::path::PathCtx::of(self, game),
            unit,
            room,
            x,
            y,
            false,
            false,
        )
    }
    fn stamp_pattern(
        &mut self,
        _game: &mut Game,
        room: Option<RoomId>,
        x: i32,
        y: i32,
        pattern: i32,
        mask: u16,
    ) {
        crate::path::footprint::stamp_pattern(&mut self.h.drlg, room, x, y, pattern as u32, mask);
    }
    fn clear_cell(&mut self, _game: &mut Game, room: Option<RoomId>, x: i32, y: i32, bits: u16) {
        use crate::path::collision::{find_room, CollisionRooms};
        let Some(r) = find_room(&self.h.drlg, room, x, y) else {
            return;
        };
        if let Some(m) = self.h.drlg.grid_mut(r).and_then(|g| g.get_mut(x, y)) {
            *m &= !bits;
        }
    }
    fn point_collides(
        &self,
        _game: &Game,
        room: Option<RoomId>,
        x: i32,
        y: i32,
        mask: u16,
    ) -> bool {
        crate::path::collision::point_value(&self.h.drlg, room, x, y, mask) != 0
    }
    fn pattern_collides(&self, game: &Game, unit: UnitId, pattern: i32, mask: u16) -> bool {
        let room = game.lists.unit(unit).and_then(|e| e.room());
        let (x, y) = self.h.path_position(unit);
        crate::path::collision::pattern_collides(&self.h.drlg, room, x, y, pattern as u32, mask)
    }
    fn free_point(
        &mut self,
        _game: &mut Game,
        room: Option<RoomId>,
        x: i32,
        y: i32,
        size: i32,
    ) -> Option<(i32, i32)> {
        let mut pt = crate::path::Point::new(x, y);
        crate::path::search::free_point(
            &crate::wiring::path::place::Rooms(&self.h.drlg),
            room,
            &mut pt,
            size,
            0xFFFF,
            true,
        )
        .ok()
        .flatten()
        .map(|_| (pt.x, pt.y))
    }
    /// A free spot for `class` in the unit's room: x, y are outputs, a
    /// probe-placed point of the room's box on the room seed (the start
    /// point is not read; Baal's teleport, k = 14). Without a
    /// lent monster world, [`Pending::ai_free_spot_for`].
    fn free_spot_for(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        class: i32,
        x: i32,
        y: i32,
    ) -> Option<(i32, i32)> {
        match self.spawn_point(game, unit, class) {
            Some(p) => p,
            None => self.h.x.ai_free_spot_for(game, unit, class, x, y),
        }
    }
    /// The room holding (x, y), searched from the unit's own room.
    fn room_at(&self, game: &Game, unit: UnitId, x: i32, y: i32) -> Option<RoomId> {
        let from = game.lists.unit(unit).and_then(|e| e.room())?;
        self.h
            .drlg
            .find_room(game, from, x, y)
            .or_else(|| self.h.x.ai_room_at(game, unit, x, y))
    }
    fn move_in_radius(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        target: UnitId,
        mode: u8,
        a: i32,
        b: i32,
    ) -> bool {
        let at = self.h.path_position(unit);
        let to = self.h.path_position(target);
        let size = self.path_size(unit);
        let (x, y) = crate::monsters::ai::radius_point(at, size, to, a, b);
        AiModes::set_path_steps(self, unit, 1);
        self.change_mode(game, unit, mode, ModeTarget::Point(x, y))
    }
    fn set_path_target(&mut self, unit: UnitId, target: UnitId) {
        self.path_set_target_unit(unit, target);
    }
    fn path_has_points(&mut self, game: &mut Game, unit: UnitId, target: UnitId) -> bool {
        use crate::path::record::TargetUnit;
        let Some(tu) = self.units.get(target).map(|r| TargetUnit {
            unit: target,
            ty: r.ty,
            guid: r.guid,
        }) else {
            return false;
        };
        let Some(p) = self.h.paths.as_mut() else {
            return false;
        };
        let tables = p.tables.clone();
        let Some(d) = p.dynamic_mut(unit) else {
            return false;
        };
        d.target_unit = Some(tu);
        if let Err(e) = d.set_path_type(&tables, false, crate::path::record::path_types::TOWARD) {
            self.h.errors.push(WiringError::Path(e));
        }
        crate::wiring::path::walk::build_path(self, game, unit);
        self.h
            .paths
            .as_ref()
            .and_then(|p| p.dynamic(unit))
            .is_some_and(|d| d.point_count != 0)
    }
    /// The 64-direction from the unit toward `target` through the path
    /// provider (`View::path_dir64`); else the host's.
    fn direction64(&self, unit: UnitId, target: UnitId) -> i32 {
        let at = self.h.path_position(target);
        self.path_dir64(unit, at)
            .unwrap_or_else(|| self.h.x.ai_direction64(unit, target))
    }
    fn stop_unit_path(&mut self, unit: UnitId) {
        AiModes::stop_path(self, unit);
    }
    fn spawn_monster(
        &mut self,
        game: &mut Game,
        room: RoomId,
        x: i32,
        y: i32,
        class: i32,
        mode: u8,
        spread: i32,
        flags: u32,
    ) -> Option<UnitId> {
        // Through the lent monster world (`MonsterWorld::spawn_at`): the
        // placement and the creation draw on the game seed as the game's
        // do. Without a lent world, the host's answer.
        let mut sim = Sim {
            game,
            units: self.units,
            stats: self.stats,
            data: self.data,
        };
        let placed = self.h.with_monster_world(|w, h| {
            w.spawn_at(&mut sim, h, room, x, y, class, mode, spread, flags as u16)
        });
        match placed.flatten() {
            Some(unit) => unit,
            None => self
                .h
                .x
                .ai_spawn_monster(sim.game, room, x, y, class, mode, spread, flags),
        }
    }
    /// Lends the AI store to the hooks while the think runs.
    fn lend_ai_store(
        &mut self,
        store: crate::monsters::ai::AiStore,
    ) -> Option<crate::monsters::ai::AiStore> {
        self.h.ai = Some(store);
        None
    }
    fn return_ai_store(&mut self) -> Option<crate::monsters::ai::AiStore> {
        self.h.ai.take()
    }
    /// The kill on this view's parts (the Baal clone with a missing owner:
    /// the death mode on its first think).
    fn kill(&mut self, game: &mut Game, unit: UnitId, killer: Option<UnitId>) {
        let mut cv = self.combat(game);
        super::reaction::kill_by(&mut cv, unit, killer);
    }
    /// The unit leaves its room and is removed (the caged barbarians at
    /// their portal, Baal at the stairs);
    /// every player is told (S→C 0x0A), as the quest host's removal.
    fn remove_unit(&mut self, game: &mut Game, unit: UnitId) {
        let Some((ty, guid)) = game.lists.unit(unit).map(|u| (u.ty as u8, u.guid)) else {
            return self.h.x.ai_remove_unit(game, unit);
        };
        let msg = crate::units::messages::remove_unit(ty, guid);
        for p in game.lists.units_of_type(crate::units::UnitType::Player) {
            self.h.x.send(p, &msg);
        }
        self.remove(game, unit);
    }
    fn link_clone(&mut self, game: &mut Game, unit: UnitId, clone: UnitId) {
        AiSummons::link_owner(self, game, clone, unit);
        AiSummons::link_owner(self, game, unit, clone);
    }
    /// Re-initialises the unit as `class` on the lent monster world;
    /// without one, the host's answer.
    fn reinit_class(&mut self, game: &mut Game, unit: UnitId, class: i32, mode: u8) {
        let mut sim = Sim {
            game,
            units: self.units,
            stats: self.stats,
            data: self.data,
        };
        let done = self
            .h
            .with_monster_world(|w, h| w.reinit(&mut sim, h, unit, class, u32::from(mode)));
        if done.is_none() {
            self.h.x.ai_reinit_class(sim.game, unit, class, mode);
        }
    }
    fn change_class_list(&mut self, game: &mut Game, unit: UnitId, class: i32) {
        if let Some(l) = self.create_state_list(unit, STATE_CHANGE_CLASS, None, 0) {
            self.stats
                .set(&mut *self.h, l, STAT_CHANGED_CLASS, class, 0, None);
            if let Err(e) = game.lists.queue_update(unit) {
                self.unit_error(crate::game::GameError::from(e).into());
            }
        }
    }
    fn wisp_buff(&mut self, game: &mut Game, target: UnitId, value: i32, expire: i32) {
        use crate::stats::lists::flag;
        let Some((ty, guid)) = self.units.get(target).map(|r| (r.ty, r.guid)) else {
            return;
        };
        let l = self
            .stats
            .alloc(flag::NEWLENGTH, expire, ty.index() as u32, guid);
        self.stats.set(&mut *self.h, l, 80, value, 0, None);
        self.stats.set_expire(l, expire);
        if let Err(e) = game.schedule_event(target, 12, expire, None, 0, 0) {
            self.unit_error(e.into());
        }
        self.stats.attach(&mut *self.h, target, l, true);
    }
    /// An 0xA4 record (class u16) on the unit, the unit queued for update.
    fn preload_class(&mut self, game: &mut Game, unit: UnitId, class: i32) {
        let r = super::event_records::EventRecord::Preload {
            class: class as u16,
        };
        self.h.event_records.push(unit, r);
        let _ = game.lists.queue_update(unit);
    }
    /// The unit find for the wisp: room = the unit's room, centre = its
    /// position, r = 32, with a callback. With a callback the usual filter
    /// is not run, so the find yields every unit of the chosen rooms in
    /// found order; the callback test (a live monster with `BaseId` 118) is
    /// the body's. No room: the host's answer.
    fn wisp_find(&mut self, game: &mut Game, unit: UnitId) -> Vec<UnitId> {
        let Some(room) = game.lists.unit(unit).and_then(|e| e.room()) else {
            return self.h.x.ai_wisp_find(game, unit);
        };
        let (x, y) = self.h.path_position(unit);
        let inside = self.h.drlg.subtiles(game, room).is_some_and(|b| {
            crate::monsters::init::find::strictly_inside((b.x, b.y, b.w, b.h), x, y, 32)
        });
        let rooms = if inside {
            vec![room]
        } else {
            game.lists
                .room(room)
                .map_or_else(Vec::new, |r| r.adjacent.clone())
        };
        rooms
            .into_iter()
            .flat_map(|r| game.lists.room_units(r))
            .collect()
    }
    /// Wave `w` (0..=4) is superunique 61 + w (Baal Subject 1..5; the
    /// hcIdx map is the identity): its class from the drop tables'
    /// `superuniques` row, the mapped id = row + the `monstats` count. No
    /// drop tables or row: the host's answer (`Pending::ai_wave`).
    fn wave(&self, w: i32) -> Option<(i32, i32)> {
        let row = 61 + w;
        let found = (0..=4).contains(&w).then_some(()).and_then(|_| {
            let d = self.h.object_drops.as_ref()?;
            let su = d.tables.superuniques.get(row as usize)?;
            let count = self.h.tables.combat.monstats.len() as i32;
            Some((row + count, su.class as i32))
        });
        found.or_else(|| self.h.x.ai_wave(w))
    }
    fn clear_room_portal_flag(&mut self, game: &mut Game, room: Option<RoomId>) {
        if let Some(r) = room {
            self.h.drlg.refresh_room(game, r, true);
        }
    }
    /// On the lent quest control inside the think (`QuestObjectHost::ai_quest_call`),
    /// else the Pending's answer.
    fn quest_call(&mut self, game: &mut Game, unit: UnitId, call: QuestCall) -> bool {
        if let Some(mut host) = self.h.quest_host.take() {
            let r = host.ai_quest_call(game, self, unit, call);
            self.h.quest_host = Some(host);
            if let Some(r) = r {
                return r;
            }
        }
        self.h.x.ai_quest_call(game, unit, call)
    }
}

/// The summon and minion seams: unit flags 2 and the target-node slot are
/// real; everything else keeps the narrow default of [`AiSummons`] until its owner wires it.
impl<X: Pending> AiSummons for View<'_, X> {
    fn path_has_points_no_target(&mut self, game: &mut Game, unit: UnitId) -> bool {
        let Some(p) = self.h.paths.as_mut() else {
            return false;
        };
        let tables = p.tables.clone();
        let Some(d) = p.dynamic_mut(unit) else {
            return false;
        };
        d.target_unit = None;
        if let Err(e) = d.set_path_type(&tables, false, crate::path::record::path_types::TOWARD) {
            self.h.errors.push(WiringError::Path(e));
        }
        crate::wiring::path::walk::build_path(self, game, unit);
        self.h
            .paths
            .as_ref()
            .and_then(|p| p.dynamic(unit))
            .is_some_and(|d| d.point_count != 0)
    }
    fn spot_class(&self, game: &Game, room: Option<RoomId>, x: i32, y: i32) -> i32 {
        let Some(at) = room.and_then(|r| self.h.drlg.find_room(game, r, x, y)) else {
            return 0;
        };
        self.h
            .drlg
            .drlg_room(game, at)
            .and_then(|(d, r)| d.coord_at(r, x, y))
            .map_or(0, |c| c.index as i32)
    }
    fn free_spot(
        &mut self,
        game: &mut Game,
        room: Option<RoomId>,
        cl: i32,
        class: i32,
    ) -> Option<(i32, i32)> {
        let room = room?;
        let coord = if cl > 0 {
            self.h
                .drlg
                .drlg_room(game, room)
                .and_then(|(d, dr)| d.coord_first(dr))
                .and_then(|list| list.iter().find(|c| c.index == cl as u32))
                .map(|c| crate::monsters::population::CoordRect {
                    rect: c.clipped,
                    node_flag: i32::from(c.node),
                    index: c.index as i32,
                })
        } else {
            None
        };
        let mut sim = Sim {
            game: &mut *game,
            units: &mut *self.units,
            stats: &mut *self.stats,
            data: self.data,
        };
        self.h
            .with_monster_world(|w, h| w.spawn_point_coord(&mut sim, h, room, coord, class))
            .flatten()
            .flatten()
    }
    fn free_point_masked(
        &mut self,
        _game: &mut Game,
        room: Option<RoomId>,
        x: i32,
        y: i32,
        size: i32,
        mask: u16,
        n: i32,
    ) -> Option<(i32, i32)> {
        let mut pt = crate::path::Point::new(x, y);
        crate::path::search::free_point_step(
            &crate::wiring::path::place::Rooms(&self.h.drlg),
            room,
            &mut pt,
            size,
            u32::from(mask),
            n,
        )
        .ok()
        .flatten()
        .map(|_| (pt.x, pt.y))
    }
    fn room_box(&self, game: &Game, room: RoomId) -> Option<(i32, i32, i32, i32)> {
        self.h
            .drlg
            .subtiles(game, room)
            .map(|r| (r.x, r.y, r.w, r.h))
    }
    fn class_dead_at(&self, game: &Game, room: RoomId, x: i32, y: i32, class: i32) -> bool {
        let Ok(cls) = u32::try_from(class) else {
            return false;
        };
        let Some(act) = game.lists.room(room).map(|r| r.act) else {
            return false;
        };
        let target_room = self.h.drlg.find_room(game, room, x, y).or_else(|| {
            game.lists.active_rooms(act).into_iter().find(|&r| {
                self.h
                    .drlg
                    .subtiles(game, r)
                    .is_some_and(|t| t.contains(x, y))
            })
        });
        if let Some(tr) = target_room {
            let dead_live = game.lists.room_units(tr).into_iter().any(|u| {
                self.units
                    .get(u)
                    .is_some_and(|r| r.ty == UnitType::Monster && r.class == cls)
                    && self.units.is_dead(u)
            });
            if dead_live {
                return true;
            }
        }
        let Some(store) = self.h.inactive.as_ref() else {
            return false;
        };
        let Some(list) = store.acts.get(usize::from(act)) else {
            return false;
        };
        list.iter().find(|n| n.x == x && n.y == y).is_some_and(|n| {
            n.monsters
                .iter()
                .any(|m| m.class == cls && m.bits & crate::units::inactive::mrec::DEAD != 0)
        })
    }
    fn trap_kind(&self, game: &Game, unit: UnitId) -> i32 {
        let level = self.level_id(game, unit);
        let Ok(level) = u32::try_from(level) else {
            return -1;
        };
        self.h
            .monster_world
            .as_ref()
            .and_then(|w| w.region_ai_field(level))
            .unwrap_or(-1)
    }
    fn set_trap_kind(&mut self, game: &mut Game, unit: UnitId, kind: i32) {
        let level = self.level_id(game, unit);
        let Ok(level) = u32::try_from(level) else {
            return;
        };
        if let Some(w) = self.h.monster_world.as_mut() {
            w.set_region_ai_field(level, kind);
        }
    }
    fn last_placed_point(&self, player: UnitId) -> (i32, i32) {
        self.h
            .paths
            .as_ref()
            .and_then(|p| p.last_placed.get(&player).copied())
            .unwrap_or((0, 0))
    }
    fn pets(&self, game: &Game, owner: UnitId) -> Vec<UnitId> {
        self.h
            .owner_pets(game, self.units, owner)
            .into_iter()
            .map(|(u, _)| u)
            .collect()
    }
    fn pet_count(&self, owner: UnitId) -> i32 {
        self.h.owner_pet_count(self.units, owner)
    }
    fn pet_type_of(&self, game: &Game, owner: UnitId, unit: UnitId) -> i32 {
        self.h.owner_pet_type_of(game, self.units, owner, unit)
    }
    fn pettype_count(&self) -> i32 {
        self.h.bodies.as_deref().map_or(0, |b| b.pettype_count)
    }
    fn attack_rating(&self, unit: UnitId) -> i32 {
        let Some(r) = self.units.get(unit) else {
            return 0;
        };
        if r.ty != UnitType::Player {
            return 0;
        }
        let f = self
            .h
            .tables
            .combat
            .charstats(r.class as i32)
            .map_or(0, |c| c.tohitfactor as i32);
        self.stats
            .unit_total(unit, crate::stats::ids::TOHIT, 0)
            .wrapping_add(
                5i32.wrapping_mul(
                    self.stats
                        .unit_total(unit, stat::DEXTERITY, 0)
                        .wrapping_sub(7),
                ),
            )
            .wrapping_add(f)
    }
    fn mastery_tohit(&self, unit: UnitId) -> Option<i32> {
        let weapon = self
            .h
            .skill_weapon_of(unit)
            .unwrap_or_else(|| self.h.x.current_weapon(unit))?;
        let skill = self.h.used_skill_of(unit).map(|e| e.skill);
        let throw = self.h.x.item_flag_throw(weapon)
            && skill
                .and_then(|s| self.h.tables.skills.skill(s))
                .is_some_and(|r| {
                    r.range == 2
                        && r.itypea1 != 0xFFFF
                        && self.h.x.itype_is(i32::from(r.itypea1), 48)
                });
        let stat_id: u16 = if throw { 345 } else { 342 };
        let Some(root) = self.stats.unit_list(unit) else {
            return Some(0);
        };
        let bonus = self
            .stats
            .full_entries(root)
            .into_iter()
            .filter(|&(k, _)| crate::stats::key_stat(k) == stat_id)
            .take(32)
            .filter(|&(k, _)| {
                self.h
                    .x
                    .item_is(weapon, i32::from(crate::stats::key_layer(k)))
            })
            .fold(0i32, |m, (_, v)| m.max(v));
        Some(bonus)
    }
    fn make_right_skill(&mut self, game: &mut Game, unit: UnitId, skill: i32) {
        let level = AiActs::skill_level(self, unit, skill, false).unwrap_or(1);
        if self.h.tables.skills.skill(skill).is_some_and(|r| r.aura) {
            let mut sim = Sim {
                game,
                units: &mut *self.units,
                stats: &mut *self.stats,
                data: self.data,
            };
            X::monster_right_aura(&mut *self.h, &mut sim, unit, skill, level);
        } else {
            AiSummons::set_hand_skill(self, unit, skill, true);
        }
    }
    fn set_hand_skill(&mut self, unit: UnitId, skill: i32, right: bool) {
        let Some(r) = self.units.get(unit) else {
            return;
        };
        let owner = crate::skills::list::ListOwner {
            monster: r.ty == UnitType::Monster,
            class: r.class as i32,
        };
        let rows = &self.h.tables.skills.skills;
        if owner.monster && !self.h.skill_lists.contains_key(&unit) {
            let skills: Vec<(i32, i32)> = self
                .h
                .monster_skills
                .get(&unit)
                .or_else(|| self.h.natural_skills.get(&unit))
                .map(|m| m.iter().map(|(&s, &l)| (s, l)).collect())
                .unwrap_or_default();
            if !skills.is_empty() {
                let list = self.h.skill_lists.entry(unit).or_default();
                for (s, l) in skills {
                    list.set_base(rows, owner, s, l.clamp(0, 255) as u8);
                }
            }
        } else if owner.monster {
            if let Some(lvl) = self
                .h
                .monster_skills
                .get(&unit)
                .and_then(|m| m.get(&skill))
                .or_else(|| self.h.natural_skills.get(&unit).and_then(|m| m.get(&skill)))
                .copied()
            {
                let list = self.h.skill_lists.entry(unit).or_default();
                if list.native(skill).is_none() {
                    list.set_base(rows, owner, skill, lvl.clamp(0, 255) as u8);
                }
            }
        }
        if let Some(list) = self.h.skill_lists.get_mut(&unit) {
            let _ = list.select(rows, !right, skill, -1);
        }
    }
    fn ranged_both(&self, unit: UnitId) -> bool {
        let Some((ty, class, mode)) = self.h.draw_identity_in(self.units, self.stats, unit) else {
            return false;
        };
        match ty {
            UnitType::Monster => {
                let t = &self.h.tables.combat;
                let row2 = usize::try_from(class)
                    .ok()
                    .and_then(|c| t.monstats.get(c))
                    .and_then(|m| t.monstats2.get(usize::from(m.monstatsex)));
                row2.is_some_and(|r| {
                    (!matches!(mode, 0 | 12) || r.compositedeath)
                        && matches!(&r.basew, b"bow " | b"xbw ")
                })
            }
            UnitType::Player => matches!(self.h.x.composit_weapon_class(unit), 1 | 7),
            _ => false,
        }
    }
    fn state_group_active(&self, unit: UnitId, state: i32) -> bool {
        let Some(bodies) = self.h.bodies.as_deref() else {
            return false;
        };
        let Ok(idx) = usize::try_from(state) else {
            return false;
        };
        let Some(&g) = bodies.state_group.get(idx).filter(|&&g| g != 0) else {
            return false;
        };
        bodies
            .state_group
            .iter()
            .enumerate()
            .any(|(s, &sg)| s != idx && sg == g && self.stats.has_state(unit, s as u32))
    }
    fn has_pgsv_state(&self, unit: UnitId) -> bool {
        self.stats.has_group(unit, 4)
    }
    fn state_stat(&self, unit: UnitId, state: i32, stat: i32) -> Option<i32> {
        let s = u16::try_from(state).ok()?;
        let st = u16::try_from(stat).ok()?;
        View::state_stat(self, unit, s, st)
    }
    fn monster_type_flags(&self, unit: UnitId) -> u32 {
        self.h
            .monster_data(unit)
            .map_or(0, |m| u32::from(m.type_flags))
    }
    /// The corpse find: the unit find from the unit's room around its
    /// position, radius n, flags 0x1002 (monsters, dead only), the unit
    /// itself excluded, no callback; the first unit found that passes the
    /// corpse test (a monster in mode 12, monstats2 `corpseSel` and not
    /// `deadCol`, no `udead` state) and is hostile to the unit. No room:
    /// none.
    fn corpse_find(&mut self, game: &mut Game, unit: UnitId, n: i32) -> Option<UnitId> {
        use crate::monsters::init::find::{self, find_flag, FindQuery};
        let room = game.lists.unit(unit).and_then(|e| e.room())?;
        let (x, y) = self.h.path_position(unit);
        let q = FindQuery {
            flags: find_flag::MONSTERS | find_flag::DEAD_ONLY,
            exclude: Some(unit),
            x,
            y,
            r: n,
            ..FindQuery::default()
        };
        let found = find::find_units(&mut AiFinder { v: self, game }, Some(room), &q);
        found
            .into_iter()
            .find(|&k| self.corpse_eatable(k) && AiActs::hostile(self, game, unit, k))
    }
    fn note_spawn_class(&mut self, unit: UnitId, class: i32) {
        self.h.spawn_class_notes.insert(unit, class);
    }
    /// The classes of the unit's level's monster region (the spawn class
    /// pick).
    fn region_classes(&self, game: &Game, unit: UnitId) -> Vec<i32> {
        let level = self.level_id(game, unit);
        let Ok(level) = u32::try_from(level) else {
            return Vec::new();
        };
        self.h
            .monster_world
            .as_ref()
            .and_then(|w| w.region_classes(level))
            .unwrap_or_default()
    }
    /// A skill missile for `owner` (`skill`, `level`, `missile`, x, y):
    /// both coordinates 0 take the owner's target position; still 0, or
    /// farther than 100 (max + min / 2): none; else a missile at the point
    /// (record flags 1) on the real missile store. In the recorded
    /// `ass-blade-sentinel` frame 28 the
    /// creeper's blade missile is the unit allocation that steps the game
    /// seed.
    fn skill_missile(
        &mut self,
        game: &mut Game,
        owner: UnitId,
        skill: i32,
        level: i32,
        missile: i32,
        x: i32,
        y: i32,
    ) -> Option<UnitId> {
        use crate::missiles::{self, MissileBodies, MissileParams};
        let (mut tx, mut ty) = (x, y);
        if tx == 0 && ty == 0 {
            (tx, ty) = MissileBodies::target_position(self, game, owner).unwrap_or((0, 0));
            if tx == 0 && ty == 0 {
                return None;
            }
        }
        let (ox, oy) = self.h.path_position(owner);
        let (dx, dy) = (
            ox.wrapping_sub(tx).wrapping_abs(),
            oy.wrapping_sub(ty).wrapping_abs(),
        );
        if dx.max(dy).wrapping_add(dx.min(dy) / 2) as u32 > 100 {
            return None;
        }
        let p = MissileParams {
            flags: 1,
            owner: Some(owner),
            class: missile,
            x: tx,
            y: ty,
            skill,
            level,
            ..MissileParams::default()
        };
        let mut store = self.h.missiles.take()?;
        let t = self.h.tables.clone();
        let made = {
            let mut cx = missiles::Ctx {
                tables: &t.missiles,
                store: &mut store,
                world: &mut *self,
            };
            missiles::create_missile(game, &mut cx, &p)
        };
        self.h.missiles = Some(store);
        made
    }
    /// `a` stores `b` as its owner (type and id, flag-ex 0x400; the source
    /// map the missile owner lookups read).
    fn link_owner(&mut self, game: &mut Game, a: UnitId, b: UnitId) {
        // A missile's owner is the unit this stores: the recorded
        // `ass-blade-sentinel` gives the blade missile the creeper as owner.
        if let Some(m) = self.h.missiles.as_mut().and_then(|s| s.get_mut(a)) {
            m.owner = self.units.get(b).map(|r| crate::missiles::UnitRef {
                ty: r.ty,
                guid: r.guid,
            });
            return;
        }
        let link = self
            .units
            .get(b)
            .map(|r| r.ty.index() as u32)
            .zip(game.lists.unit(b).map(|e| e.guid));
        if let Some(r) = self.units.get_mut(a) {
            match link {
                Some(l) => {
                    r.source = l;
                    r.flags2 |= 0x400;
                }
                None => {
                    r.source = (0, 0);
                    r.flags2 &= !0x400;
                }
            }
        }
        self.h.unit_source.insert(a, b);
    }
    /// The mode of a monster's entry: the skill's `monanim` (fixed when
    /// the entry is created).
    fn entry_mode(&self, unit: UnitId, skill: i32) -> Option<u8> {
        self.unit_skills(unit)
            .iter()
            .any(|&(s, _)| s == skill)
            .then(|| self.h.tables.skills.skill(skill).map(|r| r.monanim))
            .flatten()
    }
    /// The base level of a monster's entry.
    fn skill_base_level(&self, unit: UnitId, skill: i32) -> Option<i32> {
        if let Some(l) = self.h.skill_lists.get(&unit) {
            return l
                .view()
                .iter()
                .find(|e| e.skill == skill && e.owner_guid == -1)
                .map(|e| e.base);
        }
        self.unit_skills(unit)
            .iter()
            .find(|&&(s, _)| s == skill)
            .map(|&(_, l)| l)
    }
    /// The unit's list of init and summon entries, `(id, level)`.
    fn unit_skills(&self, unit: UnitId) -> Vec<(i32, i32)> {
        match self
            .h
            .monster_skills
            .get(&unit)
            .or_else(|| self.h.natural_skills.get(&unit))
        {
            Some(m) => m.iter().map(|(&s, &l)| (s, l)).collect(),
            None => Vec::new(),
        }
    }
    /// A monster with init or summon entries has a skill list.
    fn has_skill_list(&self, unit: UnitId) -> bool {
        self.h.monster_skills.contains_key(&unit) || self.h.natural_skills.contains_key(&unit)
    }
    fn class_skills(&self, class: i32) -> Vec<i32> {
        crate::skills::list::class_skills(&self.h.tables.skills.skills, class)
    }
    /// The final point of the unit's dynamic path; no dynamic path: (0, 0).
    fn path_final_point(&self, unit: UnitId) -> (i32, i32) {
        let p = self.h.paths.as_ref().and_then(|p| p.dynamic(unit));
        p.map_or((0, 0), |d| {
            let f = d.final_target();
            (f.x, f.y)
        })
    }
    /// The player's position-history ring the placement and the walk step
    /// write; read by the pet move's history walk. No ring: empty.
    fn position_history(&self, player: UnitId) -> (usize, [(i32, i32); 20]) {
        let mut out = [(0, 0); 20];
        let Some(hist) = self.h.paths.as_ref().and_then(|p| p.history.get(&player)) else {
            return (0, out);
        };
        for (o, e) in out.iter_mut().zip(hist.entries.iter()) {
            *o = (e.0 as i32, e.1 as i32);
        }
        (usize::from(hist.next), out)
    }
    /// The target point of the unit's dynamic path; none: (0, 0).
    fn path_target_point(&self, unit: UnitId) -> (i32, i32) {
        let p = self.h.paths.as_ref().and_then(|p| p.dynamic(unit));
        p.map_or((0, 0), |d| {
            let t = d.target();
            (t.x, t.y)
        })
    }
    /// The path target point := (x, y), target unit cleared (DesertTurret).
    fn set_path_target_point(&mut self, unit: UnitId, x: i32, y: i32) {
        self.h.path_set_target_point(unit, x, y);
    }
    /// The 64-direction toward (x, y) through the path provider
    /// (`View::path_dir64`); no provider: 0.
    fn direction64_to(&self, unit: UnitId, x: i32, y: i32) -> i32 {
        self.path_dir64(unit, (x, y)).unwrap_or(0)
    }
    /// Snaps the path direction to `dir` (GargoyleTrap).
    fn snap_direction(&mut self, unit: UnitId, dir: i32) {
        let _ = self.path_snap_direction(unit, dir);
    }
    /// The coordinate-list index, as the population view's: the room holding the point among
    /// `room` and its adjacency array; none (or no room) → 0; that room's record at the point →
    /// its index; no record → −1.
    fn coord_index(&self, game: &Game, room: Option<RoomId>, x: i32, y: i32) -> i32 {
        let Some(at) = room.and_then(|r| self.h.drlg.find_room(game, r, x, y)) else {
            return 0;
        };
        self.h
            .drlg
            .drlg_room(game, at)
            .and_then(|(d, r)| d.coord_at(r, x, y))
            .map_or(-1, |c| c.index as i32)
    }
    /// The palace guard's door hooks from the lent quest control. The Act
    /// V prisoner AI's hooks: the reads from the quest control's published
    /// states ([`Pending::quest_rescue`]); the calls with an effect queued
    /// for it ([`Pending::queue_quest_event`]); the dead-prison-door test is
    /// read here. Other hooks keep the default.
    fn quest_hook(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        player: Option<UnitId>,
        hook: crate::monsters::ai::QuestHook,
    ) -> bool {
        use super::QuestEvent;
        use crate::monsters::ai::QuestHook;
        let guid = game.lists.unit(unit).map_or(0, |e| e.guid);
        match hook {
            // The palace guard's A2Q4 hooks on the lent quest control;
            // none: false. The third is [`AiSummons::palace_guard_point`].
            QuestHook::PalaceDoorOpen => self
                .h
                .quest_host
                .as_mut()
                .is_some_and(|q| q.palace_door_open()),
            QuestHook::PalaceGuardAside => self
                .h
                .quest_host
                .as_mut()
                .is_some_and(|q| q.palace_guard_aside()),
            // The Dark Wanderer's minion hook.
            QuestHook::DarkWandererGone => {
                if let Some(mut host) = self.h.quest_host.take() {
                    host.wanderer_minions(game, self, unit);
                    self.h.quest_host = Some(host);
                }
                false
            }
            QuestHook::WussieLeaving => self.h.x.quest_rescue(guid).0,
            QuestHook::WussieLeave => {
                self.h.x.queue_quest_event(QuestEvent::WussieLeft { guid });
                false
            }
            QuestHook::WussieCanRescue => self.dead_prison_door_near(game, player.unwrap_or(unit)),
            QuestHook::WussieRescue => {
                if let Some(player) = player {
                    self.h
                        .x
                        .queue_quest_event(QuestEvent::WussieRescue { player, unit });
                }
                false
            }
            QuestHook::WussieWait => {
                self.h.x.queue_quest_event(QuestEvent::WussieWait);
                false
            }
            _ => false,
        }
    }
    /// The palace guard's point on the lent quest control: true and the guard's point while one
    /// of its two position flags is set; else 0 and (x, y) untouched (also with no control
    /// lent).
    fn palace_guard_point(&mut self, _game: &mut Game, x: i32, y: i32) -> (bool, i32, i32) {
        match self
            .h
            .quest_host
            .as_mut()
            .and_then(|q| q.palace_guard_point())
        {
            Some((px, py)) => (true, px, py),
            None => (false, x, y),
        }
    }
    /// The Dark Wanderer's walk target on the lent quest
    /// control; none lent: no target.
    fn dark_wanderer_target(&mut self, game: &mut Game, unit: UnitId) -> Option<(i32, i32)> {
        let mut host = self.h.quest_host.take()?;
        let r = host.wanderer_target(game, self, unit);
        self.h.quest_host = Some(host);
        r
    }
    /// The group's portal when spawned and existing.
    fn rescue_portal(&mut self, game: &mut Game, unit: UnitId) -> Option<Option<UnitId>> {
        let guid = game.lists.unit(unit)?.guid;
        let portal = self.h.x.quest_rescue(guid).1?;
        let o = game
            .lists
            .find_unit(crate::units::UnitType::Object, portal)?;
        Some(Some(o))
    }
    /// The quest active test on the game's quest control, lent to the
    /// hooks while the tick runs ([`super::ActionHooks::quest_host`]):
    /// true when an active function wants the player to talk to `unit`
    /// (and `8A 01 <GUID>` was sent). No lent control (a host without
    /// quests): false, no send.
    fn npc_wants_interact(&mut self, game: &mut Game, player: UnitId, unit: UnitId) -> bool {
        let Some((class, interact)) = self.npc_interact(unit) else {
            return false;
        };
        let Some(mut host) = self.h.quest_host.take() else {
            return false;
        };
        let r = host.npc_wants_interact(game, self, player, unit, class, interact);
        self.h.quest_host = Some(host);
        r
    }
    /// Evaluates a skill calc column on the unit (`calc`, `skill`,
    /// `level`).
    fn skill_calc(
        &mut self,
        game: &mut Game,
        unit: UnitId,
        skill: i32,
        calc: u32,
        level: i32,
    ) -> i32 {
        let t = self.h.tables.clone();
        let mut cv = self.combat(game);
        crate::skills::eval_skill(&mut cv, &t.skills, Some(unit), calc, skill, level)
    }
    /// The line-of-sight test with `mask` on the path provider; else the seam's
    /// default (clear).
    fn line_blocked_mask(&self, game: &Game, a: UnitId, b: UnitId, mask: u16) -> bool {
        self.units_line_blocked(game, a, b, mask).unwrap_or(false)
    }
    fn set_unit_flags2(&mut self, unit: UnitId, mask: u32) {
        if let Some(r) = self.units.get_mut(unit) {
            r.flags2 |= mask;
        }
    }
    fn target_slot(&self, unit: UnitId) -> i32 {
        self.units.get(unit).map_or(11, |r| r.node_index as i32)
    }
    /// Registers the unit as the node at the head of list `slot`; the
    /// unit's target-node slot := slot.
    fn register_target_node(&mut self, game: &mut Game, unit: UnitId, slot: i32) {
        let Some(r) = self.units.get_mut(unit) else {
            return;
        };
        let Ok(index) = u8::try_from(slot) else {
            return;
        };
        r.node_index = index.into();
        game.target_nodes.push_front(slot, unit);
    }
    /// From the published hireling facts: the `Id` of the
    /// unit's node when `owner` holds it.
    fn hireling_id(&self, _game: &Game, owner: UnitId, unit: UnitId) -> Option<i32> {
        match self.h.hireling_ai.ids.get(&unit) {
            Some(&(o, id)) if o == owner => i32::try_from(id).ok(),
            _ => None,
        }
    }
    /// The hireling row for (`id`, `level`) on the published rows.
    fn hireling_row(&self, _game: &Game, id: i32, level: i32) -> Option<HireRow> {
        let rows = self.h.hireling_ai.rows.as_ref()?;
        let i = rows.row_at(self.data.expansion, u32::try_from(id).ok()?, level)?;
        rows.rows.get(i).map(|r| r.ai_row())
    }
}

impl<X: Pending> View<'_, X> {
    /// The melee reach of a monster: its monstats2 `MeleeRng`, or for 255
    /// the weapon class in the current mode (through the disguise remap):
    /// 2 for `2ht` (class 6), else 0. A
    /// monster's class is hth in DT (0) and DD (12) unless its monstats2
    /// `compositeDeath` is set, else its monstats2 `BaseW`; no monstats2
    /// row is hth. A monster drawn as a player reads the host's composit
    /// class. `None`: no monstats / monstats2 row for the unit's class.
    pub(crate) fn monster_reach(&self, a: UnitId) -> Option<i32> {
        let t = &self.h.tables.combat;
        let row2 = |class: u32| {
            let ex = t.monstats.get(usize::try_from(class).ok()?)?.monstatsex;
            t.monstats2.get(usize::from(ex))
        };
        let rng = row2(self.units.get(a)?.class)?.meleerng;
        if rng != 255 {
            return Some(i32::from(rng));
        }
        let two_ht = match self.h.draw_identity_in(self.units, self.stats, a)? {
            (UnitType::Monster, class, mode) => row2(class).is_some_and(|r| {
                (!matches!(mode, 0 | 12) || r.compositedeath) && r.basew == *b"2ht "
            }),
            _ => self.h.x.composit_weapon_class(a) == crate::combat::range::WEAPON_CLASS_2HT,
        };
        Some(if two_ht { 2 } else { 0 })
    }

    /// Whether monster `a` is in melee range of `b` (with the `extra`
    /// reach), with the path provider and a monstats2 row: reach
    /// `MeleeRng` + 1 against the unit distance, then
    /// the collision line (mask 0x804). `None`: not answerable here (the
    /// host answers).
    pub(crate) fn monster_in_melee_range(
        &self,
        game: &Game,
        a: UnitId,
        b: UnitId,
        extra: i32,
    ) -> Option<bool> {
        let paths = self.h.paths.as_ref()?;
        let t = &self.h.tables.combat;
        let ar = self.units.get(a)?;
        let reach = if ar.ty == UnitType::Player {
            // For a player: the weapon's `rangeadder`, the host's
            // `melee_range` (0 without one).
            self.h.x.melee_range(a)
        } else {
            Some(ar).filter(|r| r.ty == UnitType::Monster)?;
            self.monster_reach(a)?
        };
        let dist = |a: UnitId, b: UnitId| {
            let pt = |u: UnitId| {
                let (x, y) = self.h.path_position(u);
                crate::path::Point { x, y }
            };
            crate::path::walk::geom::unit_distance(
                &paths.tables,
                pt(a),
                self.path_size(a),
                pt(b),
                self.path_size(b),
            )
        };
        // Step 2: the tentacle classes.
        let tentacle = self
            .units
            .get(b)
            .filter(|r| r.ty == UnitType::Monster)
            .and_then(|r| {
                t.monstats
                    .get(usize::try_from(r.class).ok()?)
                    .map(|m| m.baseid)
            });
        if matches!(tentacle, Some(258 | 261)) && reach + 8 > dist(a, b) {
            return Some(true);
        }
        // Step 3.
        let d = dist(a, b);
        if d <= 0 {
            return Some(true);
        }
        if reach.wrapping_add(extra).wrapping_add(1) < d {
            return Some(false);
        }
        Some(!self.units_line_blocked(game, a, b, 0x804).unwrap_or(false))
    }
}

/// The `SkillCheckWorld` of the AI on the DRLG rooms and the path
/// records; used once the host has turned the path provider on.
struct SkillRooms<'a, 'v, X: Pending> {
    v: &'a View<'v, X>,
    game: &'a Game,
}

impl<X: Pending> crate::monsters::ai::skill_check::SkillCheckWorld for SkillRooms<'_, '_, X> {
    fn position(&self, unit: UnitId) -> (i32, i32) {
        self.v.h.path_position(unit)
    }
    fn room(&self, unit: UnitId) -> Option<RoomId> {
        self.game.lists.unit(unit).and_then(|e| e.room())
    }
    fn has_unit_flag(&self, unit: UnitId, bit: u32) -> bool {
        self.v.units.get(unit).is_some_and(|r| r.flags & bit != 0)
    }
    fn dead_or_dying(&self, unit: UnitId) -> bool {
        self.v
            .units
            .get(unit)
            .is_some_and(|r| r.mode == 0 || r.mode == 12)
    }
    fn in_town(&self, room: RoomId) -> bool {
        self.v.h.drlg.in_town(self.game, room)
    }
    fn pattern_free(&self, room: Option<RoomId>, unit: UnitId, x: i32, y: i32, mask: u16) -> bool {
        let pattern = self
            .v
            .h
            .paths
            .as_ref()
            .and_then(|p| p.dynamic(unit))
            .map_or(0, |d| d.pattern);
        !crate::path::collision::pattern_collides(&self.v.h.drlg, room, x, y, pattern, mask)
    }
    fn free_point_room(
        &self,
        room: Option<RoomId>,
        unit: UnitId,
        p: (i32, i32),
        mask: u16,
    ) -> Option<RoomId> {
        let mut pt = crate::path::Point::new(p.0, p.1);
        crate::path::search::free_point(
            &crate::wiring::path::place::Rooms(&self.v.h.drlg),
            room,
            &mut pt,
            self.v.path_size(unit),
            u32::from(mask),
            false,
        )
        .ok()
        .flatten()
    }
    fn line_clear(&self, from: (i32, i32), to: (i32, i32), room: RoomId, mask: u16) -> bool {
        !crate::path::line::line_test(
            &self.v.h.drlg,
            Some(room),
            crate::path::Point::new(from.0, from.1),
            crate::path::Point::new(to.0, to.1),
            mask,
        )
        .blocked()
    }
    fn room_at(&self, unit: UnitId, x: i32, y: i32) -> Option<RoomId> {
        let from = self.room(unit)?;
        self.v.h.drlg.find_room(self.game, from, x, y)
    }
    fn diab_prison_ok(&self, room: Option<RoomId>, target: Option<UnitId>) -> bool {
        const PIECES: [(i32, i32, i32); 4] =
            [(1, 1, 340), (1, -1, 341), (-1, -1, 342), (-1, 1, 343)];
        let (Some(room), Some(target)) = (room, target) else {
            return false;
        };
        let Some(b) = self.v.h.drlg.subtiles(self.game, room) else {
            return false;
        };
        let (kx, ky) = self.v.h.path_position(target);
        for (dx, dy, class) in PIECES {
            let (x, y) = (kx.wrapping_add(dx), ky.wrapping_add(dy));
            if !(b.x <= x && x < b.x + b.w && b.y <= y && y < b.y + b.h) {
                return false;
            }
            let Some(m2) = self.v.h.tables.combat.monstats2(class) else {
                return false;
            };
            let mask = crate::monsters::population::placement::spawn_mask(m2.spawncol);
            let size = i32::from(m2.sizex);
            if crate::path::collision::size_value(&self.v.h.drlg, Some(room), x, y, size, mask) != 0
            {
                return false;
            }
        }
        true
    }
}

impl<X: Pending> View<'_, X> {
    /// The corpse test for eating: a monster in mode 12, monstats2
    /// `deadCol` off and `corpseSel` on, in no `udead` state.
    fn corpse_eatable(&self, t: UnitId) -> bool {
        let Some(r) = self.units.get(t) else {
            return false;
        };
        r.ty == UnitType::Monster
            && r.mode == 12
            && self
                .h
                .tables
                .combat
                .monstats2(r.class as i32)
                .is_some_and(|m| !m.deadcol && m.corpsesel)
            && !self.stats.has_group(t, 33)
    }
    /// The general corpse test: a monster in mode 12, in no `udead` state, its monstats2
    /// `corpseSel`.
    fn corpse_any(&self, t: UnitId) -> bool {
        let Some(r) = self.units.get(t) else {
            return false;
        };
        r.ty == UnitType::Monster
            && r.mode == 12
            && !self.stats.has_group(t, 33)
            && self
                .h
                .tables
                .combat
                .monstats2(r.class as i32)
                .is_some_and(|m| m.corpsesel)
    }
}

/// [`crate::monsters::init::find::FindWorld`] over the AI view (the
/// corpse search of [`AiActs::corpse_search`]).
struct AiFinder<'a, 'v, X: Pending> {
    v: &'a View<'v, X>,
    game: &'a Game,
}

impl<X: Pending> crate::monsters::init::find::FindWorld for AiFinder<'_, '_, X> {
    fn room_box(&self, room: RoomId) -> Option<(i32, i32, i32, i32)> {
        let t = self.v.h.drlg.subtiles(self.game, room)?;
        Some((t.x, t.y, t.w, t.h))
    }
    fn adjacent(&self, room: RoomId) -> Vec<RoomId> {
        self.game
            .lists
            .room(room)
            .map_or_else(Vec::new, |r| r.adjacent.clone())
    }
    fn room_in_town(&self, room: RoomId) -> bool {
        self.v.h.drlg.in_town(self.game, room)
    }
    fn room_units(&self, room: RoomId) -> Vec<UnitId> {
        self.game.lists.room_units(room)
    }
    fn unit_type(&self, unit: UnitId) -> Option<UnitType> {
        self.v.units.get(unit).map(|r| r.ty)
    }
    fn mode(&self, unit: UnitId) -> u32 {
        self.v.units.get(unit).map_or(0, |r| r.mode)
    }
    fn position(&self, unit: UnitId) -> (i32, i32) {
        self.v.h.path_position(unit)
    }
    fn unit_flags(&self, unit: UnitId) -> u32 {
        self.v.units.get(unit).map_or(0, |r| r.flags)
    }
    fn is_undead(&self, unit: UnitId) -> bool {
        self.v.h.is_undead(unit)
    }
    /// No caller here passes flag 0x08 (missiles).
    fn missile_explosion(&self, _: UnitId) -> Option<bool> {
        None
    }
    /// No caller here passes flag 0x200 (the line test).
    fn line_blocked(&self, _: (i32, i32), _: UnitId) -> bool {
        true
    }
}

#[cfg(test)]
mod e2_tests {
    use std::sync::Arc;

    use crate::monsters::ai::skill_check::SkillCheckWorld;
    use crate::skills::fake::{blank, monster_rec};
    use crate::units::UnitType;
    use crate::wiring::action::tests::Fx;
    use d2_data::tables::Monstats2;

    #[test]
    fn gap_17_diab_prison_ok_checks_four_bone_prison_spots() {
        let mut fx = Fx::new();
        let mut tables = (*fx.sim.sys.hooks.tables).clone();
        tables.combat.monstats.resize_with(344, monster_rec);
        tables.combat.monstats2.resize_with(344, blank::<Monstats2>);
        for c in 340..=343 {
            tables.combat.monstats[c].monstatsex = c as u16;
            tables.combat.monstats2[c].sizex = 1;
            tables.combat.monstats2[c].spawncol = 0;
        }
        fx.sim.sys.hooks.tables = Arc::new(tables);
        let a = fx.a;
        let target = fx.spawn(UnitType::Player, 0, a, 10, 10);

        let clear = fx.sim.with(&mut fx.game, |g, v| {
            let sr = super::SkillRooms { v, game: g };
            SkillCheckWorld::diab_prison_ok(&sr, Some(a), Some(target))
        });
        assert!(
            clear,
            "diab_prison_ok must return true when all 4 spots are clear"
        );

        if let Some(c) = fx.sim.sys.hooks.drlg.collision_mut(&fx.game, a, 11, 11) {
            *c |= 0x1;
        }
        let blocked = fx.sim.with(&mut fx.game, |g, v| {
            let sr = super::SkillRooms { v, game: g };
            SkillCheckWorld::diab_prison_ok(&sr, Some(a), Some(target))
        });
        assert!(
            !blocked,
            "diab_prison_ok must return false when a prison spot is blocked"
        );
    }
}

#[cfg(test)]
mod f2a_tests {
    use std::sync::Arc;

    use crate::monsters::ai::AiTargets;
    use crate::skills::fake::blank;
    use crate::units::UnitType;
    use crate::wiring::action::ai_scan::UNIT_FLAG_4;
    use crate::wiring::action::tests::Fx;
    use crate::world::objects::ObjectTables;
    use d2_data::tables::Objects;

    #[test]
    fn f2a_find_door_picks_nearest_closed_door_within_radius() {
        let mut fx = Fx::new();
        let mut door_row: Objects = blank();
        door_row.isdoor = 1;
        door_row.monsterok = 1;
        let mut chest_row: Objects = blank();
        chest_row.isdoor = 0;
        let tables = Arc::new(ObjectTables {
            objects: vec![chest_row, door_row],
            shrines: Vec::new(),
            levels: Vec::new(),
            objgroup: Vec::new(),
            leveldefs: Vec::new(),
        });
        fx.sim.create_objects(tables);
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        // Chest at dist^2 = 1 (not a door), open door at dist^2 = 1, far door at dist^2 = 9,
        // closed door at dist^2 = 4 (nearer), closed door at dist^2 = 8 (farther).
        let _chest = fx.spawn(UnitType::Object, 0, a, 11, 10);
        fx.sim.sys.units.get_mut(_chest).unwrap().mode = 0;
        let open_door = fx.spawn(UnitType::Object, 1, a, 10, 11);
        fx.sim.sys.units.get_mut(open_door).unwrap().mode = 2;
        let far_door = fx.spawn(UnitType::Object, 1, a, 13, 10);
        fx.sim.sys.units.get_mut(far_door).unwrap().mode = 0;
        let near_door = fx.spawn(UnitType::Object, 1, a, 12, 10);
        fx.sim.sys.units.get_mut(near_door).unwrap().mode = 0;
        let mid_door = fx.spawn(UnitType::Object, 1, a, 12, 12);
        fx.sim.sys.units.get_mut(mid_door).unwrap().mode = 0;

        let found = fx
            .sim
            .with(&mut fx.game, |g, v| AiTargets::find_door(v, g, m));
        assert_eq!(found, Some(near_door));
    }

    #[test]
    fn f2a_special_walk_target_picks_nearest_reachable_threat() {
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let mut t = (*fx.sim.hooks().tables).clone();
        t.combat.monstats[0].threat = 5;
        fx.sim.hooks().tables = Arc::new(t);
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        // Unreachable player behind BARRIER_X = 20, reachable good ally at (14, 10).
        let p_far = fx.spawn(UnitType::Player, 1, a, 25, 10);
        let ally = fx.spawn(UnitType::Monster, 0, a, 14, 10);
        for u in [m, p_far, ally] {
            fx.sim.sys.units.get_mut(u).unwrap().flags |= UNIT_FLAG_4;
        }
        fx.sim
            .with(&mut fx.game, |g, v| v.set_alignment(g, ally, 2));
        fx.game.lists.add_client(
            Some(p_far),
            None,
            crate::units::lists::client_state::IN_GAME,
        );
        fx.tick();

        let store = crate::monsters::ai::AiStore::default();
        let found = fx.sim.with(&mut fx.game, |g, v| {
            AiTargets::special_walk_target(v, g, m, p_far, &store)
        });
        assert_eq!(found.map(|(u, _)| u), Some(ally));
        let excluded = fx.sim.with(&mut fx.game, |g, v| {
            AiTargets::special_walk_target(v, g, m, ally, &store)
        });
        assert_eq!(excluded, None);
    }

    #[test]
    fn f2a_path_pattern_and_move_mask() {
        use crate::monsters::ai::AiActs;
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        fx.sim.with(&mut fx.game, |_, v| {
            AiActs::set_path_pattern(v, m, 5);
            AiActs::set_move_mask(v, m, 0x3C01);
        });
        let pat = fx.sim.with(&mut fx.game, |_, v| AiActs::path_pattern(v, m));
        assert_eq!(pat, 5);
        let mask = fx
            .sim
            .hooks()
            .paths
            .as_ref()
            .unwrap()
            .dynamic(m)
            .unwrap()
            .move_mask;
        assert_eq!(mask, 0x3C01);
    }

    #[test]
    fn f2a_stamp_pattern_clear_cell_point_and_pattern_collides() {
        use crate::monsters::ai::AiActs;
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        fx.sim.with(&mut fx.game, |g, v| {
            AiActs::stamp_pattern(v, g, Some(a), 12, 12, 1, 0x100);
        });
        let hit_pt = fx.sim.with(&mut fx.game, |g, v| {
            AiActs::point_collides(v, g, Some(a), 12, 12, 0x100)
        });
        assert!(hit_pt, "stamped cell must collide with 0x100");
        fx.sim.with(&mut fx.game, |g, v| {
            AiActs::clear_cell(v, g, Some(a), 12, 12, 0x100);
        });
        let cleared_pt = fx.sim.with(&mut fx.game, |g, v| {
            AiActs::point_collides(v, g, Some(a), 12, 12, 0x100)
        });
        assert!(
            !cleared_pt,
            "cleared cell must no longer collide with 0x100"
        );
        if let Some(c) = fx.sim.sys.hooks.drlg.collision_mut(&fx.game, a, 10, 10) {
            *c |= 0x40;
        }
        let pat_hit = fx.sim.with(&mut fx.game, |g, v| {
            AiActs::pattern_collides(v, g, m, 2, 0x40)
        });
        assert!(pat_hit, "pattern_collides must detect 0x40 at monster pos");
    }

    #[test]
    fn f2a_place_unit_and_free_point() {
        use crate::monsters::ai::AiActs;
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        if let Some(c) = fx.sim.sys.hooks.drlg.collision_mut(&fx.game, a, 14, 14) {
            *c |= 0x1;
        }
        let free = fx.sim.with(&mut fx.game, |g, v| {
            AiActs::free_point(v, g, Some(a), 14, 14, 1)
        });
        assert!(free.is_some(), "free_point must find a nearby open cell");
        assert_ne!(free, Some((14, 14)), "free_point must skip blocked cell");
        let placed = fx.sim.with(&mut fx.game, |g, v| {
            AiActs::place_unit(v, g, m, Some(a), 15, 15)
        });
        assert!(placed, "place_unit must succeed on clear cell");
        assert_eq!(fx.sim.hooks().path_position(m), (15, 15));
    }

    #[test]
    fn f2a_move_in_radius_sets_mode_and_steps() {
        use crate::monsters::ai::AiActs;
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        fx.sim.sys.data.monsters[0].moves |= 1 << 8;
        let mut t_tables = (*fx.sim.hooks().tables).clone();
        t_tables.combat.monstats[0].baseid = 110;
        fx.sim.hooks().tables = Arc::new(t_tables);
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let t = fx.spawn(UnitType::Player, 1, a, 20, 10);
        fx.sim
            .hooks()
            .paths
            .as_mut()
            .unwrap()
            .dynamic_mut(m)
            .unwrap()
            .stop_distance = 5;
        let ok = fx.sim.with(&mut fx.game, |g, v| {
            AiActs::move_in_radius(v, g, m, t, 8, 4, 2)
        });
        assert!(ok, "move_in_radius must start the requested mode");
        assert_eq!(fx.sim.sys.units.get(m).unwrap().mode, 8);
        let d = fx.sim.hooks().paths.as_ref().unwrap().dynamic(m).unwrap();
        assert_eq!(d.stop_distance, 0);
        assert_eq!((i32::from(d.target_x), i32::from(d.target_y)), (14, 10));
    }

    #[test]
    fn f2a_set_path_target_and_path_has_points() {
        use crate::monsters::ai::AiActs;
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let p = fx.spawn(UnitType::Player, 1, a, 14, 10);
        fx.sim.with(&mut fx.game, |_, v| {
            AiActs::set_path_target(v, m, p);
        });
        let tu = fx
            .sim
            .hooks()
            .paths
            .as_ref()
            .unwrap()
            .dynamic(m)
            .unwrap()
            .target_unit;
        assert_eq!(tu.map(|t| t.unit), Some(p));
        let has_pts = fx
            .sim
            .with(&mut fx.game, |g, v| AiActs::path_has_points(v, g, m, p));
        assert!(has_pts, "path_has_points must be true for reachable target");
    }

    #[test]
    fn f2a_owner_record_and_quest_flag() {
        use crate::items::ItemTables;
        use crate::monsters::ai::{AiActs, AiStore, UnitRef};
        use crate::rng::Seed;
        use crate::wiring::economy::QuestLoan;
        use crate::wiring::interaction::tests::Rest;
        use crate::world::quests::{QuestControl, QuestTables};
        use std::collections::BTreeMap;

        let mut fx = Fx::new();
        let a = fx.a;
        let p = fx.spawn(UnitType::Player, 0, a, 10, 10);
        let pet = fx.spawn(UnitType::Monster, 0, a, 11, 10);
        let pguid = fx.sim.sys.units.get(p).unwrap().guid;
        let mut ai = AiStore::default();
        ai.entry(pet)
            .control
            .get_or_insert_with(Default::default)
            .minion_owner = Some(UnitRef {
            ty: UnitType::Player,
            guid: pguid,
        });
        fx.sim.hooks().ai = Some(ai);

        let rec = fx
            .sim
            .with(&mut fx.game, |_, v| AiActs::owner_record(v, pet));
        assert_eq!(rec, Some((0, pguid)));

        let qtables = QuestTables::load().expect("quest tables");
        let quests = QuestControl::new(&qtables, &mut Seed::init_low(1)).expect("quests");
        let mut rest = Rest::default();
        rest.quests.entry(p).or_default().flags[0].set(21, 0);
        fx.sim.hooks().quest_host = Some(Box::new(QuestLoan::<Rest> {
            quests,
            rest,
            tables: ItemTables::default(),
            inv: None,
            chats: BTreeMap::new(),
        }));
        let qf = fx
            .sim
            .with(&mut fx.game, |_, v| AiActs::quest_flag(v, p, 0, 21, 0));
        assert!(
            qf,
            "quest_flag must read the player's quest bit from QuestLoan"
        );
    }

    #[test]
    fn f2a_portal_guid_reads_player_portal() {
        use crate::drlg::TileRect;
        use crate::monsters::ai::AiActs;
        use d2_data::tables::{Leveldefs, Levels};

        let mut fx = Fx::with_rooms(&[
            (2, TileRect::new(0, 0, 8, 8)),
            (1, TileRect::new(0, 16, 8, 8)),
        ]);
        fx.sim.hooks().enable_paths().unwrap();
        let mut objects = vec![blank::<Objects>(); 61];
        objects[59].initfn = 11;
        objects[59].operatefn = 15;
        fx.sim.create_objects(Arc::new(ObjectTables {
            objects,
            shrines: Vec::new(),
            levels: vec![blank::<Levels>(); 150],
            objgroup: Vec::new(),
            leveldefs: vec![blank::<Leveldefs>(); 150],
        }));
        let a = fx.a;
        let p = fx.spawn(UnitType::Player, 0, a, 10, 10);
        let (made, _) = fx.sim.with(&mut fx.game, |g, v| v.town_portal_cast(g, p));
        assert_eq!(made, 1);
        let expected = fx.sim.hooks().portals.player_portal(p);
        assert!(expected.is_some());
        let got = fx.sim.with(&mut fx.game, |_, v| AiActs::portal_guid(v, p));
        assert_eq!(got, expected);
    }

    #[test]
    fn f2a_target_unit_reads_last_attacker() {
        use crate::combat::CombatWorld;
        use crate::monsters::ai::AiActs;

        let mut fx = Fx::new();
        let a = fx.a;
        let overseer = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let attacker = fx.spawn(UnitType::Player, 0, a, 12, 10);
        fx.sim.with(&mut fx.game, |g, v| {
            let mut cv = v.combat(g);
            CombatWorld::set_last_attacker(&mut cv, overseer, attacker);
        });
        let got = fx
            .sim
            .with(&mut fx.game, |g, v| AiActs::target_unit(v, g, overseer));
        assert_eq!(got, Some(attacker));
    }

    #[test]
    fn f2a_link_clone_sets_bidirectional_source() {
        use crate::monsters::ai::{AiActs, AiUnits};

        let mut fx = Fx::new();
        let a = fx.a;
        let baal = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let clone = fx.spawn(UnitType::Monster, 0, a, 12, 10);
        fx.sim.with(&mut fx.game, |g, v| {
            AiActs::link_clone(v, g, baal, clone);
        });
        let (s_clone, s_baal) = fx.sim.with(&mut fx.game, |_, v| {
            (
                AiUnits::source_unit(v, clone),
                AiUnits::source_unit(v, baal),
            )
        });
        assert_eq!(s_clone, Some(baal));
        assert_eq!(s_baal, Some(clone));
    }

    #[test]
    fn f2a_wisp_buff_attaches_timed_magic_find() {
        use crate::monsters::ai::AiActs;

        let mut fx = Fx::new();
        let a = fx.a;
        let p = fx.spawn(UnitType::Player, 0, a, 10, 10);
        let before = fx.sim.sys.stats.unit_total(p, 80, 0);
        let expire = fx.game.after(100);
        fx.sim.with(&mut fx.game, |g, v| {
            AiActs::wisp_buff(v, g, p, 50, expire);
        });
        assert_eq!(fx.sim.sys.stats.unit_total(p, 80, 0), before + 50);
    }

    #[test]
    fn f2a_clear_room_portal_flag_clears_drlg_flag() {
        use crate::drlg::room_flags;
        use crate::monsters::ai::AiActs;

        let mut fx = Fx::new();
        let a = fx.a;
        fx.sim.hooks().drlg.refresh_room(&fx.game, a, false);
        let before = {
            let (d, r) = fx.sim.hooks().drlg.drlg_room(&fx.game, a).unwrap();
            d.room(r).flags & room_flags::PORTAL != 0
        };
        assert!(before);
        fx.sim.with(&mut fx.game, |g, v| {
            AiActs::clear_room_portal_flag(v, g, Some(a));
        });
        let after = {
            let (d, r) = fx.sim.hooks().drlg.drlg_room(&fx.game, a).unwrap();
            d.room(r).flags & room_flags::PORTAL != 0
        };
        assert!(
            !after,
            "clear_room_portal_flag must clear room_flags::PORTAL"
        );
    }

    #[test]
    fn f2a_drehya_portal_wait_and_update() {
        use crate::items::ItemTables;
        use crate::monsters::ai::{AiQuests, PortalNpc};
        use crate::rng::Seed;
        use crate::wiring::economy::QuestLoan;
        use crate::wiring::interaction::tests::Rest;
        use crate::world::quests::{QuestControl, QuestTables};
        use d2_data::tables::Levels;
        use std::collections::BTreeMap;

        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let mut objects = vec![blank::<Objects>(); 200];
        objects[189].initfn = 61;
        fx.sim.create_objects(Arc::new(ObjectTables {
            objects,
            shrines: Vec::new(),
            levels: vec![blank::<Levels>(); 150],
            objgroup: Vec::new(),
            leveldefs: Vec::new(),
        }));
        let qtables = QuestTables::load().expect("quest tables");
        let mut quests = QuestControl::new(&qtables, &mut Seed::init_low(1)).expect("quests");
        let qi = quests.find(33).expect("a5q3 chain");
        quests.records[qi].not_intro = true;
        quests.records[qi].status = 0;
        fx.sim.hooks().quest_host = Some(Box::new(QuestLoan::<Rest> {
            quests,
            rest: Rest::default(),
            tables: ItemTables::default(),
            inv: None,
            chats: BTreeMap::new(),
        }));
        let a = fx.a;
        let anya = fx.spawn(UnitType::Monster, 0, a, 12, 14);

        let setup_ok = fx.sim.with(&mut fx.game, |g, v| {
            AiQuests::portal_setup(v, g, anya, PortalNpc::Drehya)
        });
        assert!(setup_ok);
        let waiting = fx
            .sim
            .with(&mut fx.game, |g, v| AiQuests::drehya_wait(v, g));
        assert!(waiting, "drehya_wait must be true while anya == 0");

        fx.sim
            .with(&mut fx.game, |g, v| AiQuests::drehya_update(v, g));
        let mut loan = fx
            .sim
            .hooks()
            .quest_host
            .take()
            .unwrap()
            .into_any()
            .downcast::<QuestLoan<Rest>>()
            .unwrap();
        assert_eq!(loan.quests.records[qi].status, 2);
        assert_eq!(loan.quests.records[qi].extra.a5.q3.outside_pos, (12, 14));
        loan.quests.records[qi].extra.a5.q3.anya = 1;
        fx.sim.hooks().quest_host = Some(loan);

        let waiting_after = fx
            .sim
            .with(&mut fx.game, |g, v| AiQuests::drehya_wait(v, g));
        assert!(!waiting_after);
        let spawned = fx.sim.with(&mut fx.game, |g, v| {
            AiQuests::spawn_outside_portal(v, g, anya, PortalNpc::Drehya)
        });
        assert!(spawned, "spawn_outside_portal must spawn Anya's portal");
        let coords = fx.sim.with(&mut fx.game, |g, v| {
            AiQuests::portal_coords(v, g, anya, PortalNpc::Drehya)
        });
        assert_eq!(coords, Some((12, 14)));
        fx.sim.with(&mut fx.game, |g, v| {
            AiQuests::spawn_town_portal(v, g, anya, PortalNpc::Drehya);
        });
        let loan = fx
            .sim
            .hooks()
            .quest_host
            .take()
            .unwrap()
            .into_any()
            .downcast::<QuestLoan<Rest>>()
            .unwrap();
        assert_eq!(loan.quests.records[qi].extra.a5.q3.anya, 2);
        assert!(loan.quests.records[qi].extra.a5.q3.outside_may_close);
    }

    #[test]
    fn f2a_gap_31_udead_state_excludes_used_corpses() {
        use crate::stats::{StatLists, StateTable};
        let mut fx = Fx::new();
        let mut data = (*crate::stats::tests::data()).clone();
        data.states = StateTable::synthetic(185, &[(104, 33)]);
        fx.sim.sys.stats = StatLists::new(Arc::new(data));
        let a = fx.a;
        let mut t = (*fx.sim.hooks().tables).clone();
        t.combat.monstats2[0].corpsesel = true;
        t.combat.monstats2[0].deadcol = false;
        fx.sim.hooks().tables = Arc::new(t);
        let corpse = fx.spawn(UnitType::Monster, 0, a, 12, 12);
        fx.sim.sys.units.get_mut(corpse).unwrap().mode = 12;
        let ok_before = fx.sim.with(&mut fx.game, |_, v| {
            v.corpse_eatable(corpse) && v.corpse_any(corpse)
        });
        assert!(ok_before);
        fx.sim.sys.stats.toggle_state(corpse, 104, true);
        let ok_after = fx.sim.with(&mut fx.game, |_, v| {
            v.corpse_eatable(corpse) || v.corpse_any(corpse)
        });
        assert!(
            !ok_after,
            "corpse with udead state must not be reusable by monsters"
        );
    }

    #[test]
    fn f2a_gap_61_nearest_evil_monster() {
        let mut fx = Fx::new();
        let a = fx.a;
        let raider = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let good_close = fx.spawn(UnitType::Monster, 0, a, 11, 10);
        let dead_close = fx.spawn(UnitType::Monster, 0, a, 10, 11);
        let evil_near = fx.spawn(UnitType::Monster, 0, a, 13, 10);
        let _evil_far = fx.spawn(UnitType::Monster, 0, a, 18, 10);
        fx.sim
            .with(&mut fx.game, |g, v| v.set_alignment(g, good_close, 2));
        fx.sim.sys.units.get_mut(dead_close).unwrap().mode = 12;
        let got = fx.sim.with(&mut fx.game, |g, v| {
            AiTargets::nearest_evil_monster(v, g, raider)
        });
        assert_eq!(got, Some(evil_near));
    }

    #[test]
    fn f2a_gap_62_start_overlay() {
        use crate::monsters::ai::AiModes;
        use crate::stats::lists::flag;
        let mut fx = Fx::new();
        let mut t = (*fx.sim.hooks().tables).clone();
        t.overlay_count = 200;
        fx.sim.hooks().tables = Arc::new(t);
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        fx.sim.with(&mut fx.game, |g, v| {
            AiModes::start_overlay(v, g, m, 150);
        });
        let root = fx.sim.sys.stats.unit_list(m).unwrap();
        let ov = fx
            .sim
            .sys
            .stats
            .list_by_flags(root, flag::OVERLAY)
            .expect("start_overlay must attach an overlay stat list");
        assert_eq!(fx.sim.sys.stats.base(ov, 178, 0), 150);
    }

    #[test]
    fn f2a_gap_65_set_facing() {
        use crate::monsters::ai::AiModes;
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let a = fx.a;
        let npc = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        fx.sim.with(&mut fx.game, |_, v| {
            AiModes::set_facing(v, npc, 0x34);
        });
        let d = fx.sim.hooks().paths.as_ref().unwrap().dynamic(npc).unwrap();
        assert_eq!(d.new_direction, 0x34);
    }

    #[test]
    fn f2a_monsters_11_life_percent_shifts_fixed_point() {
        use crate::monsters::ai::AiUnits;
        let mut fx = Fx::new();
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        // 1.5/2.9 HP in 8.8 fixed point: shifted gives 1*100/2 = 50 (unshifted gives 51).
        fx.sim.with(&mut fx.game, |_, v| {
            v.set_base(m, crate::stats::stat::MAXHP, (2 << 8) + 230);
            v.set_base(m, crate::stats::stat::HITPOINTS, (1 << 8) + 128);
        });
        let pct = fx
            .sim
            .with(&mut fx.game, |_, v| AiUnits::life_percent(v, m));
        assert_eq!(pct, 50);
    }
}

#[cfg(test)]
mod f2b_tests {
    use crate::drlg::TileRect;
    use crate::monsters::ai::AiSummons;
    use crate::units::inactive::{mrec, MonsterRecord};
    use crate::units::UnitType;
    use crate::wiring::action::tests::{Fx, LEVEL};

    #[test]
    fn f2b_path_has_points_no_target_uses_stored_point() {
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let a = fx.a;
        let boss = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let dummy = fx.spawn(UnitType::Player, 0, a, 11, 10);
        fx.sim.with(&mut fx.game, |_, v| {
            v.path_set_target_unit(boss, dummy);
            v.h.paths
                .as_mut()
                .unwrap()
                .dynamic_mut(boss)
                .unwrap()
                .set_target_point(14, 10);
        });
        let ok = fx.sim.with(&mut fx.game, |g, v| {
            AiSummons::path_has_points_no_target(v, g, boss)
        });
        assert!(ok, "reachable stored target point must produce path points");
        let tu = fx
            .sim
            .hooks()
            .paths
            .as_ref()
            .unwrap()
            .dynamic(boss)
            .unwrap()
            .target_unit;
        assert!(tu.is_none(), "target_unit must be cleared");
        for dx in -1..=1 {
            for dy in -1..=1 {
                if (dx, dy) != (0, 0) {
                    if let Some(c) =
                        fx.sim
                            .hooks()
                            .drlg
                            .collision_mut(&fx.game, a, 10 + dx, 10 + dy)
                    {
                        *c |= 0xFFFF;
                    }
                }
            }
        }
        fx.sim
            .hooks()
            .paths
            .as_mut()
            .unwrap()
            .dynamic_mut(boss)
            .unwrap()
            .set_target_point(14, 10);
        let blocked = fx.sim.with(&mut fx.game, |g, v| {
            AiSummons::path_has_points_no_target(v, g, boss)
        });
        assert!(
            !blocked,
            "walled-in unit must have no path points to target"
        );
    }

    #[test]
    fn f2b_free_point_masked_finds_clear_spot_with_step() {
        let mut fx = Fx::new();
        let a = fx.a;
        if let Some(c) = fx.sim.hooks().drlg.collision_mut(&fx.game, a, 10, 10) {
            *c |= 0x805;
        }
        let pt = fx.sim.with(&mut fx.game, |g, v| {
            AiSummons::free_point_masked(v, g, Some(a), 10, 10, 2, 0x805, 3)
        });
        let (px, py) = pt.expect("free_point_masked must find a clear spot");
        assert_ne!((px, py), (10, 10));
        assert_eq!(
            fx.sim
                .hooks()
                .drlg
                .collision(&fx.game, a, px, py)
                .unwrap_or(0)
                & 0x805,
            0
        );
    }

    #[test]
    fn f2b_room_box_and_class_dead_at_active_and_inactive() {
        let mut fx = Fx::with_rooms(&[
            (LEVEL, TileRect::new(0, 0, 8, 8)),
            (LEVEL, TileRect::new(8, 0, 8, 8)),
            (LEVEL, TileRect::new(16, 0, 8, 8)),
        ]);
        fx.sim.hooks().enable_inactive_store();
        let a = fx.a;
        let far = fx
            .game
            .lists
            .active_rooms(0)
            .into_iter()
            .find(|&r| {
                fx.sim
                    .hooks()
                    .drlg
                    .subtiles(&fx.game, r)
                    .is_some_and(|t| t.x == 80)
            })
            .expect("third room at subtile x=80");
        let rbox = fx
            .sim
            .with(&mut fx.game, |g, v| AiSummons::room_box(v, g, a));
        assert_eq!(rbox, Some((0, 0, 40, 40)));

        let dead_cat = fx.spawn(UnitType::Monster, 0, far, 85, 10);
        fx.sim.sys.units.get_mut(dead_cat).unwrap().mode = 12;
        let live_cat = fx.spawn(UnitType::Monster, 0, far, 86, 10);
        let lr = fx.sim.sys.units.get_mut(live_cat).unwrap();
        lr.class = 1;
        lr.mode = 1;

        fx.sim.hooks().inactive.as_mut().unwrap().push_monster(
            0,
            (120, 0),
            MonsterRecord {
                class: 77,
                bits: mrec::DEAD,
                ..MonsterRecord::default()
            },
        );
        fx.sim.hooks().inactive.as_mut().unwrap().push_monster(
            0,
            (120, 0),
            MonsterRecord {
                class: 78,
                bits: 0,
                ..MonsterRecord::default()
            },
        );

        let checks = fx.sim.with(&mut fx.game, |g, v| {
            (
                AiSummons::class_dead_at(v, g, a, 80, 0, 0),
                AiSummons::class_dead_at(v, g, a, 80, 0, 1),
                AiSummons::class_dead_at(v, g, a, 120, 0, 77),
                AiSummons::class_dead_at(v, g, a, 120, 0, 78),
            )
        });
        assert_eq!(checks, (true, false, true, false));
    }

    #[test]
    fn f2b_spot_class_reads_room_coord_index() {
        let mut fx = Fx::new();
        let a = fx.a;
        let cl = fx.sim.with(&mut fx.game, |g, v| {
            AiSummons::spot_class(v, g, Some(a), 10, 10)
        });
        assert!(
            cl > 0,
            "spot_class must return room coord record index, got {cl}"
        );
    }

    #[test]
    fn f2b_pets_count_and_pet_type_of() {
        use crate::player::pets::{PetLists, PetNode, NODE_SKIP};
        use crate::skills::use_::bodies::BodyTables;
        use std::sync::Arc;
        let mut fx = Fx::new();
        let a = fx.a;
        let owner = fx.spawn(UnitType::Player, 0, a, 10, 10);
        let p1 = fx.spawn(UnitType::Monster, 0, a, 11, 10);
        let p2_dead = fx.spawn(UnitType::Monster, 0, a, 12, 10);
        let p3_skip = fx.spawn(UnitType::Monster, 0, a, 13, 10);
        let merc = fx.spawn(UnitType::Monster, 0, a, 14, 10);
        let other = fx.spawn(UnitType::Monster, 0, a, 15, 10);
        fx.sim.sys.units.get_mut(p2_dead).unwrap().mode = 12;

        let g = |u| fx.game.lists.unit(u).unwrap().guid as i32;
        let mut pl = PetLists::new(8);
        pl.entries[3].nodes.push(PetNode {
            flags: 0,
            guid: g(p1),
            extra: [0; 3],
        });
        pl.entries[3].nodes.push(PetNode {
            flags: 0,
            guid: g(p2_dead),
            extra: [0; 3],
        });
        pl.entries[3].nodes.push(PetNode {
            flags: NODE_SKIP,
            guid: g(p3_skip),
            extra: [0; 3],
        });
        pl.entries[3].count = 2;
        pl.entries[7].nodes.push(PetNode {
            flags: 0,
            guid: g(merc),
            extra: [0; 3],
        });
        pl.entries[7].count = 1;
        fx.sim.hooks().pet_lists.insert(owner, pl);
        fx.sim.hooks().bodies = Some(Arc::new(BodyTables {
            pettype_count: 8,
            ..BodyTables::default()
        }));

        let (pets, count, pt_count, pt_p1, pt_merc, pt_other) =
            fx.sim.with(&mut fx.game, |g, v| {
                (
                    AiSummons::pets(v, g, owner),
                    AiSummons::pet_count(v, owner),
                    AiSummons::pettype_count(v),
                    AiSummons::pet_type_of(v, g, owner, p1),
                    AiSummons::pet_type_of(v, g, owner, merc),
                    AiSummons::pet_type_of(v, g, owner, other),
                )
            });
        assert_eq!(pets, vec![p1, merc]);
        assert_eq!(count, 3);
        assert_eq!(pt_count, 8);
        assert_eq!(pt_p1, 3);
        assert_eq!(pt_merc, 7);
        assert_eq!(pt_other, 0);
    }

    #[test]
    fn ai_summons_sees_hireling_registered_only_in_hireling_ai_ids() {
        let mut fx = Fx::new();
        let a = fx.a;
        let owner = fx.spawn(UnitType::Player, 0, a, 10, 10);
        let merc = fx.spawn(UnitType::Monster, 0, a, 11, 10);
        let other = fx.spawn(UnitType::Monster, 0, a, 12, 10);
        fx.sim.hooks().hireling_ai.ids.insert(merc, (owner, 1));
        assert!(fx.sim.hooks().pet_lists.is_empty());

        let (pets, count, pt_merc, pt_other) = fx.sim.with(&mut fx.game, |g, v| {
            (
                AiSummons::pets(v, g, owner),
                AiSummons::pet_count(v, owner),
                AiSummons::pet_type_of(v, g, owner, merc),
                AiSummons::pet_type_of(v, g, owner, other),
            )
        });
        assert_eq!(pets, vec![merc]);
        assert_eq!(count, 1);
        assert_eq!(pt_merc, 7);
        assert_eq!(pt_other, 0);
    }

    #[test]
    fn f2b_last_placed_point_set_on_place_and_cleared_on_cooldown() {
        let mut fx = Fx::new();
        fx.sim.hooks().enable_paths().unwrap();
        let a = fx.a;
        let player = fx.spawn(UnitType::Player, 0, a, 10, 10);
        let placed = fx.sim.with(&mut fx.game, |g, v| {
            crate::wiring::path::place::place_unit(
                crate::wiring::path::PathCtx::of(v, g),
                player,
                Some(a),
                14,
                12,
                false,
                false,
            )
        });
        assert!(placed);
        let pt = fx
            .sim
            .with(&mut fx.game, |_, v| AiSummons::last_placed_point(v, player));
        assert_eq!(pt, (14, 12));
        for _ in 0..60 {
            fx.tick();
        }
        let after = fx
            .sim
            .with(&mut fx.game, |_, v| AiSummons::last_placed_point(v, player));
        assert_eq!(after, (0, 0), "cooldown_end must clear last_placed_point");
    }

    #[test]
    fn f2b_make_right_skill_triggers_monster_right_aura() {
        use crate::wiring::action::{ActionHooks, ActionSim, Pending};
        use std::sync::Arc;
        #[derive(Default)]
        struct AuraLog {
            calls: Vec<(crate::units::UnitId, i32, i32)>,
        }
        impl Pending for AuraLog {
            fn monster_right_aura(
                h: &mut ActionHooks<Self>,
                _sim: &mut crate::units::hooks::Sim<'_>,
                unit: crate::units::UnitId,
                skill: i32,
                level: i32,
            ) {
                h.x.calls.push((unit, skill, level));
            }
        }
        let fx = Fx::new();
        let mut tables = (*fx.sim.sys.hooks.tables).clone();
        let mut aura_row: d2_data::tables::Skills = crate::skills::fake::blank();
        aura_row.aura = true;
        tables
            .skills
            .skills
            .resize_with(105, crate::skills::fake::blank);
        tables.skills.skills[104] = aura_row;
        let hooks = ActionHooks::new(
            Arc::new(tables),
            fx.sim.sys.hooks.drlg,
            crate::rng::Seed::init_low(1),
            AuraLog::default(),
        );
        let mut sim = ActionSim::new(crate::stats::tests::data(), fx.sim.sys.data.clone(), hooks);
        let mut game = fx.game;
        let merc = sim
            .with(&mut game, |g, v| {
                v.allocate(
                    g,
                    &crate::units::lifecycle::AllocRequest {
                        ty: UnitType::Monster,
                        class: 0,
                        room: Some(fx.a),
                        add: true,
                        fixed_guid: None,
                        mode: 1,
                        allied: true,
                    },
                    10,
                    10,
                )
            })
            .unwrap();
        sim.with(&mut game, |g, v| {
            crate::monsters::ai::AiActs::assign_skill(v, g, merc, 104, 7);
            AiSummons::make_right_skill(v, g, merc, 104);
        });
        assert_eq!(sim.hooks().x.calls, vec![(merc, 104, 7)]);
    }

    #[test]
    fn f2b_attack_rating_and_mastery_tohit() {
        use crate::stats::ids::{DEXTERITY, TOHIT};
        use std::sync::Arc;
        const PASSIVE_MASTERY_MELEE_TH: u16 = 342;
        let mut fx = Fx::new();
        let mut tables = (*fx.sim.hooks().tables).clone();
        let mut cs: d2_data::tables::Charstats = crate::skills::fake::blank();
        cs.tohitfactor = 15;
        tables.combat.charstats = vec![cs];
        fx.sim.hooks().tables = Arc::new(tables);
        let a = fx.a;
        let player = fx.spawn(UnitType::Player, 0, a, 10, 10);
        let claw = fx.spawn(UnitType::Item, 0, a, 10, 10);
        fx.stats(player, &[(TOHIT, 120), (DEXTERITY, 27)]);
        fx.sim.with(&mut fx.game, |_, v| {
            let root = v.stats.unit_list(player).unwrap();
            v.stats
                .set(v.h, root, PASSIVE_MASTERY_MELEE_TH, 45, 67, Some(player));
            v.stats
                .set(v.h, root, PASSIVE_MASTERY_MELEE_TH, 80, 99, Some(player));
        });
        fx.sim.hooks().x.weapons.insert(player, claw);
        fx.sim.hooks().x.item_types.insert(claw, 67);

        let (ar, mth) = fx.sim.with(&mut fx.game, |_, v| {
            (
                AiSummons::attack_rating(v, player),
                AiSummons::mastery_tohit(v, player),
            )
        });
        assert_eq!(ar, 235);
        assert_eq!(mth, Some(45));
    }

    #[test]
    fn f2b_shadow_states_and_type_flags() {
        use crate::monsters::init::MonsterData;
        use crate::skills::use_::bodies::BodyTables;
        use crate::stats::{StatLists, StateTable};
        use crate::wiring::action::MonsterWorld;
        use std::sync::Arc;
        struct FlagWorld(crate::units::UnitId, MonsterData);
        impl<X> MonsterWorld<X> for FlagWorld {
            fn type_init(
                &mut self,
                _: &mut crate::units::hooks::Sim<'_>,
                _: &mut crate::wiring::action::ActionHooks<X>,
                _: crate::units::UnitId,
            ) {
            }
            fn umods(
                &mut self,
                _: &mut crate::units::hooks::Sim<'_>,
                _: &mut crate::wiring::action::ActionHooks<X>,
                _: crate::units::UnitId,
                _: Option<crate::units::UnitId>,
                _: u8,
            ) {
            }
            fn assign_umod(
                &mut self,
                _: &mut crate::units::hooks::Sim<'_>,
                _: &mut crate::wiring::action::ActionHooks<X>,
                _: crate::units::UnitId,
                _: u8,
            ) {
            }
            fn forget(&mut self, _: crate::units::UnitId) {}
            fn monster(&self, u: crate::units::UnitId) -> Option<&MonsterData> {
                (u == self.0).then_some(&self.1)
            }
            fn into_any(self: Box<Self>) -> Box<dyn std::any::Any> {
                self
            }
        }
        let mut fx = Fx::new();
        let mut data = (*crate::stats::tests::data()).clone();
        data.states = StateTable::synthetic(185, &[(154, 4)]);
        fx.sim.sys.stats = StatLists::new(Arc::new(data));
        let mut groups = vec![0i32; 185];
        groups[157] = 5;
        groups[159] = 5;
        fx.sim.hooks().bodies = Some(Arc::new(BodyTables {
            state_group: groups,
            ..BodyTables::default()
        }));
        let a = fx.a;
        let shadow = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let uniq = fx.spawn(UnitType::Monster, 0, a, 12, 10);
        let md = MonsterData {
            type_flags: 0x08,
            ..MonsterData::default()
        };
        fx.sim.hooks().monster_world = Some(Box::new(FlagWorld(uniq, md)));

        fx.sim.with(&mut fx.game, |_, v| {
            let l = v.create_state_list(shadow, 154, None, 0).unwrap();
            v.stats.set(v.h, l, 318, 2, 0, Some(shadow));
            v.set_state(shadow, 154, true);
            v.set_state(shadow, 157, true);
        });

        let (pgsv, charges, grp_other, grp_same, flags) = fx.sim.with(&mut fx.game, |_, v| {
            (
                AiSummons::has_pgsv_state(v, shadow),
                AiSummons::state_stat(v, shadow, 154, 318),
                AiSummons::state_group_active(v, shadow, 159),
                AiSummons::state_group_active(v, shadow, 157),
                AiSummons::monster_type_flags(v, uniq),
            )
        });
        assert!(pgsv, "state 154 with flag bit 4 must report has_pgsv_state");
        assert_eq!(charges, Some(2));
        assert!(
            grp_other,
            "state 157 active must conflict with group-5 state 159"
        );
        assert!(!grp_same, "state 157 must not conflict with itself");
        assert_eq!(flags, 0x08);
    }

    #[test]
    fn f2b_set_hand_skill_and_ranged_both() {
        use crate::monsters::ai::AiActs;
        use std::sync::Arc;
        let mut fx = Fx::new();
        let mut tables = (*fx.sim.hooks().tables).clone();
        tables
            .skills
            .skills
            .resize_with(10, crate::skills::fake::blank);
        tables.combat.monstats2[0].basew = *b"bow ";
        fx.sim.hooks().tables = Arc::new(tables);
        let a = fx.a;
        let m = fx.spawn(UnitType::Monster, 0, a, 10, 10);
        let (left, right, ranged) = fx.sim.with(&mut fx.game, |g, v| {
            AiActs::assign_skill(v, g, m, 0, 1);
            AiActs::assign_skill(v, g, m, 5, 3);
            AiSummons::set_hand_skill(v, m, 5, false);
            AiSummons::set_hand_skill(v, m, 0, true);
            (
                AiActs::hand_skill(v, m, false),
                AiActs::hand_skill(v, m, true),
                AiSummons::ranged_both(v, m),
            )
        });
        assert_eq!(left, Some((5, 3)));
        assert_eq!(right, Some((0, 1)));
        assert!(ranged, "monster with basew 'bow ' must report ranged_both");
    }
}
