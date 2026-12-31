//! [`NpcWorld`] on the real providers: unit records (GUID, class, mode,
//! act, flags), the unit lists (GUID lookup), the stat lists (stats,
//! maxima, states, state lists), the timer queue (the AI think), the item
//! data of the economy wiring (page, flags, sockets, seeds) and the game's
//! [`crate::world::quests::QuestControl`] (text list, flag messages, chat
//! end, Act I hooks, act completion). Everything else is [`NpcRest`].

use super::{Desk, PlayerQuestsRef};
use crate::items::create;
use crate::rng::Seed;
use crate::tick::events::event;
use crate::units::lifecycle::{ActTail, LifecycleHooks};
use crate::units::{UnitId, UnitType};
use crate::wiring::economy::QuestRest;
use crate::world::npc::{
    ImbueMods, InteractionList, InvEntry, ItemFacts, MercInit, NpcWorld, UNIT_MONSTER,
};
use crate::world::quests::{self, act1, QuestFlags, TextList};

/// State flag bit `curable` (`tables/data/fields.tsv`: states column 14,
/// bit 12).
pub const STATE_CURABLE: usize = 12;
/// State 54 (`uninterruptable`), checked before a think is scheduled.
const STATE_UNINTERRUPTABLE: u32 = 54;

/// The NPC calls with no provider yet, each left to the host.
pub trait NpcRest: super::HirelingRest {
    /// The item format of the game (game creation; not in `GameFields`).
    fn item_format(&self) -> u16;
    // ---- positions and paths (movement)
    fn distance(&self, a: UnitId, b: UnitId) -> i32;
    fn axis_check(&self, player: UnitId, npc: UnitId) -> u32;
    fn unit_check(&self, player: UnitId, guid: u32) -> u32;
    fn clear_path(&mut self, unit: UnitId);
    fn approach(&mut self, player: UnitId, npc: UnitId);
    // ---- player data
    fn player_busy(&self, player: UnitId) -> u32;
    /// Whether the player may start an interaction with the NPC (open
    /// question: the rule is not written yet).
    fn start_allowed(&self, player: UnitId, npc: UnitId) -> bool;
    fn tristram_cain_busy(&self, player: UnitId, npc: UnitId) -> bool;
    fn pet(&self, player: UnitId, kind: u8, arg: u8) -> Option<UnitId>;
    fn pets(&self, player: UnitId) -> Vec<UnitId>;
    fn player_name(&self, player: UnitId) -> Vec<u8>;
    /// Stat reset and skill reset (see [`NpcWorld::reset_stats`]).
    fn reset_stats(&mut self, player: UnitId);
    fn reset_skills(&mut self, player: UnitId);
    fn act_change(&mut self, player: UnitId, level: u32, arg: u32);
    fn activate_waypoint(&mut self, player: UnitId, level: u32);
    // ---- monster data (open question)
    fn npc_ai_param(&mut self, npc: UnitId, param: u32);
    // ---- messages and sounds (transport; `send` and `attach_sound` are
    // the quests' [`QuestRest`] ones)
    fn respec_sound(&mut self, player: UnitId);
    /// Encodes the text list as a 34-byte message.
    fn encode_text_list(&self, list: &TextList) -> [u8; 34];
    // ---- Act V quest hooks
    fn socket_granted(&mut self, player: UnitId);
    fn personalize_granted(&mut self, player: UnitId);
    // ---- inventory and item functions (the inventory model)
    /// The player's items in inventory order with their places.
    fn inventory_entries(&self, player: UnitId) -> Vec<InvEntry>;
    /// A host whose inventory model is not the rest's hands the rest the
    /// player's entries before an NPC call (default: ignored).
    fn stage_inventory(&mut self, player: UnitId, entries: Vec<InvEntry>) {
        let _ = (player, entries);
    }
    /// The items the NPC call identified since the last take, for the
    /// host to apply on its inventory model (default: none).
    fn take_identified(&mut self) -> Vec<UnitId> {
        Vec::new()
    }
    fn identify(&mut self, item: UnitId);
    fn cursor_item(&self, player: UnitId) -> Option<UnitId>;
    fn item_facts(&self, item: UnitId) -> ItemFacts;
    fn put_back(&mut self, player: UnitId, item: UnitId);
    fn remove_cursor_item(&mut self, player: UnitId, item: UnitId) -> bool;
    fn duplicate(&mut self, player: UnitId, item: UnitId) -> Option<UnitId>;
    fn create_imbued(&mut self, player: UnitId, input: UnitId, mods: &ImbueMods) -> Option<UnitId>;
    fn item_refresh(&mut self, item: UnitId);
    fn personal_name(&self, item: UnitId) -> Vec<u8>;
    fn set_personal_name(&mut self, item: UnitId, name: &[u8]);
    fn place_or_drop(&mut self, player: UnitId, item: UnitId);
    // ---- mercenaries (monster creation; the mode set is
    // [`super::HirelingRest::set_mode`])
    fn spawn_mercenary(&mut self, near: UnitId, class: u32, mode: u8) -> Option<UnitId>;
}

impl<'a, H: LifecycleHooks, R: NpcRest + QuestRest + PlayerQuestsRef> Desk<'_, 'a, H, R> {
    fn is_monster(&self, unit: UnitId) -> bool {
        self.econ
            .game
            .lists
            .unit(unit)
            .is_some_and(|e| e.ty == UnitType::Monster)
    }

    fn record_mut(&mut self, unit: UnitId) -> Option<&mut crate::units::record::UnitRecord> {
        self.econ.units.get_mut(unit)
    }
}

impl<'a, H: LifecycleHooks, R: NpcRest + QuestRest + PlayerQuestsRef> NpcWorld
    for Desk<'_, 'a, H, R>
{
    fn item_format(&self) -> u16 {
        self.rest.item_format()
    }
    /// The game's rules, from the unit hooks.
    fn rules(&self) -> &crate::rules::Ruleset {
        self.econ.hooks.rules()
    }
    fn unit_query(&self) -> Option<&dyn crate::rules::UnitQuery> {
        Some(&*self.econ)
    }
    /// Whether the player's room is in a town.
    fn in_town(&self, player: UnitId) -> bool {
        self.econ
            .game
            .lists
            .unit(player)
            .and_then(|e| e.room())
            .is_some_and(|r| self.econ.hooks.town_room(self.econ.game, r))
    }

    // ---- units

    fn guid(&self, unit: UnitId) -> u32 {
        self.econ.units.get(unit).map_or(u32::MAX, |r| r.guid)
    }
    /// Looks the GUID up in the monster hash.
    fn monster_by_guid(&self, guid: u32) -> Option<UnitId> {
        self.econ.game.lists.find_unit(UnitType::Monster, guid)
    }
    /// TODO: the message's "unit with GUID" names no unit type; read as
    /// the monster hash (only a monster passes the next check; a GUID of
    /// another type answers 1 here, but would answer 3 if that lookup
    /// searched every type).
    fn unit_by_guid(&self, guid: u32) -> Option<(u8, UnitId)> {
        self.monster_by_guid(guid).map(|u| (UNIT_MONSTER, u))
    }
    fn monster_class(&self, unit: UnitId) -> Option<u16> {
        if !self.is_monster(unit) {
            return None;
        }
        self.econ.units.get(unit).map(|r| r.class as u16)
    }
    fn mode(&self, unit: UnitId) -> u8 {
        self.econ.units.get(unit).map_or(0, |r| r.mode as u8)
    }
    /// A monster's mode change on the unit rules
    /// ([`Desk::monster_mode`]), then the rest's part.
    fn set_mode(&mut self, unit: UnitId, mode: u8) {
        self.monster_mode(unit, mode);
        super::HirelingRest::set_mode(&mut *self.rest, unit, mode);
    }
    /// Clears `flag` in the unit record's flags.
    fn clear_unit_flag(&mut self, unit: UnitId, flag: u32) {
        if let Some(r) = self.record_mut(unit) {
            r.flags &= !flag;
        }
    }
    fn distance(&self, a: UnitId, b: UnitId) -> i32 {
        self.rest.distance(a, b)
    }
    fn axis_check(&self, player: UnitId, npc: UnitId) -> u32 {
        self.rest.axis_check(player, npc)
    }
    /// The units' act fields are equal.
    fn same_act(&self, player: UnitId, npc: UnitId) -> bool {
        let act = |u| self.econ.units.get(u).map(|r| r.act);
        act(player).is_some() && act(player) == act(npc)
    }
    fn unit_check(&self, player: UnitId, guid: u32) -> u32 {
        self.rest.unit_check(player, guid)
    }
    fn player_busy(&self, player: UnitId) -> u32 {
        self.rest.player_busy(player)
    }
    fn start_allowed(&self, player: UnitId, npc: UnitId) -> bool {
        self.rest.start_allowed(player, npc)
    }
    fn tristram_cain_busy(&self, player: UnitId, npc: UnitId) -> bool {
        self.rest.tristram_cain_busy(player, npc)
    }
    /// The game's path provider ([`crate::units::hooks::UnitHooks::stop_path_now`]),
    /// else the rest.
    fn clear_path(&mut self, unit: UnitId) {
        if !self.econ.hooks.stop_path_now(unit) {
            self.rest.clear_path(unit);
        }
    }
    /// The game's AI store ([`crate::units::hooks::UnitHooks::set_ai_param0`]),
    /// else the rest.
    fn npc_ai_param(&mut self, npc: UnitId, param: u32) {
        if !self.econ.hooks.set_ai_param0(npc, param as i32) {
            self.rest.npc_ai_param(npc, param);
        }
    }
    /// AI params 1 and 2 (C→S 0x59): the game's AI store; the rest keeps
    /// no AI params.
    fn npc_ai_point(&mut self, npc: UnitId, x: u32, y: u32) {
        self.econ.hooks.set_ai_param(npc, 1, x as i32);
        self.econ.hooks.set_ai_param(npc, 2, y as i32);
    }
    /// Cancels the NPC's type-2 events, then schedules one at the next
    /// frame, after the state-54 check (as the monster neutral start
    /// does).
    ///
    /// TODO: the think's arguments are not written; 0, 0 as every other
    /// AI-think schedule.
    fn reschedule_ai_think(&mut self, npc: UnitId) {
        let f = self.econ.game.frame;
        self.econ
            .game
            .timers
            .cancel_unit_events(npc, event::AI_THINK, None);
        if self.econ.stats.has_state(npc, STATE_UNINTERRUPTABLE) {
            let (mut sim, hooks) = self.econ.split();
            hooks.uninterruptable_check(&mut sim, npc);
        }
        let r = self.econ.game.schedule_event(
            npc,
            u32::from(event::AI_THINK),
            f.wrapping_add(1),
            None,
            0,
            0,
        );
        if let Err(e) = r {
            self.state
                .errors
                .push(super::InteractionError::Economy(e.into()));
        }
    }
    fn approach(&mut self, player: UnitId, npc: UnitId) {
        self.state.approaches.push((player, npc));
        self.rest.approach(player, npc);
    }
    fn interaction(&mut self, npc: UnitId) -> Option<&mut InteractionList> {
        self.state.lists.get_mut(&npc)
    }
    /// The player's interact unit, read from the player's unit record
    /// ([`crate::units::record::InteractInfo`]); no record → none.
    fn interact_unit(&self, player: UnitId) -> Option<(u8, u32)> {
        self.econ.units.get(player)?.interact.get()
    }
    /// Sets the interact unit (ignored while active).
    fn set_interact(&mut self, player: UnitId, unit_type: u8, guid: u32) {
        if let Some(r) = self.record_mut(player) {
            r.interact.set(unit_type, guid);
        }
    }
    /// Resets the interact unit.
    fn reset_interact(&mut self, player: UnitId) {
        if let Some(r) = self.record_mut(player) {
            r.interact.reset();
        }
    }
    /// Kind 7: the hireling list; other kinds are the rest's.
    fn pet(&self, player: UnitId, kind: u8, arg: u8) -> Option<UnitId> {
        if kind == crate::world::hirelings::PET_HIRELING {
            return self.hireling_pet(player, arg != 0);
        }
        self.rest.pet(player, kind, arg)
    }
    fn pets(&self, player: UnitId) -> Vec<UnitId> {
        let mut out = Vec::new();
        if let Some(merc) = self.hireling_pet(player, false) {
            out.push(merc);
        }
        for pet in self.econ.hooks.player_pets(self.econ.game, player) {
            if !out.contains(&pet) {
                out.push(pet);
            }
        }
        if out.is_empty() {
            return self.rest.pets(player);
        }
        out
    }

    // ---- stats and states

    fn stat(&self, unit: UnitId, stat: u16) -> u32 {
        self.econ.stats.unit_total(unit, stat, 0) as u32
    }
    fn base_stat(&self, unit: UnitId, stat: u16) -> u32 {
        self.econ.stats.unit_base(unit, stat, 0) as u32
    }
    fn set_stat(&mut self, unit: UnitId, stat: u16, value: u32) {
        self.econ
            .stats
            .unit_set(&mut *self.econ.hooks, unit, stat, value as i32, 0);
    }
    /// The stat set, then its message to the player's client at once
    /// (SetStat 0x1D / 0x1E / 0x1F by the value's size). Recorded:
    /// `a2-npc-fara-heal` frame 14, `1e 06 00 32` inside the 0x2F
    /// handling, before the client's 0x31.
    fn set_stat_send(&mut self, player: UnitId, stat: u16, value: u32) {
        NpcWorld::set_stat(self, player, stat, value);
        if let Some(m) = crate::wiring::action::vitals_sync::stat_message(stat, value as i32) {
            QuestRest::send(&mut *self.rest, player, &m);
        }
    }
    fn max_life(&self, unit: UnitId) -> u32 {
        self.econ.stats.max_life(unit) as u32
    }
    fn max_mana(&self, unit: UnitId) -> u32 {
        self.econ.stats.max_mana(unit) as u32
    }
    fn max_stamina(&self, unit: UnitId) -> u32 {
        self.econ.stats.max_stamina(unit) as u32
    }
    fn states_count(&self) -> u16 {
        self.econ.stats.data().states.count() as u16
    }
    fn has_state(&self, unit: UnitId, state: u16) -> bool {
        self.econ.stats.has_state(unit, u32::from(state))
    }
    /// The state's `curable` flag bit.
    fn curable(&self, state: u16) -> bool {
        self.econ
            .stats
            .data()
            .states
            .has_flag(u32::from(state), STATE_CURABLE)
    }
    /// Whether the unit has a stat list of `state`.
    fn has_state_list(&self, unit: UnitId, state: u16) -> bool {
        let s = &self.econ.stats;
        s.unit_list(unit)
            .and_then(|r| s.list_of_state(r, u32::from(state)))
            .is_some()
    }
    fn remove_state_list(&mut self, unit: UnitId, state: u16) {
        self.econ
            .stats
            .free_state_list(&mut *self.econ.hooks, unit, u32::from(state));
    }
    /// The unit's sound event, sent as S→C 0x2C by the client pass of the
    /// tick (`units::sound`). Recorded: `a2-npc-fara-heal` frame 15,
    /// `2c 01 0a000000 0a00`.
    fn attach_sound(&mut self, unit: UnitId, sound: u16) {
        // No target: the sound goes to every client.
        let _ = crate::units::sound::queue_sound(&mut *self.econ.game, unit, sound, None);
    }
    fn attach_sound_to(&mut self, unit: UnitId, sound: u16, target: UnitId) {
        let _ = crate::units::sound::queue_sound(&mut *self.econ.game, unit, sound, Some(target));
    }

    fn record_menu(&mut self, class: u32) {
        self.econ.game.coverage.hit("npc_menus_opened", || class);
    }

    fn send(&mut self, player: UnitId, msg: &[u8]) {
        QuestRest::send(&mut *self.rest, player, msg);
    }

    // ---- quests

    fn quest_flags(&self, player: UnitId) -> QuestFlags {
        let d = usize::from(self.econ.fields.difficulty);
        self.rest
            .quests_ref(player)
            .map(|q| q.flags[d])
            .unwrap_or_default()
    }
    fn quest_text_list(&mut self, player: UnitId, npc: UnitId) -> TextList {
        let mut list = TextList::new();
        // The chat's held-item tests read the host's inventory model; the
        // rest has no item list.
        let held = self
            .inv
            .as_deref()
            .map(|i| (i.cursor_item(player), i.items_of(player)));
        let (ctl, mut w) = self.quest_world();
        w.held = held;
        ctl.npc_activate(&mut w, player, npc, &mut list);
        list
    }
    fn encode_text_list(&self, list: &TextList) -> [u8; 34] {
        self.rest.encode_text_list(list)
    }
    fn send_game_quests(&mut self, player: UnitId) {
        let (ctl, mut w) = self.quest_world();
        ctl.send_game_flags(&mut w, player);
    }
    fn send_player_quests(&mut self, player: UnitId, unit_type: u8, guid: u32) {
        let (_, mut w) = self.quest_world();
        quests::send_player_flags(&mut w, player, unit_type, guid);
    }
    fn quest_chat_end(&mut self, player: UnitId, npc: UnitId) {
        if self.state.defer_chat_end {
            self.state.chat_ends.push((player, npc));
            return;
        }
        let (ctl, mut w) = self.quest_world();
        ctl.npc_deactivate(&mut w, player, npc);
    }
    fn respec_offer(&mut self, player: UnitId) {
        let (_, mut w) = self.quest_world();
        act1::respec_offer(&mut w, player);
    }
    fn respec_done(&mut self, player: UnitId) {
        let (ctl, mut w) = self.quest_world();
        act1::respec_done(ctl, &mut w, player);
    }
    fn imbue_granted(&mut self, player: UnitId) {
        let (ctl, mut w) = self.quest_world();
        act1::imbue_granted(ctl, &mut w, player);
    }
    fn socket_granted(&mut self, player: UnitId) {
        if self.rest.quests_ref(player).is_some() {
            let (ctl, mut w) = self.quest_world();
            quests::act5::q1::socket_reward(ctl, &mut w, player);
            return;
        }
        self.rest.socket_granted(player);
    }
    fn personalize_granted(&mut self, player: UnitId) {
        if self.rest.quests_ref(player).is_some() {
            let (_, mut w) = self.quest_world();
            quests::act5::q4::personalize_reward(&mut w, player);
            return;
        }
        self.rest.personalize_granted(player);
    }
    /// `QuestControl::act_completion` takes the NPC's class; `level` and
    /// `from` are not read on the quests side.
    fn act_completion(&mut self, player: UnitId, npc: UnitId, level: u32, from: u32) {
        if self.econ.hooks.hold_act_tail(ActTail::Completion {
            player,
            npc,
            level,
            from,
        }) {
            return;
        }
        let class = NpcWorld::monster_class(self, npc).unwrap_or(0);
        let r = {
            let (ctl, mut w) = self.quest_world();
            ctl.act_completion(&mut w, player, class)
        };
        if let Err(e) = r {
            self.state.errors.push(super::InteractionError::Quest(e));
        }
    }

    // ---- player

    fn reset_stats(&mut self, player: UnitId) {
        let e = &mut *self.econ;
        let mut sim = crate::units::hooks::Sim {
            game: &mut *e.game,
            units: &mut *e.units,
            stats: &mut *e.stats,
            data: e.data,
        };
        if e.hooks.reset_player_stats(&mut sim, player) {
            return;
        }
        self.rest.reset_stats(player);
    }
    fn reset_skills(&mut self, player: UnitId) {
        let e = &mut *self.econ;
        let mut sim = crate::units::hooks::Sim {
            game: &mut *e.game,
            units: &mut *e.units,
            stats: &mut *e.stats,
            data: e.data,
        };
        if e.hooks.mod_respec(&mut sim, player) || e.hooks.reset_player_skills(&mut sim, player) {
            return;
        }
        self.rest.reset_skills(player);
    }
    fn respec_sound(&mut self, player: UnitId) {
        let _ = crate::units::sound::queue_sound(&mut *self.econ.game, player, 2, Some(player));
    }
    fn player_name(&self, player: UnitId) -> Vec<u8> {
        self.rest.player_name(player)
    }
    fn data_act_travel(&mut self, player: UnitId, npc: u16, action: u32) -> bool {
        let Some(acts) = self.econ.hooks.rules().acts() else {
            return false;
        };
        let level = self
            .econ
            .game
            .lists
            .unit(player)
            .and_then(|u| u.room())
            .and_then(|r| self.econ.hooks.room_level(self.econ.game, r))
            .unwrap_or(0);
        let route = acts.travel(level, npc, action).cloned();
        if let Some(route) = route {
            self.act_change(player, route.to, route.tile);
            return true;
        }
        false
    }
    fn act_change(&mut self, player: UnitId, level: u32, arg: u32) {
        self.rest.act_change(player, level, arg);
        self.econ.hooks.request_act_change(player, level, arg);
    }
    fn activate_waypoint(&mut self, player: UnitId, level: u32) {
        if self
            .econ
            .hooks
            .hold_act_tail(ActTail::Waypoint { player, level })
        {
            return;
        }
        self.rest.activate_waypoint(player, level);
    }

    // ---- items

    fn inventory(&self, player: UnitId) -> Vec<InvEntry> {
        self.rest.inventory_entries(player)
    }
    fn identify(&mut self, item: UnitId) {
        self.rest.identify(item);
    }
    fn cursor_item(&self, player: UnitId) -> Option<UnitId> {
        match &self.inv {
            Some(v) => v.cursor_item(player),
            None => self.rest.cursor_item(player),
        }
    }
    fn item_facts(&self, item: UnitId) -> ItemFacts {
        match self.inv {
            Some(_) => self.facts_of(item).unwrap_or_default(),
            None => self.rest.item_facts(item),
        }
    }
    fn put_back(&mut self, player: UnitId, item: UnitId) {
        match self.inv.as_deref_mut() {
            Some(v) => {
                if !v.drop_cursor(&mut *self.econ, player, item) {
                    self.rest.put_back(player, item);
                }
            }
            None => self.rest.put_back(player, item),
        }
    }
    fn remove_cursor_item(&mut self, player: UnitId, item: UnitId) -> bool {
        match self.inv.as_deref_mut() {
            Some(v) => v.remove_cursor_item(&mut *self.econ, player, item),
            None => self.rest.remove_cursor_item(player, item),
        }
    }
    fn free_removed(&mut self, item: UnitId) {
        if let Some(v) = self.inv.as_deref_mut() {
            v.free_item(&mut *self.econ, item);
        }
    }
    fn duplicate(&mut self, player: UnitId, item: UnitId) -> Option<UnitId> {
        match self.inv.as_deref_mut() {
            Some(v) => v.duplicate(&mut *self.econ, item),
            None => self.rest.duplicate(player, item),
        }
    }
    fn create_imbued(&mut self, player: UnitId, input: UnitId, mods: &ImbueMods) -> Option<UnitId> {
        if self.inv.is_none() {
            return self.rest.create_imbued(player, input, mods);
        }
        // The input has left the cursor; its record is still in the item
        // store until the new item is made. It is freed after.
        let new = self.imbue_from(input, mods);
        if let Err(e) = self.econ.free_item(input) {
            self.state.errors.push(super::InteractionError::Economy(e));
        }
        new
    }
    /// Sets item flag 0x10 (identified) first, then the owner's refresh.
    /// The imbue's rare item, left unidentified by its quality routine,
    /// is sent identified (item flags 0x802010).
    fn item_refresh(&mut self, item: UnitId) {
        if let Some(i) = self.econ.items.get_mut(item) {
            i.flags |= 0x10;
        }
        self.rest.item_refresh(item);
    }
    /// Item data inventory page.
    fn set_item_page(&mut self, item: UnitId, page: u8) {
        if let Some(i) = self.econ.items.get_mut(item) {
            i.inv_page = page;
        }
    }
    /// Item data flags.
    fn set_item_flag(&mut self, item: UnitId, flag: u32) {
        if let Some(i) = self.econ.items.get_mut(item) {
            i.flags |= flag;
        }
    }
    fn personal_name(&self, item: UnitId) -> Vec<u8> {
        if let Some(i) = self.econ.items.get(item) {
            let len = i.name.iter().position(|&b| b == 0).unwrap_or(i.name.len());
            if len > 0 {
                return i.name[..len].to_vec();
            }
        }
        self.rest.personal_name(item)
    }
    fn set_personal_name(&mut self, item: UnitId, name: &[u8]) {
        if let Some(i) = self.econ.items.get_mut(item) {
            i.name = [0; 16];
            let n = name
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(name.len())
                .min(15);
            i.name[..n].copy_from_slice(&name[..n]);
            return;
        }
        self.rest.set_personal_name(item, name);
    }
    fn place_or_drop(&mut self, player: UnitId, item: UnitId) {
        match self.inv.as_deref_mut() {
            Some(v) => {
                if !v.place(&mut *self.econ, player, item)
                    && !v.drop_near(&mut *self.econ, player, item)
                {
                    self.rest.place_or_drop(player, item);
                }
            }
            None => self.rest.place_or_drop(player, item),
        }
    }
    /// The most sockets the item's record and level allow.
    fn max_sockets(&self, item: UnitId) -> u32 {
        let Some(i) = self.econ.items.get(item) else {
            return 0;
        };
        let mut probe = crate::items::Item::new(i.record, i.format, super::NoStats);
        probe.ilvl = i.ilvl;
        create::max_sockets(self.econ.tables, &probe) as u32
    }
    /// Adds `n` sockets to the assembled item.
    fn add_sockets(&mut self, item: UnitId, n: u32) {
        let r = self
            .econ
            .with_item(item, |s| create::socket_count(s.tables, s.item, n as i32));
        if let Err(e) = r {
            self.state.errors.push(super::InteractionError::Economy(e));
        }
    }
    /// The item's unit seed in its unit record.
    ///
    /// Panics when the unit has no record: the services ask only for the
    /// items they hold.
    fn item_seed(&mut self, item: UnitId) -> &mut Seed {
        &mut self
            .econ
            .units
            .get_mut(item)
            .expect("item unit record")
            .seed
    }

    // ---- mercenaries

    fn spawn_mercenary(&mut self, near: UnitId, class: u32, mode: u8) -> Option<UnitId> {
        self.spawn_mercenary_spread(near, class, mode, 4)
    }
    fn spawn_mercenary_spread(
        &mut self,
        near: UnitId,
        class: u32,
        mode: u8,
        spread: i32,
    ) -> Option<UnitId> {
        let mut sim = crate::units::hooks::Sim {
            game: &mut *self.econ.game,
            units: &mut *self.econ.units,
            stats: &mut *self.econ.stats,
            data: self.econ.data,
        };
        let seed = &mut self.econ.fields.seed;
        if let Some(u) = self
            .econ
            .hooks
            .spawn_near_spread(&mut sim, seed, near, class, mode, spread)
        {
            return Some(u);
        }
        // The rest knows only the hire's spread.
        if spread != 4 {
            return None;
        }
        self.rest.spawn_mercenary(near, class, mode)
    }
    /// Initialises a newly hired mercenary.
    fn init_mercenary(&mut self, player: UnitId, merc: UnitId, init: &MercInit) {
        self.hireling_init(player, merc, init);
    }
    /// Revives a dead mercenary.
    fn revive_mercenary(&mut self, player: UnitId, merc: UnitId) {
        self.hireling_revive(player, merc);
    }
}

#[cfg(test)]
mod respec_tests {
    use super::*;
    use crate::units::hooks::{Sim, UnitHooks};
    use crate::wiring::economy::Economy;
    use crate::wiring::interaction::tests::{Rest, World};

    #[derive(Default)]
    struct RespecHooks {
        skills: Vec<UnitId>,
        stats: Vec<UnitId>,
    }

    impl crate::stats::StatHost for RespecHooks {}
    impl UnitHooks for RespecHooks {}
    impl LifecycleHooks for RespecHooks {
        fn reset_player_skills(&mut self, _: &mut Sim<'_>, player: UnitId) -> bool {
            self.skills.push(player);
            true
        }
        fn reset_player_stats(&mut self, _: &mut Sim<'_>, player: UnitId) -> bool {
            self.stats.push(player);
            true
        }
    }

    #[test]
    fn desk_respec_routes_skills_stats_and_sound() {
        let mut w = World::new(false);
        let p = w.spawn(UnitType::Player, 4);
        let mut hooks = RespecHooks::default();
        let mut rest = Rest::default();
        {
            let mut econ = Economy {
                game: &mut w.game,
                units: &mut w.units,
                stats: &mut w.stats,
                data: &w.data,
                hooks: &mut hooks,
                fields: &mut w.fields,
                tables: &w.tables,
                items: &mut w.items,
            };
            let mut desk = Desk {
                econ: &mut econ,
                quests: &mut w.quests,
                vendor_tables: &w.vendor_tables,
                state: &mut w.state,
                rest: &mut rest,
                now: 0,
                inv: None,
            };
            desk.reset_skills(p);
            desk.reset_stats(p);
            desk.respec_sound(p);
        }
        assert_eq!(hooks.skills, [p]);
        assert_eq!(hooks.stats, [p]);
        assert_eq!(
            w.game.sounds.get(p),
            Some(crate::units::sound::SoundSlot {
                event: 2,
                target: Some(p),
            })
        );
        assert!(rest.log.is_empty());
    }

    struct PetHooks {
        pets: Vec<UnitId>,
    }

    impl crate::stats::StatHost for PetHooks {}
    impl UnitHooks for PetHooks {}
    impl LifecycleHooks for PetHooks {
        fn player_pets(&self, _: &crate::game::Game, _: UnitId) -> Vec<UnitId> {
            self.pets.clone()
        }
    }

    #[test]
    fn healer_heals_mercenary_and_summoned_pet() {
        use crate::wiring::interaction::tests::{msg, st, S_CURABLE};
        use crate::world::hirelings::PetNode;
        use crate::world::npc::class;

        let mut w = World::new(true);
        let p = w.spawn(UnitType::Player, 2);
        let npc = w.npc(class::AKARA);
        let merc = w.spawn(UnitType::Monster, 338);
        let pet = w.spawn(UnitType::Monster, 289);
        w.set(
            p,
            &[
                (st::MAXHP, 25600),
                (st::LIFE, 25600),
                (st::MAXMANA, 5120),
                (st::MANA, 5120),
                (st::MAXSTAMINA, 7680),
                (st::STAMINA, 7680),
            ],
        );
        for u in [merc, pet] {
            w.set(u, &[(st::MAXHP, 25600), (st::LIFE, 2560)]);
            let g = w.guid(u);
            for s in [2u16, S_CURABLE] {
                let l = w.stats.alloc(0, 0, 1, g);
                w.stats.set_state(l, u32::from(s));
                w.stats.attach(&mut w.hooks, u, l, true);
                w.stats.toggle_state(u, u32::from(s), true);
            }
        }
        let mguid = w.guid(merc);
        w.state.hirelings.list_mut(p).nodes.push(PetNode {
            dead: false,
            guid: mguid,
            seed: 1,
            name: 1,
            id: 1,
        });
        let mut hooks = PetHooks { pets: vec![pet] };
        let talk = msg(0x13, &[1, w.guid(npc)]);
        let open = msg(0x2F, &[1, w.guid(npc)]);
        {
            let mut econ = Economy {
                game: &mut w.game,
                units: &mut w.units,
                stats: &mut w.stats,
                data: &w.data,
                hooks: &mut hooks,
                fields: &mut w.fields,
                tables: &w.tables,
                items: &mut w.items,
            };
            let mut desk = Desk {
                econ: &mut econ,
                quests: &mut w.quests,
                vendor_tables: &w.vendor_tables,
                state: &mut w.state,
                rest: &mut w.rest,
                now: 0,
                inv: None,
            };
            assert_eq!(w.ctl.interact(&mut desk, p, &talk), Ok(Some(0)));
            assert_eq!(w.ctl.chat_open(&mut desk, p, &open), 0);
        }
        for u in [merc, pet] {
            assert_eq!(w.stat(u, st::LIFE), w.stats.max_life(u));
            let r = w.stats.unit_list(u).unwrap();
            assert!(w.stats.list_of_state(r, 2).is_none());
            assert!(w.stats.list_of_state(r, u32::from(S_CURABLE)).is_none());
        }
    }
}

#[cfg(test)]
mod service_tests {
    use super::*;
    use crate::items::bitstream::Isc;
    use crate::items::inventory::tables::{GridRec, InvItemRec, InvTables, InvTypeRec};
    use crate::items::inventory::UnitKind;
    use crate::items::{flag, stat as istat, ty, ItemRequest};
    use crate::wiring::economy::{Economy, ItemSpawn};
    use crate::wiring::interaction::npc_items::{NpcInv, NpcInventory};
    use crate::wiring::interaction::tests::{msg, World};
    use crate::wiring::inventory::tests::Rest as InvRestStub;
    use crate::wiring::inventory::InvState;
    use crate::world::npc::{class, service_result};
    use d2_data::tables::{Monstats, Record};

    struct ServiceFx {
        w: World,
        room: crate::units::RoomId,
        inv_tables: InvTables,
        inv_state: InvState,
        inv_rest: InvRestStub,
        player: UnitId,
    }

    impl ServiceFx {
        fn new(grid_w: u8, grid_h: u8) -> Self {
            let mut w = World::new(true);
            w.rest.item_format = 101;
            let need = usize::from(class::DREHYA) + 1;
            w.data.monsters.resize(
                need,
                crate::units::hooks::MonsterInfo {
                    enabled: true,
                    aidel: [15, 15, 15],
                    moves: 0,
                    mode_chart: false,
                },
            );
            let mut monstats = vec![Monstats::decode(&[0u8; Monstats::SIZE]); need];
            for c in [class::CHARSI, class::LARZUK, class::DREHYA] {
                monstats[usize::from(c)].npc = true;
                monstats[usize::from(c)].interact = true;
            }
            w.ctl = crate::world::npc::NpcControl::new(
                &monstats,
                Vec::new(),
                true,
                0,
                &mut w.fields.seed,
            )
            .unwrap();
            w.tables.items[0].gemsockets = 2;
            w.tables.items[0].hasinv = 1;
            w.tables.items[0].invwidth = 2;
            w.tables.items[0].invheight = 2;
            w.tables.items[0].bitfield1 = 1;
            w.tables.items[0].nameable = 1;
            w.tables.itemratio[0].version = 1;
            let helm = usize::from(ty::HELM);
            w.tables.itemtypes[helm].maxsock1 = 2;
            w.tables.itemtypes[helm].maxsock25 = 2;
            w.tables.itemtypes[helm].maxsock40 = 2;
            w.tables.itemtypes[helm].body = 1;
            let affix = |group: i32| crate::items::tables::AffixRec {
                version: 100,
                spawnable: 1,
                rare: 1,
                level: 1,
                frequency: 1,
                group,
                itype: [ty::HELM as i16, 0, 0, 0, 0, 0, 0],
                ..Default::default()
            };
            w.tables.magic = vec![affix(1), affix(2)];
            w.tables.n_suffix = 1;
            w.tables.n_prefix = 1;
            w.tables.rare = vec![
                crate::items::tables::RareRec {
                    itype: [ty::HELM as i16, 0, 0, 0, 0, 0, 0],
                    ..Default::default()
                };
                2
            ];
            w.tables.n_rare_suffix = 1;
            let mut isc = vec![Isc::default(); 256];
            let bits = |b: u8, add: u32| Isc {
                valshift: 0,
                save_bits: b,
                save_add: add,
                save_param_bits: 0,
            };
            isc[usize::from(istat::ARMORCLASS)] = bits(11, 10);
            isc[usize::from(istat::DURABILITY)] = bits(9, 0);
            isc[usize::from(istat::MAXDURABILITY)] = bits(8, 0);
            isc[usize::from(istat::NUMSOCKETS)] = bits(4, 0);
            w.tables.isc = isc;
            w.game.lists.ensure_act(0).unwrap();
            let room = w.game.lists.create_room(0).unwrap();
            let player = w.spawn(UnitType::Player, 0);
            w.game.lists.room_insert(player, room).unwrap();
            let mut inv_tables = InvTables {
                grids: vec![
                    GridRec {
                        grid_x: grid_w,
                        grid_y: grid_h,
                    };
                    16
                ],
                belts: vec![12; 14],
                items: vec![
                    InvItemRec {
                        code: *b"cap ",
                        type_: ty::HELM as i16,
                        invwidth: 2,
                        invheight: 2,
                        ..InvItemRec::default()
                    },
                    InvItemRec {
                        code: *b"gld ",
                        type_: ty::GOLD as i16,
                        invwidth: 1,
                        invheight: 1,
                        ..InvItemRec::default()
                    },
                ],
                itemtypes: vec![InvTypeRec::default(); 64],
                equiv: w.tables.equiv.clone(),
                ..InvTables::default()
            };
            inv_tables.itemtypes[helm].body = 1;
            inv_tables.itemtypes[helm].bodyloc1 = 1;
            let mut inv_state = InvState::default();
            let pguid = w.guid(player);
            inv_state.add_inventory(player, UnitKind::Player { class: 0 }, pguid);
            Self {
                w,
                room,
                inv_tables,
                inv_state,
                inv_rest: InvRestStub::default(),
                player,
            }
        }

        fn cursor_cap(&mut self) -> UnitId {
            let mut econ = Economy {
                game: &mut self.w.game,
                units: &mut self.w.units,
                stats: &mut self.w.stats,
                data: &self.w.data,
                hooks: &mut self.w.hooks,
                fields: &mut self.w.fields,
                tables: &self.w.tables,
                items: &mut self.w.items,
            };
            let mut rq = ItemRequest {
                item: 0,
                ilvl: 10,
                format: 101,
                quality: 2,
                flags2: crate::items::req::NEVER_ETHEREAL | crate::items::req::NO_SOCKETS,
                ..ItemRequest::default()
            };
            let u = econ
                .create_item(
                    &mut rq,
                    false,
                    ItemSpawn {
                        room: None,
                        mode: 4,
                        init_flags: 1,
                    },
                )
                .unwrap();
            let mut d = crate::wiring::inventory::InvDesk::new(
                &mut econ,
                &self.inv_tables,
                &mut self.inv_state,
                &mut self.inv_rest,
            );
            let p = d.owner_of(self.player).unwrap();
            let g = d.guid_of(u);
            crate::items::moves::handlers::load_to_cursor(&mut d, p, g);
            u
        }

        fn run_service(&mut self, npc_class: u16, item: UnitId) {
            let npc = self.w.npc(npc_class);
            let talk = msg(0x13, &[1, self.w.guid(npc)]);
            let act = msg(0x38, &[0, self.w.guid(npc), self.w.guid(item)]);
            let mut econ = Economy {
                game: &mut self.w.game,
                units: &mut self.w.units,
                stats: &mut self.w.stats,
                data: &self.w.data,
                hooks: &mut self.w.hooks,
                fields: &mut self.w.fields,
                tables: &self.w.tables,
                items: &mut self.w.items,
            };
            let mut inv = NpcInv {
                tables: &self.inv_tables,
                state: &mut self.inv_state,
                rest: &mut self.inv_rest,
            };
            let mut desk = Desk {
                econ: &mut econ,
                quests: &mut self.w.quests,
                vendor_tables: &self.w.vendor_tables,
                state: &mut self.w.state,
                rest: &mut self.w.rest,
                now: 0,
                inv: Some(&mut inv as &mut dyn NpcInventory<_>),
            };
            assert_eq!(
                self.w.ctl.interact(&mut desk, self.player, &talk),
                Ok(Some(0))
            );
            assert_eq!(self.w.ctl.menu_action(&mut desk, self.player, &act), Ok(0));
        }
    }

    #[test]
    fn larzuk_sockets_normal_item_and_claims_reward() {
        let mut fx = ServiceFx::new(10, 4);
        fx.w.rest.quests.get_mut(&fx.player).unwrap().flags[0].set(35, 1);
        let cap = fx.cursor_cap();
        fx.run_service(class::LARZUK, cap);

        let npc_guid = fx
            .w
            .rest
            .sent
            .iter()
            .find_map(|(_, m)| (m[0] == 0x27).then(|| u32::from_le_bytes([m[2], m[3], m[4], m[5]])))
            .unwrap();
        assert!(fx
            .w
            .rest
            .sent
            .iter()
            .any(|(_, m)| *m == service_result(npc_guid, 6)));
        assert_eq!(fx.inv_state.cursor_of(fx.player), None);
        assert!(fx.w.items.get(cap).is_none());
        let items = fx.inv_state.items_of(fx.player);
        assert_eq!(items.len(), 1);
        let out = items[0];
        assert_ne!(fx.w.items.get(out).unwrap().flags & flag::SOCKETED, 0);
        assert_eq!(fx.w.stats.unit_total(out, istat::NUMSOCKETS, 0), 2);
        let q = fx.w.rest.quests[&fx.player].flags[0];
        assert!(q.get(35, 0) && !q.get(35, 1));
    }

    #[test]
    fn anya_personalizes_item_and_claims_reward() {
        let mut fx = ServiceFx::new(10, 4);
        fx.w.rest.quests.get_mut(&fx.player).unwrap().flags[0].set(38, 1);
        let cap = fx.cursor_cap();
        fx.run_service(class::DREHYA, cap);

        let npc_guid = fx
            .w
            .rest
            .sent
            .iter()
            .find_map(|(_, m)| (m[0] == 0x27).then(|| u32::from_le_bytes([m[2], m[3], m[4], m[5]])))
            .unwrap();
        assert!(fx
            .w
            .rest
            .sent
            .iter()
            .any(|(_, m)| *m == service_result(npc_guid, 6)));
        assert_eq!(fx.inv_state.cursor_of(fx.player), None);
        assert!(fx.w.items.get(cap).is_none());
        let items = fx.inv_state.items_of(fx.player);
        assert_eq!(items.len(), 1);
        let out = items[0];
        let data = fx.w.items.get(out).unwrap();
        assert_ne!(data.flags & flag::PERSONALIZED, 0);
        assert_eq!(&data.name[..7], b"tester\0");
        let q = fx.w.rest.quests[&fx.player].flags[0];
        assert!(q.get(38, 0) && !q.get(38, 1));
    }

    #[test]
    fn charsi_imbue_with_full_backpack_drops_item_on_ground() {
        let mut fx = ServiceFx::new(1, 1);
        fx.w.rest.quests.get_mut(&fx.player).unwrap().flags[0].set(3, 1);
        let cap = fx.cursor_cap();
        fx.run_service(class::CHARSI, cap);

        let npc_guid = fx
            .w
            .rest
            .sent
            .iter()
            .find_map(|(_, m)| (m[0] == 0x27).then(|| u32::from_le_bytes([m[2], m[3], m[4], m[5]])))
            .unwrap();
        assert!(fx
            .w
            .rest
            .sent
            .iter()
            .any(|(_, m)| *m == service_result(npc_guid, 6)));
        assert!(fx.inv_state.items_of(fx.player).is_empty());
        assert_eq!(fx.inv_state.dropped.len(), 1);
        let dropped = *fx.inv_state.dropped.iter().next().unwrap();
        assert_eq!(fx.w.units.get(dropped).unwrap().mode, 3);
        assert_eq!(fx.w.game.lists.unit(dropped).unwrap().room(), Some(fx.room));
        assert_eq!(fx.w.items.get(dropped).unwrap().quality, 6);
    }

    #[test]
    fn refused_npc_service_drops_cursor_item_on_ground() {
        let mut fx = ServiceFx::new(10, 4);
        let cap = fx.cursor_cap();
        fx.run_service(class::LARZUK, cap);

        let npc_guid = fx
            .w
            .rest
            .sent
            .iter()
            .find_map(|(_, m)| (m[0] == 0x27).then(|| u32::from_le_bytes([m[2], m[3], m[4], m[5]])))
            .unwrap();
        assert!(fx
            .w
            .rest
            .sent
            .iter()
            .any(|(_, m)| *m == service_result(npc_guid, 7)));
        assert_eq!(fx.inv_state.cursor_of(fx.player), None);
        assert!(fx.inv_state.dropped.contains(&cap));
        assert_eq!(fx.w.units.get(cap).unwrap().mode, 3);
        assert_eq!(fx.w.game.lists.unit(cap).unwrap().room(), Some(fx.room));
    }
}
