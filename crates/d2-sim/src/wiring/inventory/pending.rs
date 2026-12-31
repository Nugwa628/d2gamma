//! [`MovePending`] on [`InvDesk`]: the inventory move engine's host calls,
//! answered by the real world. Wired: the room list (insert and remove),
//! the update queue, "alive", "has
//! durability", item
//! freeing (through the economy) and the creation of gold
//! piles (through the economy; the request comes from the rest),
//! the item bit stream ([`super::bits`]), the gold
//! rest pile, the quest-chain notice 0x5D and the
//! book count change (on the equipment rules).
//! Every other call goes to [`InvRest`] unchanged.

use super::{InvDesk, InvError, InvRest};
use crate::items::inventory::{
    active_inventory_item, belt_removal_allowed, corpse_slot_fit, InvWorld, UnitKind,
};
use crate::items::moves::ground::gold_piles;
use crate::items::moves::{deferred, Guid, MovePending, MoveUnits, Owner, Spot};
use crate::units::lifecycle::LifecycleHooks;
use crate::units::UnitId;

/// Stat 152 `item_indesctructible`.
const STAT_INDESTRUCTIBLE: u16 = 152;

impl<H: LifecycleHooks, R: InvRest + ?Sized> MovePending for InvDesk<'_, '_, H, R> {
    /// Room list removal (a unit in no room is left as is).
    fn remove_from_room(&mut self, item: Guid) {
        if let Some(u) = self.item_unit(item) {
            let r = self.econ.game.lists.room_remove(u);
            self.note_list(r);
        }
    }
    /// Ground placement's "room added": the room list
    /// insert. An item already in the spot's room (the
    /// allocator added it) is left as is; one in another room is logged
    /// ([`InvError::OtherRoom`]).
    fn add_to_room(&mut self, item: Guid, spot: Spot) {
        let Some(u) = self.item_unit(item) else {
            return;
        };
        match self.econ.game.lists.unit(u).and_then(|e| e.room()) {
            None => {
                let r = self.econ.game.lists.room_insert(u, spot.room);
                self.note_list(r);
            }
            Some(r) if r == spot.room => {}
            Some(_) => self.state.errors.push(InvError::OtherRoom(u)),
        }
        // Unit flag 0x1000, for the host's update pass.
        self.state.dropped.insert(u);
        // The item's path follows its ground position.
        self.econ
            .hooks
            .ground_item_placed(u, spot.room, spot.x, spot.y);
    }
    fn in_room(&self, item: Guid) -> bool {
        self.item_unit(item)
            .and_then(|u| self.econ.game.lists.unit(u))
            .is_some_and(|e| e.room().is_some())
    }
    /// Queues the owner for the update pass.
    fn queue_update(&mut self, u: Owner) {
        if let Some(id) = self.unit_of(u) {
            let r = self.econ.game.lists.queue_update(id);
            self.note_list(r);
        }
    }
    /// Frees an item (for example a cube recipe's consumed input):
    /// the item is unlinked from any player inventory list or
    /// cursor still holding it (every player is checked),
    /// then the unit removal
    /// frees the unit and its item data. Nothing else.
    fn free_item(&mut self, item: Guid) {
        let Some(u) = self.item_unit(item) else {
            return;
        };
        let holders: Vec<UnitId> = self
            .state
            .inventories
            .iter()
            .filter(|(&o, inv)| {
                matches!(self.kind_of(o), Some(UnitKind::Player { .. }))
                    && (inv.contains(u) || inv.cursor() == Some(u))
            })
            .map(|(&o, _)| o)
            .collect();
        for o in holders {
            self.unlink_from(o, u);
        }
        if let Err(e) = self.econ.free_item(u) {
            self.state.errors.push(InvError::Economy(e));
        }
        self.state.inventories.remove(&u);
        self.state.expiry.remove(&u);
        self.sync_in();
    }
    /// Creates a gold pile (code `gld`): the request comes from
    /// [`InvRest::gold_request`] (layout unwritten), the item from
    /// [`crate::wiring::economy::Economy::create_item`].
    fn create_gold(&mut self, unit: Owner, _spot: Spot) -> Option<Guid> {
        let gld = self.tables.items.iter().position(|r| &r.code == b"gld ")?;
        let (mut rq, spawn) = self.rest.gold_request(unit, gld)?;
        match self.econ.create_item(&mut rq, false, spawn) {
            Ok(u) => {
                // The ground-item animation init (mode 3):
                // frame 0x1000, count 0x1100, speed 0.
                if let Some(r) = self.econ.units.get_mut(u) {
                    if r.mode == 3 {
                        r.anim.frame = 0x1000;
                        r.anim.frame_count = 0x1100;
                        r.anim.speed = 0;
                    }
                }
                self.sync_in();
                Some(self.guid_of(u))
            }
            Err(e) => {
                self.state.errors.push(InvError::Economy(e));
                None
            }
        }
    }
    /// "Has durability": items
    /// `nodurability` = 0, `durability` ≠ 0, the item has a stat list and
    /// stat 152 (`item_indesctructible`) < 1.
    fn merge_allowed(&self, src: Guid) -> bool {
        let Some(u) = self.item_unit(src) else {
            return false;
        };
        let Some(r) = self
            .state
            .items
            .get(&u)
            .and_then(|d| self.econ.tables.item(d.record))
        else {
            return false;
        };
        r.nodurability == 0
            && r.durability != 0
            && self.econ.units.get(u).is_some_and(|x| x.stats.is_some())
            && self.econ.stats.unit_total(u, STAT_INDESTRUCTIBLE, 0) < 1
    }
    /// Not dead.
    fn alive(&self, u: Owner) -> bool {
        self.unit_of(u)
            .and_then(|id| self.econ.units.get(id))
            .is_some_and(|r| !r.is_dead())
    }

    // ---- no provider: the rest ------------------------------------------

    fn distance(&self, a: Owner, b: Owner) -> i32 {
        self.rest.distance(a, b)
    }
    fn collides(&self, a: Owner, b: Owner, mask: u32) -> bool {
        self.rest.collides(a, b, mask)
    }
    /// Recorded for the host ([`InvDesk::take_item_walks`]), then the
    /// rest's seam.
    fn walk_to_item(&mut self, player: Owner, item: Guid, cursor: bool) {
        if let (Some(p), Some(i)) = (self.unit_of(player), self.item_unit(item)) {
            self.state.item_walks.push((p, i, cursor));
        }
        self.rest.walk_to_item(player, item, cursor)
    }
    fn walk_to_unit(&mut self, player: Owner, target: Owner, cursor: bool) {
        self.rest.walk_to_unit(player, target, cursor)
    }
    fn tile_warp(&mut self, player: Owner, tile: Owner) {
        self.rest.tile_warp(player, tile)
    }
    /// Uses an item at a point (`(I, I, x, y)`, [`InvDesk::dispatch_use`]); an item
    /// with no use entry goes to the rest.
    fn use_item_at(&mut self, player: Owner, item: Guid, x: i32, y: i32) -> bool {
        if self.use_entry(item).is_some() {
            return self.dispatch_use(player, item, Owner::item(item), x, y);
        }
        self.rest.use_item_at(player, item, x, y)
    }
    fn open_cube(&mut self, player: Owner, cube: Guid) -> bool {
        self.open_cube_desk(player, cube)
    }
    /// Consumes a used item: the removal message
    /// (flag 0x20), then the item leaves its inventory and is freed
    /// ([`InvDesk::remove_used_item`]); an item without a unit: the
    /// rest's.
    fn consume_item(&mut self, player: Owner, item: Guid) {
        // A used identify scroll leaves the grid; a used Town Portal
        // scroll too (the caller consumes it after the use). Both send
        // 0x9D action 5 with removal flag 0x20.
        if (self.item_unit(item).is_some()
            && super::identify::IDENTIFY_CODES.contains(&self.code(item)))
            || self.is_portal_scroll(item)
            // A used quest item.
            || (self.item_unit(item).is_some()
                && matches!(&self.code(item), b"ass " | b"xyz " | b"tr2 " | b"toa "))
            // The last key of a stack a locked chest or door used.
            || (self.item_unit(item).is_some()
                && self.code(item) == crate::items::moves::handlers::KEY_CODE)
            || self
                .use_entry(item)
                .is_some_and(|(n, _)| matches!(n, 3..=6 | 8..=11))
            || self.mod_use_entry(item)
        {
            return self.remove_used_item(player, item);
        }
        self.rest.consume_item(player, item)
    }
    /// The item's skill from the books rows ([`InvDesk::book_item_skill`]);
    /// no row → the rest.
    fn item_skill(&self, item: Guid) -> i32 {
        match self.book_item_skill(item) {
            -1 => self.rest.item_skill(item),
            s => s,
        }
    }
    /// Whether the player has the skill, on the equipment rules when
    /// [`InvState::equip_rules`](super::InvState::equip_rules) is on.
    fn has_skill(&self, player: Owner, skill: i32) -> bool {
        match (self.state.equip_rules, self.unit_of(player)) {
            (true, Some(p)) => self.owns_skill(p, skill),
            _ => self.rest.has_skill(player, skill),
        }
    }
    fn skill_decrement(&mut self, player: Owner, skill: i32) {
        match (self.state.equip_rules, self.unit_of(player)) {
            (true, Some(p)) => self.run_skill_decrement(p, skill),
            _ => self.rest.skill_decrement(player, skill),
        }
    }
    fn set_quest_flag(&mut self, player: Owner, quest: u8, flag: u8, on: bool) {
        self.rest.set_quest_flag(player, quest, flag, on)
    }
    /// A quest item was used (a quest chain's notice):
    /// S→C 0x5D `5D chain 02 00 0000` to the player's client, with
    /// [`InvState::move_effects`](super::InvState::move_effects).
    fn quest_item_used(&mut self, player: Owner, chain: u8) {
        if self.state.move_effects {
            self.send(player, vec![0x5D, chain, 0x02, 0, 0, 0]);
        } else {
            self.rest.quest_item_used(player, chain)
        }
    }
    fn quest_tr2_used(&mut self, player: Owner) {
        let Some(p) = self.unit_of(player) else {
            return;
        };
        let Some(guid) = self.econ.units.get(p).map(|r| r.guid) else {
            return;
        };
        let bonus = self.rest.tr2_bonus(player);
        let msgs = {
            let e = &mut *self.econ;
            super::apply_resist_scroll_bonus(&mut *e.stats, &mut *e.hooks, p, guid, bonus)
        };
        for m in msgs {
            self.send(player, m);
        }
    }
    fn reset_skills_stats(&mut self, player: Owner) {
        let Some(p) = self.unit_of(player) else {
            return;
        };
        // Moves lend skill lists into the rest, so temporarily bridge back to ActionHooks.
        let lent = self.rest.take_player_skills(player);
        let had_lent = lent.is_some();
        if let Some(list) = lent {
            self.econ.hooks.put_skill_list(p, list);
        }
        let (skills_done, stats_done) = {
            let e = &mut *self.econ;
            let mut sim = crate::units::hooks::Sim {
                game: &mut *e.game,
                units: &mut *e.units,
                stats: &mut *e.stats,
                data: e.data,
            };
            let sk = e.hooks.mod_respec(&mut sim, p) || e.hooks.reset_player_skills(&mut sim, p);
            let st = e.hooks.reset_player_stats(&mut sim, p);
            (sk, st)
        };
        if had_lent {
            if let Some(list) = self.econ.hooks.take_skill_list(p) {
                self.rest.put_player_skills(player, list);
            }
        }
        if skills_done && stats_done {
            return;
        }
        if skills_done {
            self.rest.reset_stats(player);
            return;
        }
        self.rest.reset_skills_stats(player)
    }
    fn reset_stats(&mut self, player: Owner) {
        let Some(p) = self.unit_of(player) else {
            return;
        };
        let e = &mut *self.econ;
        let mut sim = crate::units::hooks::Sim {
            game: &mut *e.game,
            units: &mut *e.units,
            stats: &mut *e.stats,
            data: e.data,
        };
        if e.hooks.reset_player_stats(&mut sim, p) {
            return;
        }
        self.rest.reset_stats(player)
    }
    fn has_used_skill(&self, player: Owner) -> bool {
        self.rest.has_used_skill(player)
    }
    /// Corpse pickup, on the unit hooks
    /// ([`crate::units::hooks::UnitHooks::player_corpse_pickup`]: the
    /// action wiring's `ActionHooks::corpse_pickup`).
    fn corpse_pickup(&mut self, player: Owner, corpse: Owner) -> bool {
        let (Some(p), Some(c)) = (self.unit_of(player), self.unit_of(corpse)) else {
            return false;
        };
        let e = &mut *self.econ;
        let mut sim = crate::units::hooks::Sim {
            game: &mut *e.game,
            units: &mut *e.units,
            stats: &mut *e.stats,
            data: e.data,
        };
        e.hooks.player_corpse_pickup(&mut sim, p, c)
    }
    /// Whether the corpse's item fits its slot, on the inventory model ([`corpse_slot_fit`]).
    fn corpse_slot_fit(
        &self,
        unit: Owner,
        x: Guid,
        d: Option<Guid>,
        a: Option<Guid>,
        l: u8,
    ) -> (bool, u8) {
        let (Some(u), Some(xu)) = (self.unit_of(unit), self.item_unit(x)) else {
            return (false, l);
        };
        let d = d.and_then(|g| self.item_unit(g));
        let a = a.and_then(|g| self.item_unit(g));
        corpse_slot_fit(self, self.tables, u, xu, d, a, l)
    }
    /// The corpse list is not modelled by the desk (the rest's
    /// `corpse_taken` runs after).
    ///
    /// Corpse pickup's last step on the wired
    /// side: the corpse unit leaves its room and is freed with its
    /// inventory. S→C 0x8E `CorpseAssign`
    /// [1] 0, [2..5] the player's GUID, [6..9] the
    /// corpse's GUID, goes out at the call; the room
    /// delete record only queues the 0x0A (type 0, the corpse's GUID),
    /// which the host sends with the next tick like an item's.
    /// Only the player is told (single player: the 0x8E and the 0x0A would go
    /// to every player and the room's clients in multiplayer); the rest's
    /// `corpse_taken` still runs.
    fn corpse_taken(&mut self, player: Owner, corpse: Owner) {
        if let Some(c) = self.unit_of(corpse) {
            let mut assign = vec![0x8E, 0];
            assign.extend_from_slice(&player.guid.to_le_bytes());
            assign.extend_from_slice(&corpse.guid.to_le_bytes());
            self.rest.send(player, assign);
            self.rest.send(
                player,
                crate::units::messages::remove_unit(0, corpse.guid).to_vec(),
            );
            let r = self.econ.game.lists.room_remove(c);
            self.note_list(r);
            self.state.inventories.remove(&c);
            let (mut sim, hooks) = self.econ.split();
            if let Err(e) = crate::units::lifecycle::remove(&mut sim, hooks, c) {
                self.state.errors.push(InvError::Economy(e.into()));
            }
            self.sync_in();
        }
        self.rest.corpse_taken(player, corpse)
    }
    fn replenish_timers(&mut self, item: Guid) {
        if let Some(u) = self.item_unit(item) {
            self.schedule_replenish(u);
        }
    }
    fn player_interact(&mut self, player: Owner, other: Owner) {
        self.rest.player_interact(player, other)
    }
    fn room_at(&self, x: i32, y: i32) -> bool {
        self.rest.room_at(x, y)
    }
    fn free_spot(
        &self,
        start: (i32, i32),
        origin: (i32, i32),
        size: u32,
        mask: u32,
        mask2: u32,
        last: u32,
    ) -> Option<Spot> {
        self.rest.free_spot(start, origin, size, mask, mask2, last)
    }
    /// Whether the player's room is a town (through the unit side's levels;
    /// the stash page needs a town),
    /// else the rest's answer.
    /// The item tables' rules.
    fn item_rules(&self) -> crate::rules::Ruleset {
        self.econ.tables.rules.clone()
    }
    fn in_town(&self, player: Owner) -> bool {
        let room = self
            .unit_of(player)
            .and_then(|u| self.econ.game.lists.unit(u))
            .and_then(|e| e.room());
        room.is_some_and(|r| self.econ.hooks.town_room(self.econ.game, r))
            || self.rest.in_town(player)
    }
    fn room_delete_notice(&mut self, item: Guid) {
        self.rest.room_delete_notice(item)
    }
    fn free_collision(&mut self, item: Guid) {
        if let Some(u) = self.item_unit(item) {
            self.econ.hooks.ground_item_lifted(u);
        }
        self.rest.free_collision(item)
    }
    fn room_change_notice(&mut self, item: Guid, x: i32, y: i32) {
        self.rest.room_change_notice(item, x, y)
    }
    fn stat_refresh(&mut self, u: Owner) {
        self.rest.stat_refresh(u)
    }
    fn stat_refresh_unlink(&mut self, u: Owner, b: u32) {
        if b != 0 {
            if let Some(id) = self.unit_of(u) {
                let e = &mut *self.econ;
                e.stats.clamp_to_max(&mut *e.hooks, id);
            }
        }
        self.rest.stat_refresh_unlink(u, b)
    }
    /// The weapon-in-use link, then the stat
    /// link.
    fn stat_link(&mut self, owner: Owner, item: Guid) {
        if let (Some(o), Some(i)) = (self.unit_of(owner), self.item_unit(item)) {
            self.weapon_link_on(o, i, true);
            self.link_item_stats(o, i);
        }
        self.rest.stat_link(owner, item)
    }
    /// Charm relink on the rules when [`InvState::equip_rules`] is on (a charm
    /// counts only in the inventory grid).
    /// [`InvState::equip_rules`]: super::InvState::equip_rules
    fn charm_relink(&mut self, owner: Owner, item: Guid) {
        match (
            self.state.equip_rules,
            self.unit_of(owner),
            self.item_unit(item),
        ) {
            (true, Some(o), Some(i)) => self.run_item_skill_link(o, i, true),
            _ => self.rest.charm_relink(owner, item),
        }
    }
    /// Charm unlink on the rules when the equipment rules are on.
    fn charm_unlink(&mut self, owner: Owner, item: Guid) {
        match (
            self.state.equip_rules,
            self.unit_of(owner),
            self.item_unit(item),
        ) {
            (true, Some(o), Some(i)) => self.run_item_skill_link(o, i, false),
            _ => self.rest.charm_unlink(owner, item),
        }
        if let (Some(o), Some(i)) = (self.unit_of(owner), self.item_unit(item)) {
            self.unlink_item_stats(o, i);
            let e = &mut *self.econ;
            e.stats.clamp_to_max(&mut *e.hooks, o);
        }
    }
    /// Whether the item is active (counts for the owner's stats).
    fn is_active(&self, owner: Owner, item: Guid) -> bool {
        match (self.unit_of(owner), self.item_unit(item)) {
            (Some(o), Some(i)) => active_inventory_item(self, self.tables, i, o),
            _ => false,
        }
    }
    /// The inventory pass on the rules when the equipment rules are on.
    fn inventory_pass(&mut self, owner: Owner) {
        match (self.state.equip_rules, self.unit_of(owner)) {
            (true, Some(o)) => self.run_inventory_pass(o, false),
            _ => self.rest.inventory_pass(owner),
        }
        if let Some(o) = self.unit_of(owner) {
            self.link_charms(o);
        }
    }
    fn weapon_in_use_update(&mut self, owner: Owner) {
        self.rest.weapon_in_use_update(owner)
    }
    /// Weapon bookkeeping on the rules when the equipment rules are on.
    fn weapon_bookkeeping(&mut self, owner: Owner) {
        match (self.state.equip_rules, self.unit_of(owner)) {
            (true, Some(o)) => self.run_weapon_bookkeeping(o),
            _ => self.rest.weapon_bookkeeping(owner),
        }
    }
    /// The body unlink (clears the body slot), then the
    /// inventory unlink's stat detach (no set update, `item_link`).
    fn body_leave_effects(&mut self, owner: Owner, item: Guid) {
        if let (Some(o), Some(i)) = (self.unit_of(owner), self.item_unit(item)) {
            self.weapon_link_on(o, i, false);
            self.detach_item_stats(o, i);
            let e = &mut *self.econ;
            e.stats.clamp_to_max(&mut *e.hooks, o);
        }
        self.rest.body_leave_effects(owner, item)
    }
    fn hireling_owner_pass(&mut self, owner: Owner) {
        self.rest.hireling_owner_pass(owner)
    }
    /// Whether the player's belt may be removed, on the player's inventory.
    fn belt_remove_allowed(&self, player: Owner) -> bool {
        belt_removal_allowed(&self.inv_or_empty(player), self)
    }
    /// The sound event `id` on `u` (`(u, id, u)`): every move
    /// site passes the unit itself as the target (refused pickup,
    /// corpse loot and can't-carry),
    /// so only its own client hears it.
    fn sound(&mut self, u: Owner, id: u32) {
        self.queue_own_sound(u, id as u16);
        self.rest.sound(u, id)
    }
    /// The sound event on the player: queued in the player's sound slot,
    /// sent as S→C 0x2C in
    /// the tick's client pass. Event 1, the player its own target: the
    /// auto pickup and the cursor pickup
    /// both pass event 1 and the player twice.
    fn pickup_sound(&mut self, player: Owner, item: Guid) {
        self.queue_own_sound(player, 1);
        self.rest.pickup_sound(player, item)
    }
    fn requirement_sound(&mut self, player: Owner) {
        self.rest.requirement_sound(player)
    }
    fn merc_sound(&mut self, player: Owner) {
        self.rest.merc_sound(player)
    }
    fn quest_flag(&self, player: Owner, quest: u8, flag: u8) -> bool {
        self.rest.quest_flag(player, quest, flag)
    }
    fn quest_item_picked(&mut self, player: Owner, item: Guid) {
        self.rest.quest_item_picked(player, item)
    }
    fn quest_item_dropped(&mut self, item: Guid) {
        self.rest.quest_item_dropped(item)
    }
    fn carry_one(&self, item: Guid) -> bool {
        let Some(u) = self.item_unit(item) else {
            return self.rest.carry_one(item);
        };
        let Some(it) = self.econ.items.get(u) else {
            return self.rest.carry_one(item);
        };
        if it.quality != crate::items::q::UNIQUE {
            return false;
        }
        let Ok(idx) = usize::try_from(it.file_index) else {
            return false;
        };
        if let Some(r) = self.econ.tables.uniques.get(idx) {
            return r.carry1;
        }
        self.rest.carry_one(item)
    }
    fn held_test_units(&self, player: Owner) -> Vec<Owner> {
        self.rest.held_test_units(player)
    }
    /// Copies an item with its fillers, as the hireling give's copy.
    fn copy_item(&mut self, item: Guid) -> Option<Guid> {
        let src = self.item_unit(item)?;
        let copy = self.copy_of(src, true)?;
        Some(self.guid_of(copy))
    }
    /// Puts the item on the player's cursor: mode 4,
    /// command flag 0x100000, the update list, the owner refresh.
    fn give_cursor_item(&mut self, player: Owner, item: Guid) {
        crate::items::moves::handlers::load_to_cursor(self, player, item);
    }
    /// A key stack a locked chest or door used loses one key (its owner's
    /// client gets the new quantity); its last key is not decremented here
    /// (`false`: the caller uses the item up). Other items: the rest.
    fn consume_one(&mut self, item: Guid) -> bool {
        use crate::items::moves::handlers::KEY_CODE;
        use crate::items::moves::stat::QUANTITY;
        let Some(u) = self.item_unit(item).filter(|_| self.code(item) == KEY_CODE) else {
            return self.rest.consume_one(item);
        };
        let it = Owner::item(item);
        let q = MoveUnits::stat(self, it, QUANTITY);
        if q <= 1 {
            return false;
        }
        MoveUnits::set_stat(self, it, QUANTITY, q - 1);
        let owner = self
            .state
            .items
            .get(&u)
            .map(|d| d.owner_guid)
            .filter(|&g| g != crate::items::inventory::NO_GUID);
        if let Some(g) = owner {
            self.send_item_stat(Owner::player(g), item, QUANTITY);
        }
        true
    }
    /// The 0x61 give's potion: when the item is the player's cursor
    /// item, S→C 0x42 to the player, the cursor clears and the unit is
    /// freed ([`InvDesk::take_cursor`]).
    fn use_up_cursor_item(&mut self, player: Owner, item: Guid) {
        if let (Some(p), Some(i)) = (self.unit_of(player), self.item_unit(item)) {
            self.take_cursor(p, i);
        }
    }
    fn set_owner(&mut self, item: Guid, owner: Owner) {
        self.rest.set_owner(item, owner)
    }
    fn pile_owner(&self, item: Guid) -> Option<Owner> {
        self.rest.pile_owner(item)
    }
    fn gold_drop_has_no_owner(&self) -> bool {
        self.rest.gold_drop_has_no_owner()
    }
    fn party_share_id(&self, player: Owner) -> i32 {
        self.rest.party_share_id(player)
    }
    fn party_share(&mut self, player: Owner, take: i32) {
        self.rest.party_share(player, take)
    }
    fn owned_gold_pickup(&mut self, player: Owner, pile: Guid, take: i32) {
        self.rest.owned_gold_pickup(player, pile, take)
    }
    /// "A gold pile of `rest` at the player"
    /// (the leftover gold of a move) as one pile
    /// ([`gold_piles`], max 1; the same creation and placement as the
    /// 0x50 drop), with [`InvState::move_effects`](super::InvState::move_effects).
    fn rest_pile(&mut self, player: Owner, rest: i32) {
        if self.state.move_effects {
            gold_piles(self, player, rest, 1);
        } else {
            self.rest.rest_pile(player, rest)
        }
    }
    /// Book count change on the rules when [`InvState::equip_rules`] is on.
    ///
    /// [`InvState::equip_rules`]: super::InvState::equip_rules
    fn book_count_changed(&mut self, player: Owner, book: Guid, n: i32) {
        match (
            self.state.equip_rules,
            self.unit_of(player),
            self.item_unit(book),
        ) {
            (true, Some(o), Some(i)) => self.run_item_skill_add(o, i, n),
            _ => self.rest.book_count_changed(player, book, n),
        }
    }
    /// Uses an item on a target (`(I, T, 0, 0)`, [`InvDesk::dispatch_use`]); an item with
    /// no use entry keeps the earlier answers.
    fn use_item(&mut self, player: Owner, target: Owner, item: Guid) -> bool {
        if self.use_entry(item).is_some() {
            return self.dispatch_use(player, item, target, 0, 0);
        }
        if self.use_identify(player, target, item) {
            return true;
        }
        self.rest.use_item(player, target, item)
    }
    fn charge_update(&mut self, player: Owner, item: Guid) {
        if let (true, Some(p)) = (self.state.equip_rules, self.unit_of(player)) {
            let s = self.book_item_skill(item);
            if s != -1 && self.owns_skill(p, s) {
                self.run_skill_decrement(p, s);
                return;
            }
        }
        self.rest.charge_update(player, item)
    }
    fn remove_used(&mut self, player: Owner, item: Guid) {
        if self.item_unit(item).is_some() {
            return self.remove_belt_item(player, item);
        }
        self.rest.remove_used(player, item)
    }
    /// Equips the picked item on the inventory model (`equip_without_cursor`, skip 0), then
    /// unit flag 0x2000000 cleared.
    fn equip_picked(&mut self, player: Owner, item: Guid) -> bool {
        let Some(u) = self.item_unit(item) else {
            return false;
        };
        let t = self.tables;
        let ok = self
            .with_inv(player, |inv, d| {
                crate::items::inventory::equip::equip_without_cursor(inv, d, t, u, false)
            })
            .unwrap_or(false);
        if ok {
            let o = Owner::item(item);
            let f = crate::items::moves::MoveUnits::unit_flags(self, o);
            crate::items::moves::MoveUnits::set_unit_flags(
                self,
                o,
                f & !crate::items::moves::uflag::ON_GROUND,
            );
        }
        ok
    }
    /// The filler's properties (a socketed gem, rune or jewel,
    /// [`InvDesk::apply_filler_properties`]), then the owner link
    /// on the rest.
    fn filler_linked(&mut self, filler: Guid, target: Guid) {
        if let (Some(f), Some(t)) = (self.item_unit(filler), self.item_unit(target)) {
            self.apply_filler_properties(f, t);
        }
        self.rest.filler_linked(filler, target)
    }
    /// A socket fill's runeword and recharge ([`InvDesk::socket_runeword`]);
    /// each recharged charged skill is announced to the player by S→C 0x3E
    /// stat 204. The rest's default is not
    /// asked.
    fn runeword(&mut self, player: Owner, target: Guid) -> bool {
        let Some(t) = self.item_unit(target) else {
            return false;
        };
        let (ran, recharged) = self.socket_runeword(t);
        if player.is_player() {
            for _ in recharged {
                self.rest
                    .send_item_stat(player, target, crate::items::recharge::CHARGED_SKILL);
            }
        }
        ran
    }
    /// The player's hireling, from the lent hireling lists
    /// ([`InvDesk::lent_hireling`]); none lent → the rest.
    fn hireling(&self, player: Owner) -> Option<Owner> {
        match self.lent_hireling(player) {
            Some(m) => m,
            None => self.rest.hireling(player),
        }
    }
    /// Whether the player owns the hireling, from the lent lists ([`InvDesk::lent_owns_hireling`]);
    /// none lent → the rest.
    fn owns_hireling(&self, player: Owner, merc: Owner) -> bool {
        match self.lent_owns_hireling(player, merc) {
            Some(b) => b,
            None => self.rest.owns_hireling(player, merc),
        }
    }
    /// Equips an item on a hireling, with the lent lists
    /// ([`InvDesk::lent_equip_on_merc`]); none lent → the rest.
    fn equip_on_merc(&mut self, merc: Owner, item: Guid) {
        if !self.lent_equip_on_merc(merc, item) {
            self.rest.equip_on_merc(merc, item)
        }
    }
    fn merc_after_take(&mut self, merc: Owner) {
        self.rest.merc_after_take(merc)
    }
    fn pick_npc(&mut self, player: Owner, guid: Guid, cursor: u32) -> u32 {
        self.rest.pick_npc(player, guid, cursor)
    }
    fn pick_object(&mut self, player: Owner, guid: Guid, cursor: u32) -> u32 {
        self.rest.pick_object(player, guid, cursor)
    }
    fn send(&mut self, player: Owner, bytes: Vec<u8>) {
        self.rest.send(player, bytes)
    }
    /// S→C 0x3E (`(client, item, 1, stat, value, 0)`) with the
    /// item's base stat value (layer 0, the value the client's base set
    /// writes), sent through the
    /// rest's transport. An item without a unit sends nothing.
    /// Field widths: see `units::messages::update_item_stat`.
    fn send_item_stat(&mut self, player: Owner, item: Guid, stat: u16) {
        let Some(u) = self.item_unit(item) else {
            return;
        };
        let value = self.econ.stats.unit_base(u, stat, 0);
        let msg = crate::units::messages::update_item_stat(item, stat, value, 0);
        self.rest.send(player, msg)
    }
    /// The item bit stream of the real item
    /// ([`InvDesk::item_stream`]); the rest's default is not asked.
    fn item_bits(&self, item: Guid, flags: u32, page: u8) -> Vec<u8> {
        self.item_stream(item, flags, page)
    }
    fn store_item_bits(&self, item: Guid, page: u8) -> Vec<u8> {
        self.store_stream(item, page)
    }
    /// The store messages: 0x38 for a vendor item (unit flag bit 2);
    /// 0x39 (bit 4) stays with the rest.
    fn store_messages(&mut self, client: Owner, item: Guid) -> Vec<Vec<u8>> {
        if self.update_bits(Owner::item(item)) & deferred::VENDOR_ITEM != 0 {
            // A failed encode sends nothing (as the shown-store flush).
            return deferred::store_item_message(self, item).unwrap_or_default();
        }
        self.rest.store_messages(client, item)
    }
}

#[cfg(test)]
mod respec_tests {
    use super::*;
    use crate::items::moves::{self, Owner};
    use crate::skills::list::{ListEntry, SkillList, NATIVE};
    use crate::units::hooks::{Sim, UnitHooks};
    use crate::units::lifecycle::LifecycleHooks;
    use crate::wiring::economy::Economy;
    use crate::wiring::inventory::tests::{insert, inv_tables, item_tables, msg, Rest, World};
    use crate::wiring::inventory::InvRest;

    #[derive(Default)]
    struct RespecHooks {
        lists: std::collections::BTreeMap<UnitId, SkillList>,
        skills_reset: Vec<UnitId>,
        stats_reset: Vec<UnitId>,
    }

    impl crate::stats::StatHost for RespecHooks {}
    impl UnitHooks for RespecHooks {}
    impl LifecycleHooks for RespecHooks {
        fn take_skill_list(&mut self, player: UnitId) -> Option<SkillList> {
            self.lists.remove(&player)
        }
        fn put_skill_list(&mut self, player: UnitId, list: SkillList) {
            self.lists.insert(player, list);
        }
        fn reset_player_skills(&mut self, sim: &mut Sim<'_>, player: UnitId) -> bool {
            let Some(list) = self.lists.get_mut(&player) else {
                return false;
            };
            let refund: i32 = list
                .entries
                .iter()
                .filter(|e| e.skill != 0)
                .map(|e| e.base)
                .sum();
            list.entries.retain(|e| e.skill == 0);
            sim.stats.unit_add(self, player, 5, refund, 0);
            self.skills_reset.push(player);
            true
        }
        fn reset_player_stats(&mut self, sim: &mut Sim<'_>, player: UnitId) -> bool {
            let cur = sim.stats.unit_base(player, 0, 0);
            let d = 30 - cur;
            sim.stats.unit_add(self, player, 4, -d, 0);
            sim.stats.unit_add(self, player, 0, d, 0);
            self.stats_reset.push(player);
            true
        }
    }

    struct LentSkillRest {
        inner: Rest,
        lent: std::collections::BTreeMap<Owner, SkillList>,
    }

    impl MovePending for LentSkillRest {
        fn send(&mut self, player: Owner, bytes: Vec<u8>) {
            self.inner.send(player, bytes)
        }
        fn has_used_skill(&self, _: Owner) -> bool {
            false
        }
    }

    impl InvRest for LentSkillRest {
        fn pos(&self, u: Owner) -> (i32, i32) {
            self.inner.pos(u)
        }
        fn set_pos(&mut self, u: Owner, x: i32, y: i32) {
            self.inner.set_pos(u, x, y)
        }
        fn gold_request(
            &self,
            u: Owner,
            gld: usize,
        ) -> Option<(crate::items::ItemRequest, crate::wiring::economy::ItemSpawn)> {
            self.inner.gold_request(u, gld)
        }
        fn item_active_on(&self, item: Guid, owner: Owner) -> bool {
            self.inner.item_active_on(item, owner)
        }
        fn own_contribution(&self, item: Guid, owner: Owner, stat: u16) -> i32 {
            self.inner.own_contribution(item, owner, stat)
        }
        fn one_or_two_handed(&self, unit: Owner, item: Guid) -> bool {
            self.inner.one_or_two_handed(unit, item)
        }
        fn has_allowed_location(&self, item: Guid) -> bool {
            self.inner.has_allowed_location(item)
        }
        fn quiver_kind(&self, item: Guid) -> bool {
            self.inner.quiver_kind(item)
        }
        fn player_data_4c(&self, player: Owner) -> u32 {
            self.inner.player_data_4c(player)
        }
        fn player_data_50(&self, player: Owner) -> u32 {
            self.inner.player_data_50(player)
        }
        fn npc_talking(&self, npc: Owner, player: Owner) -> bool {
            self.inner.npc_talking(npc, player)
        }
        fn player_trade_gate(&self, player: Owner) -> Option<bool> {
            self.inner.player_trade_gate(player)
        }
        fn take_player_skills(&mut self, player: Owner) -> Option<SkillList> {
            self.lent.remove(&player)
        }
        fn put_player_skills(&mut self, player: Owner, list: SkillList) {
            self.lent.insert(player, list);
        }
    }

    #[test]
    fn token_of_absolution_resets_skills_stats_and_consumes_item() {
        let mut it = item_tables();
        let mut inv_t = inv_tables();
        let toa = it.items.len();
        let mut rec = it.items[crate::wiring::inventory::tests::KEY].clone();
        rec.code = *b"toa ";
        rec.stackable = 0;
        it.items.push(rec);
        let mut irec = inv_t.items[crate::wiring::inventory::tests::KEY];
        irec.code = *b"toa ";
        irec.useable = 1;
        irec.stackable = 0;
        inv_t.items.push(irec);

        let mut w = World::with_tables(inv_t);
        w.tables = it;
        let g = w.cursor_item(toa);
        assert_eq!(w.handle(&insert(g, 0, 0, 0)), Ok(0));
        w.drain();

        let p = w.player;
        let me = w.me();
        let mut hooks = RespecHooks::default();
        w.stats.unit_set(&mut hooks, p, 0, 150, 0);
        w.stats.unit_set(&mut hooks, p, 4, 0, 0);
        w.stats.unit_set(&mut hooks, p, 5, 0, 0);

        let list = SkillList {
            entries: vec![
                ListEntry {
                    skill: 0,
                    base: 1,
                    owner: NATIVE,
                    ..Default::default()
                },
                ListEntry {
                    skill: 126,
                    base: 12,
                    owner: NATIVE,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut rest = LentSkillRest {
            inner: Rest::default(),
            lent: std::collections::BTreeMap::from([(me, list)]),
        };

        let use_msg = msg(0x20, &[g, 0, 0]);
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
            let mut desk = InvDesk::new(&mut econ, &w.inv, &mut w.state, &mut rest);
            assert_eq!(moves::handle(&mut desk, me.guid, &use_msg), Some(Ok(0)));
        }

        // Lent skill list was bridged to hooks, cleared, and returned to rest.
        assert_eq!(hooks.skills_reset, [p]);
        assert_eq!(hooks.stats_reset, [p]);
        assert!(hooks.lists.is_empty());
        assert_eq!(rest.lent[&me].entries.len(), 1);
        assert_eq!(rest.lent[&me].entries[0].skill, 0);

        // Stats and skill points updated.
        assert_eq!(w.stats.unit_total(p, 0, 0), 30);
        assert_eq!(w.stats.unit_total(p, 4, 0), 120);
        assert_eq!(w.stats.unit_total(p, 5, 0), 12);

        // Token item was consumed and freed (0x9D action 5 sent).
        assert!(w.unit(g).is_none());
        assert!(rest
            .inner
            .sent
            .iter()
            .any(|(_, b)| b.first() == Some(&0x9D) && b.get(1) == Some(&5)));
        assert_eq!(
            w.game.sounds.get(p),
            Some(crate::units::sound::SoundSlot {
                event: 2,
                target: Some(p),
            })
        );
    }

    #[test]
    fn carry_one_unique_blocks_second_pickup() {
        use crate::items::moves::ground::can_pick;
        use crate::items::q;
        use crate::items::tables::UniqueRec;

        let mut w = World::new();
        w.tables.uniques = vec![
            UniqueRec {
                code: *b"cm1 ",
                enabled: true,
                carry1: true,
                ..Default::default()
            },
            UniqueRec {
                code: *b"cm1 ",
                enabled: true,
                carry1: false,
                ..Default::default()
            },
        ];
        let g1 = w.cursor_item(0);
        let u1 = w.unit(g1).unwrap();
        {
            let it = w.items.get_mut(u1).unwrap();
            it.quality = q::UNIQUE;
            it.file_index = 0;
        }
        assert_eq!(w.handle(&insert(g1, 0, 0, 0)), Ok(0));

        let g2 = w.ground_item(0, 0, 0);
        let u2 = w.unit(g2).unwrap();
        {
            let it = w.items.get_mut(u2).unwrap();
            it.quality = q::UNIQUE;
            it.file_index = 0;
        }
        let g3 = w.ground_item(0, 0, 0);
        let u3 = w.unit(g3).unwrap();
        {
            let it = w.items.get_mut(u3).unwrap();
            it.quality = q::UNIQUE;
            it.file_index = 1;
        }
        let me = w.me();
        assert!(!w.desk(|d| can_pick(d, me, g2)));
        assert!(w.desk(|d| can_pick(d, me, g3)));
    }

    #[test]
    fn scroll_of_resistance_grants_all_four_resists_and_sends_updates() {
        let mut w = World::new();
        let tr2 = w.inv.items.len();
        w.inv
            .items
            .push(crate::items::inventory::tables::InvItemRec {
                code: *b"tr2 ",
                type_: 0,
                invwidth: 1,
                invheight: 1,
                useable: 1,
                ..Default::default()
            });
        let mut it = item_tables();
        while it.items.len() <= tr2 {
            it.items.push(crate::items::tables::ItemRec {
                code: *b"tr2 ",
                ..Default::default()
            });
        }
        w.tables = it;
        w.state.move_effects = true;
        let g = w.cursor_item(tr2);
        assert_eq!(w.handle(&insert(g, 0, 0, 0)), Ok(0));
        w.drain();

        let p = w.player;
        let me = w.me();
        w.rest.quest_flags.insert((me, 37, 8), true);
        let use_msg = msg(0x20, &[g, 0, 0]);
        assert_eq!(w.handle(&use_msg), Ok(0));
        assert_eq!(w.rest.quest_flags.get(&(me, 37, 7)), Some(&true));
        for stat in [39u16, 41, 43, 45] {
            assert_eq!(w.stats.unit_total(p, stat, 0), 10, "stat {stat}");
            assert!(
                w.rest
                    .sent
                    .iter()
                    .any(|(_, b)| b == &[0x1D, stat as u8, 10]),
                "missing 0x1D for stat {stat}: {:?}",
                w.rest.sent
            );
        }
    }

    #[test]
    fn unequipping_plus_life_item_clamps_current_life_to_new_max() {
        let mut w = World::new();
        w.state.link_item_stats = true;
        w.state.equip_rules = true;
        let p = w.player;
        w.stats.unit_set(&mut w.hooks, p, 7, 100 << 8, 0);
        w.stats.unit_set(&mut w.hooks, p, 6, 100 << 8, 0);

        let g = w.cursor_item(crate::wiring::inventory::tests::CAP);
        let u = w.unit(g).unwrap();
        w.set_stat(u, 7, 50 << 8);
        assert_eq!(
            w.handle(&crate::wiring::inventory::tests::body(0x1A, g, 1)),
            Ok(0)
        );
        w.stats.unit_set(&mut w.hooks, p, 6, 150 << 8, 0);
        assert_eq!(w.stats.unit_total(p, 7, 0), 150 << 8);
        assert_eq!(w.stats.unit_total(p, 6, 0), 150 << 8);

        assert_eq!(
            w.handle(&crate::wiring::inventory::tests::unequip(1)),
            Ok(0)
        );
        assert_eq!(w.stats.unit_total(p, 7, 0), 100 << 8);
        assert_eq!(w.stats.unit_total(p, 6, 0), 100 << 8);
    }

    #[test]
    fn belt_scroll_charge_update_decrements_skill_quantity() {
        use crate::items::inventory::tables::InvBookRec;

        struct SkillQtyRest {
            inner: Rest,
            qty: i32,
        }
        impl MovePending for SkillQtyRest {
            fn send(&mut self, player: Owner, bytes: Vec<u8>) {
                self.inner.send(player, bytes)
            }
            fn has_used_skill(&self, _: Owner) -> bool {
                false
            }
        }
        impl InvRest for SkillQtyRest {
            fn item_active_on(&self, _: Guid, _: Owner) -> bool {
                false
            }
            fn own_contribution(&self, _: Guid, _: Owner, _: u16) -> i32 {
                0
            }
            fn one_or_two_handed(&self, _: Owner, _: Guid) -> bool {
                false
            }
            fn has_allowed_location(&self, _: Guid) -> bool {
                false
            }
            fn quiver_kind(&self, _: Guid) -> bool {
                false
            }
            fn player_data_4c(&self, _: Owner) -> u32 {
                0
            }
            fn player_data_50(&self, _: Owner) -> u32 {
                0
            }
            fn npc_talking(&self, _: Owner, _: Owner) -> bool {
                false
            }
            fn player_trade_gate(&self, _: Owner) -> Option<bool> {
                None
            }
            fn pos(&self, _: Owner) -> (i32, i32) {
                (0, 0)
            }
            fn set_pos(&mut self, _: Owner, _: i32, _: i32) {}
            fn gold_request(
                &self,
                _: Owner,
                _: usize,
            ) -> Option<(crate::items::ItemRequest, crate::wiring::economy::ItemSpawn)>
            {
                None
            }
            fn skill_quantity(&self, _: Owner, skill: i32) -> Option<i32> {
                (skill == 219).then_some(self.qty)
            }
            fn set_skill_quantity(&mut self, _: Owner, skill: i32, q: i32) {
                if skill == 219 {
                    self.qty = q;
                }
            }
        }

        let mut inv = inv_tables();
        inv.books = vec![InvBookRec {
            pspell: 2,
            scrollskill: 219,
            bookskill: 220,
            spellicon: 0,
        }];
        let mut w = World::with_tables(inv);
        w.state.equip_rules = true;
        let g = w.cursor_item(crate::wiring::inventory::tests::TSC);
        let me = w.me();
        let mut rest = SkillQtyRest {
            inner: Rest::default(),
            qty: 3,
        };
        let mut hooks = RespecHooks::default();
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
        let mut desk = InvDesk::new(&mut econ, &w.inv, &mut w.state, &mut rest);
        MovePending::charge_update(&mut desk, me, g);
        assert_eq!(rest.qty, 2);
    }
}
