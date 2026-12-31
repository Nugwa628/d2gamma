//! [`ActionPlayer`]: the [`PlayerWorld`] of a game wired on
//! `d2_sim::wiring::action::ActionSim`. The unit records (mode, flags),
//! the unit lists (GUID lookup, rooms, update queue), the stat lists
//! (stats, maxima, states), the timer queue, the tables (skills,
//! monstats), the AI store (commands), the DRLG (current level) and the
//! path provider (warp, mode request) answer directly; every call with
//! no `d2-sim` implementation yet goes to the wiring's `Pending` value
//! (its player-handler block, and its sound, skill-list, busy and warp
//! calls). It is the provider the server's player handlers
//! ([`super::run`]) run on.

use d2_sim::game::Game;
use d2_sim::skills::SkillEntry;
use d2_sim::units::hooks::Sim;
use d2_sim::units::{UnitId, UnitType};
use d2_sim::wiring::action::{Pending, View};

use super::{HostFacts, Outcome, PlayerWorld, Run};
use crate::adapters::handlers::world::ActionEvents;

/// The action wiring's game state as a [`PlayerWorld`], for one call.
pub struct ActionPlayer<'a, 'v, X> {
    pub game: &'a mut Game,
    pub v: &'a mut View<'v, X>,
    /// What the host answered beside the action wiring.
    pub facts: HostFacts,
    players_x: Option<i32>,
    passives_refreshed: bool,
}

/// Runs the handler of `r` on the action wiring of `events`.
pub fn run<D: ActionEvents>(
    game: &mut Game,
    events: &mut D,
    r: &Run<'_>,
    facts: HostFacts,
) -> Outcome {
    let mut set_px = None;
    let out = events.action().with(game, |g, v| {
        let mut w = ActionPlayer {
            game: g,
            v,
            facts,
            players_x: None,
            passives_refreshed: false,
        };
        let out = super::run(&mut w, r);
        set_px = w.players_x;
        out
    });
    if let Some(n) = set_px {
        events.set_players_x(n);
    }
    out
}

impl<X: Pending> ActionPlayer<'_, '_, X> {
    fn sim(&mut self) -> (Sim<'_>, &mut d2_sim::wiring::action::ActionHooks<X>) {
        let v = &mut *self.v;
        (
            Sim {
                game: &mut *self.game,
                units: &mut *v.units,
                stats: &mut *v.stats,
                data: v.data,
            },
            &mut *v.h,
        )
    }
}

impl<X: Pending> PlayerWorld for ActionPlayer<'_, '_, X> {
    fn frame(&self) -> i32 {
        self.game.frame
    }
    fn tick_rate(&self) -> d2_sim::tick::TickRate {
        self.game.tick_rate
    }
    /// `UnitData::expansion`, the creation field's home.
    fn expansion(&self) -> bool {
        self.v.data.expansion
    }
    /// `ActionHooks::ai_info`, the creation field's home.
    fn difficulty(&self) -> u8 {
        self.v.h.ai_info.difficulty
    }
    fn mode(&self, u: UnitId) -> u32 {
        self.v.units.get(u).map_or(0, |r| r.mode)
    }
    fn set_mode(&mut self, u: UnitId, mode: u32) {
        let r = {
            let (mut sim, h) = self.sim();
            d2_sim::units::mode_set::set_mode_only(&mut sim, h, u, mode)
        };
        if let Err(e) = r {
            self.v.unit_error(e);
        }
    }
    fn flags(&self, u: UnitId) -> u32 {
        self.v.units.get(u).map_or(0, |r| r.flags)
    }
    fn or_flags(&mut self, u: UnitId, bits: u32) {
        if let Some(r) = self.v.units.get_mut(u) {
            r.flags |= bits;
        }
    }
    fn or_flags_ex(&mut self, u: UnitId, bits: u32) {
        if let Some(r) = self.v.units.get_mut(u) {
            r.flags2 |= bits;
        }
    }
    fn stat(&self, u: UnitId, stat: u16) -> i32 {
        self.v.stat(u, stat)
    }
    fn set_state(&mut self, u: UnitId, state: u16, on: bool) {
        self.v.set_state(u, state, on);
        self.queue_update(u);
    }
    fn queue_update(&mut self, u: UnitId) {
        if let Err(e) = self.game.lists.queue_update(u) {
            self.v
                .unit_error(d2_sim::units::modes::UnitError::Game(e.into()));
        }
    }
    fn schedule_event(&mut self, u: UnitId, event: u32, expire: i32) {
        if let Err(e) = self.game.schedule_event(u, event, expire, None, 0, 0) {
            self.v.unit_error(d2_sim::units::modes::UnitError::Game(e));
        }
    }
    /// `Pending::play_sound` (the sound system is not implemented yet).
    fn sound(&mut self, u: UnitId, sound: u32, to: Option<UnitId>) {
        self.v.h.x.play_sound(self.game, u, sound, to);
    }
    fn find_unit(&self, ty: UnitType, guid: u32) -> Option<UnitId> {
        self.game.lists.find_unit(ty, guid)
    }
    /// The unit's room's adjacency list (`RoomEntry::adjacent`, the room
    /// itself included) holds the player's room.
    fn room_in_list_of(&self, player: UnitId, unit: UnitId) -> bool {
        let l = &self.game.lists;
        let (Some(pr), Some(ur)) = (
            l.unit(player).and_then(|e| e.room()),
            l.unit(unit).and_then(|e| e.room()),
        ) else {
            return false;
        };
        l.room(ur).is_some_and(|r| r.adjacent.contains(&pr))
    }
    fn is_dead(&self, u: UnitId) -> bool {
        self.v.units.is_dead(u)
    }
    /// `Pending::used_skill`.
    fn has_used_skill(&self, u: UnitId) -> bool {
        self.v.h.x.used_skill(u).is_some()
    }
    fn skill_count(&self) -> u32 {
        self.v.h.tables.skills.skills.len() as u32
    }
    /// An entry of the unit's skill list (`ActionHooks::skill_list_of`:
    /// the wired list, else `Pending::skill_list`) with the skill and
    /// owner GUID `item`.
    fn has_skill(&self, u: UnitId, skill: i32, item: u32) -> bool {
        self.v
            .h
            .skill_list_of(u)
            .iter()
            .any(|e| e.skill == skill && e.owner_guid == item as i32)
    }
    fn monstats_count(&self) -> u32 {
        self.v.h.tables.combat.monstats.len() as u32
    }
    fn overhead_text_test(&self, text: &[u8]) -> bool {
        self.v.h.x.overhead_text_test(text)
    }
    /// `View::replace_overhead`: the unit's overhead timeout frame
    /// (`UnitRecord::hover`, read by event 6) and the record the overhead
    /// 0x26 sends.
    fn replace_overhead(&mut self, u: UnitId, text: &[u8], byte8: u8, end: i32) {
        self.v.replace_overhead(u, text, byte8, end);
    }
    fn highlight_door(&mut self, player: UnitId, guid: u32) {
        self.v.h.x.highlight_door(self.game, player, guid);
    }
    fn send(&mut self, to: UnitId, bytes: &[u8]) {
        self.v.h.x.send(to, bytes);
    }
    fn relation(&self, a: UnitId, b: UnitId, flag: u32) -> bool {
        self.v.h.x.player_relation(a, b, flag)
    }
    fn chat_command(&mut self, p: UnitId, text: &[u8]) -> bool {
        if self.v.h.rules.events().is_some() {
            let mut cv = self.v.combat(self.game);
            if d2_sim::wiring::action::mod_events::fire(&mut cv, |e, h| e.chat_command(h, p, text))
                .unwrap_or(false)
            {
                return true;
            }
        }
        let trimmed = text.trim_ascii_start();
        if trimmed.len() >= 8
            && trimmed[..8].eq_ignore_ascii_case(b"/players")
            && !trimmed.get(8).is_some_and(u8::is_ascii_alphabetic)
        {
            let rest = trimmed[8..].trim_ascii_start();
            let digits = rest
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .fold(0i32, |acc, &b| {
                    acc.saturating_mul(10).saturating_add(i32::from(b - b'0'))
                });
            let n = digits.clamp(1, 8);
            self.players_x = Some(n);
            if let Some(d) = self.v.h.object_drops.as_mut() {
                d.set_players(n);
            }
            let reply = format!("players set to {n}");
            self.send(p, &super::chat_line(4, 0, 0, b"", reply.as_bytes()));
            return true;
        }
        false
    }
    /// The interact info on the unit record, then the player list (type 0).
    fn interacting_player(&self, u: UnitId) -> Option<UnitId> {
        match self.v.units.get(u)?.interact.get()? {
            (0, guid) => self.game.lists.find_unit(UnitType::Player, guid),
            _ => None,
        }
    }
    fn hardcore(&self, player: UnitId) -> bool {
        self.v.h.x.client_hardcore(player)
    }
    fn drop_client(&mut self, player: UnitId, reason: u32) {
        self.v.h.x.drop_client(player, reason);
    }
    fn skill_entries(&self, u: UnitId) -> Vec<SkillEntry> {
        self.v.h.skill_list_of(u)
    }
    fn passive_state(&self, skill: i32) -> i32 {
        usize::try_from(skill)
            .ok()
            .and_then(|i| self.v.h.tables.skills.skills.get(i))
            .map_or(-1, |r| i32::from(r.passivestate as i16))
    }
    fn passive_state_apply(&mut self, u: UnitId, _e: &SkillEntry) {
        if !self.passives_refreshed {
            self.passives_refreshed = true;
            let (mut sim, h) = self.sim();
            X::passive_refresh_all(h, &mut sim, u);
        }
    }
    fn stat_max(&self, u: UnitId, stat: u16) -> i32 {
        let s = &self.v.stats;
        match stat {
            super::STAT_LIFE => s.max_life(u),
            super::STAT_MANA => s.max_mana(u),
            super::STAT_STAMINA => s.max_stamina(u),
            _ => 0,
        }
    }
    /// The set on the stat lists, then `Pending::stat_sent`.
    fn set_stat_send(&mut self, u: UnitId, stat: u16, value: i32) {
        self.v.set_base(u, stat, value);
        self.v.h.x.stat_sent(u, stat, value as u32);
    }
    /// The DRLG level of the unit's room (`ActionHooks::drlg`).
    fn resurrect_town(&self, level: u32) -> u32 {
        self.v
            .h
            .rules
            .act_town(self.v.h.rules.act_of_level(level))
            .unwrap_or(0)
    }
    fn current_level(&self, u: UnitId) -> u32 {
        self.game
            .lists
            .unit(u)
            .and_then(|e| e.room())
            .and_then(|r| self.v.h.drlg.level_id(self.game, r))
            .unwrap_or(0)
    }
    /// As the waypoints' warp (`ActionSim`'s waypoint view): with the
    /// path provider the same-act warp; an act change, or no provider,
    /// goes to `Pending::warp`.
    fn warp(&mut self, player: UnitId, level: u32, arg: u32) {
        if self.v.h.paths.is_some() {
            let c = d2_sim::wiring::path::PathCtx::of(self.v, self.game);
            if d2_sim::wiring::path::place::level_warp(c, player, level, arg).is_some() {
                return;
            }
        }
        self.v.h.x.warp(self.game, player, level, arg as u8);
    }
    /// The path provider's mode request.
    ///
    /// Without the path provider no mode request runs (none is wired
    /// outside it; a D2Gamma wiring choice).
    fn start_mode_skip_gate(&mut self, player: UnitId, mode: u32) {
        if self.v.h.paths.is_some() {
            d2_sim::wiring::path::walk::request_skip_gate(self.v, self.game, player, mode, 0, 0);
        }
    }
    fn reselect_hand_skills(&mut self, player: UnitId) {
        if let Some(list) = self.v.h.skill_lists.get(&player) {
            let left = list.left.and_then(|i| list.view().get(i).copied());
            let right = list.right.and_then(|i| list.view().get(i).copied());
            let guid = self.v.units.get(player).map_or(0, |r| r.guid);
            if self.v.stats.has_state(player, 85) {
                self.v.set_state(player, 85, false);
            }
            for (hand, entry) in [(1u8, left), (0u8, right)] {
                if let Some(e) = entry.filter(|e| e.skill != 2) {
                    let msg = d2_sim::units::messages::set_skill(
                        0,
                        guid,
                        hand,
                        e.skill as u16,
                        e.owner_guid as u32,
                    );
                    self.send(player, &msg);
                }
            }
            let (mut sim, h) = self.sim();
            X::right_aura_select(h, &mut sim, player);
            let _ = self.game.lists.queue_update(player);
        } else {
            self.v.h.x.reselect_hand_skills(self.game, player);
        }
    }
    fn mod_resurrected(&mut self, player: UnitId) {
        let (mut sim, h) = self.sim();
        X::mod_resurrected(h, &mut sim, player);
    }
    /// The interact info on the player's unit record
    /// (active), then `Pending::inventory_busy`.
    fn busy(&self, player: UnitId) -> bool {
        self.v.units.get(player).is_some_and(|r| r.interact.active)
            || self.v.h.x.inventory_busy(player)
    }
    fn trading(&self, player: UnitId) -> bool {
        self.v.h.x.player_trading(player)
    }
    fn staff_in_orifice(
        &mut self,
        player: UnitId,
        object: u32,
        item: u32,
        action: u16,
    ) -> Option<u32> {
        self.v
            .h
            .x
            .staff_in_orifice(self.game, player, object, item, action)
    }
    /// The host's hireling list when it has one, else
    /// `Pending::player_hireling`.
    fn hireling(&self, player: UnitId) -> Option<UnitId> {
        match self.facts.hireling {
            Some(h) => h,
            None => self.v.h.x.player_hireling(player),
        }
    }
    /// On the AI store's control record (`AiControl::commands`): all
    /// freed, then the one command current. A monster without a control
    /// record (or the store lent out) is left alone.
    fn replace_ai_commands(&mut self, monster: UnitId, command: [i32; 5]) {
        let Some(c) = self.v.h.ai.as_mut().and_then(|s| s.control_mut(monster)) else {
            return;
        };
        c.commands.clear();
        c.commands
            .push(d2_sim::monsters::ai::AiCommand { params: command });
        c.cur = 0;
    }
    /// `Pending::object_player_busy` (the player data's busy byte set).
    fn busy_flag(&self, player: UnitId) -> bool {
        self.v.h.x.object_player_busy(player)
    }
    fn clear_busy_flag(&mut self, player: UnitId) {
        self.v.h.x.clear_player_busy(player);
    }
    fn clear_npc_intro(&mut self, player: UnitId, difficulty: u8, class: u16) {
        self.v.h.x.clear_npc_intro(player, difficulty, class);
    }
    fn weapon_switch(&mut self, player: UnitId) -> Option<(u32, bool)> {
        self.v.h.x.weapon_switch(self.game, player)
    }
}

#[cfg(test)]
mod resurrect_tests {
    use std::sync::Arc;

    use d2_data::tables::{Record, Skills};
    use d2_sim::bench_fixtures::combat::ActionFx;
    use d2_sim::skills::list::{ListEntry, SkillList, NATIVE};
    use d2_sim::skills::use_::bodies::{BodyStat, BodyTables};
    use d2_sim::tick::events::event;
    use d2_sim::units::lifecycle::AllocRequest;
    use d2_sim::wiring::action::{ActionHooks, ActionSim};

    use super::*;
    use crate::local_seams::LocalSeams;

    #[test]
    fn resurrect_restores_passives_and_right_aura() {
        let fx = ActionFx::new();
        let mut s_passive = Skills::decode(&vec![0u8; Skills::SIZE]);
        s_passive.passivestate = 50;
        s_passive.passivestat1 = 31;
        s_passive.passivecalc1 = 0;
        s_passive.passivestat2 = 0xFFFF;
        s_passive.passivestat3 = 0xFFFF;
        s_passive.passivestat4 = 0xFFFF;
        s_passive.passivestat5 = 0xFFFF;
        s_passive.passiveitype = 0xFFFF;
        s_passive.aurastate = 0xFFFF;
        let mut s_aura = Skills::decode(&vec![0u8; Skills::SIZE]);
        s_aura.aura = true;
        s_aura.aurastate = 33;
        s_aura.passivestate = 0xFFFF;
        s_aura.passivestat1 = 0xFFFF;
        s_aura.passivestat2 = 0xFFFF;
        s_aura.passivestat3 = 0xFFFF;
        s_aura.passivestat4 = 0xFFFF;
        s_aura.passivestat5 = 0xFFFF;
        let mut tables = (*fx.sim.sys.hooks.tables).clone();
        tables.skills.skills = vec![
            Skills::decode(&vec![0u8; Skills::SIZE]),
            s_passive,
            Skills::decode(&vec![0u8; Skills::SIZE]),
            s_aura,
        ];
        tables.skills.skills_code = vec![0x07, 50, 0x00];
        let mut hooks = ActionHooks::new(
            Arc::new(tables),
            fx.sim.sys.hooks.drlg,
            fx.sim.sys.hooks.game_seed,
            LocalSeams::default(),
        );
        hooks.bodies = Some(Arc::new(BodyTables {
            stats: vec![BodyStat::default(); 359],
            state_group: vec![0; 200],
            state_aura: vec![false; 200],
            ..BodyTables::default()
        }));
        let mut stat_data = (*fx.sim.sys.stats.data()).clone();
        let states_bin = d2_data::bin::BinTable {
            name: "states".into(),
            source: "synthetic".into(),
            count: 200,
            record_size: d2_data::tables::States::SIZE,
            records: vec![0u8; 200 * d2_data::tables::States::SIZE],
        };
        let words = 200usize.div_ceil(32);
        stat_data.states = d2_sim::stats::StateTable::new(
            &states_bin,
            &d2_data::fixup::maps::StateMaps {
                words,
                bitsets: vec![0; 40 * words],
                ..d2_data::fixup::maps::StateMaps::default()
            },
        )
        .expect("states");
        let mut sim = ActionSim::new(Arc::new(stat_data), fx.sim.sys.data, hooks);
        let mut game = fx.game;
        let req = AllocRequest {
            ty: UnitType::Player,
            class: 3,
            room: None,
            add: false,
            fixed_guid: None,
            mode: super::super::MODE_DEAD,
            allied: true,
        };
        let p = sim
            .with(&mut game, |g, v| v.allocate_unadded(g, &req))
            .expect("player");
        sim.sys.units.get_mut(p).unwrap().mode = super::super::MODE_DEAD;
        let list = SkillList {
            entries: vec![
                ListEntry {
                    skill: 1,
                    base: 1,
                    owner: NATIVE,
                    ..ListEntry::default()
                },
                ListEntry {
                    skill: 3,
                    base: 1,
                    owner: NATIVE,
                    ..ListEntry::default()
                },
            ],
            left: Some(0),
            right: Some(1),
            ..SkillList::default()
        };
        sim.sys.hooks.skill_lists.insert(p, list);

        assert!(!sim.sys.stats.has_state(p, 50));
        assert_eq!(sim.sys.stats.unit_total(p, 31, 0), 0);
        assert!(!sim.sys.stats.has_state(p, 33));

        sim.with(&mut game, |g, v| {
            let mut w = ActionPlayer {
                game: g,
                v,
                facts: HostFacts::default(),
                players_x: None,
                passives_refreshed: false,
            };
            assert_eq!(super::super::resurrect(&mut w, p), 0);
        });

        assert!(sim.sys.stats.has_state(p, 50), "passive state restored");
        assert_eq!(
            sim.sys.stats.unit_total(p, 31, 0),
            50,
            "passive stat list rebuilt"
        );
        assert!(sim.sys.stats.has_state(p, 33), "right aura state restored");
        let has_periodic = game
            .timers
            .unit_timers(p)
            .into_iter()
            .filter_map(|id| game.timers.event(id))
            .any(|(ev, _, _)| ev == event::PERIODIC_SKILLS);
        assert!(has_periodic, "right aura periodic timer scheduled");
        let sent_0x23 = sim
            .sys
            .hooks
            .x
            .sent
            .iter()
            .filter(|(to, b)| *to == p && b.first() == Some(&0x23))
            .count();
        assert_eq!(sent_0x23, 2, "left and right skills reselected via 0x23");
    }
}
