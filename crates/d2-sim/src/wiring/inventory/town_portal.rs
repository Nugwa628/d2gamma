//! The item-use dispatcher on the inventory model (the `use_item_at` /
//! `use_item` seams) and the Town Portal entry.
//!
//! [`InvDesk::dispatch_use`] picks the entry n from the books row (`pSpell`,
//! extra = `BookSkill`) or the items row (`pSpell`), runs the first / second
//! use with item flag 0x4, and does the failure reset with S→C 0x7C on a
//! refused use. Entry 2 (Town Portal) is the portal cast, run whole by the
//! host that owns the objects and the path code
//! ([`LifecycleHooks::town_portal_cast`]: the action wiring's
//! `View::town_portal_cast`, with the pair made in the call). Without such
//! a host the desk runs the cast up to its town refusal and records a cast
//! that passes it as a request
//! ([`InvState::portal_requests`](super::InvState::portal_requests)) for
//! the host to take after the call. Its cost (the scroll's skill count
//! and consumption, a tome's charge) is the caller's (the item-move
//! handlers), paid only for a 1.
//!
//! Entry 3 (healing and mana potions) is the potion body
//! ([`InvDesk::use_entry3`]). The other entries keep their earlier
//! answers: stamina and rejuvenation (D2Gamma's own) potions and
//! identify on `use_item`, everything else on the rest
//! (their bodies are not settled).
//!
//! A mod game's item use functions (`docs/plans/mods/seams.md` MS7c) run
//! before D2Gamma's body: for an entry its item provider
//! [`has`](crate::items::provider::ItemProvider::has_use_fn), also one past
//! D2Gamma's 30, [`ItemProvider::use_fn`](crate::items::provider::ItemProvider::use_fn)
//! answers, with the desk as its [`UseHost`]; `None` runs D2Gamma's body.
//!
//! The game host runs the whole cast inside the call, and the call returns
//! the cast's own result, so a failed creation costs nothing. Only test
//! hosts use the request path, where the creation runs after the call and a
//! failed one still costs the use.

use super::{InvDesk, InvRest};
use crate::items::moves::{iflag, layouts, ty, Guid, MovePending, MoveUnits, Owner};
use crate::items::props::{self, PropCtx};
use crate::items::provider::{UseCall, UseHost};
use crate::items::tables::PropRec;
use crate::units::hooks::Sim;
use crate::units::lifecycle::LifecycleHooks;
use crate::units::UnitId;

/// Town Portal scroll and tome.
pub const SCROLL: [u8; 4] = *b"tsc ";
pub const TOME: [u8; 4] = *b"tbk ";

/// Entries of the use table (31 entries; the ones that have a body here).
pub mod entry {
    pub const IDENTIFY: u32 = 1;
    pub const TOWN_PORTAL: u32 = 2;
    pub const POTION: u32 = 3;
    pub const POTION_SIMPLE: u32 = 4;
    pub const PERCENT_RESTORE: u32 = 5;
    pub const REFRESH_BUFF: u32 = 6;
    pub const OPEN_CUBE: u32 = 7;
    pub const ADD_VALUE_STAT: u32 = 8;
    pub const TIMED_BUFF: u32 = 9;
    pub const CAST_FIREBALL_TARGET: u32 = 10;
    pub const CAST_FIREBALL_POS: u32 = 11;
    pub const COUNT: u32 = 31;
}

/// Pandemonium Finale: the cast's other refusal besides a town.
const LEVEL_FINALE: u32 = 136;
/// Sound 24 `notintown`, queued when the cast is refused.
const SOUND_NOT_IN_TOWN: u16 = 24;
/// Item flag 0x4: armed for use.
const ARMED: u32 = iflag::TARGETING;

impl<H: LifecycleHooks, R: InvRest + ?Sized> InvDesk<'_, '_, H, R> {
    /// The entry n of item `item` and the extra e (−1 unless a
    /// books row gives `BookSkill`); `None` for n < 1, or n ≥ 31 unless
    /// a mod game's item provider has a use function n.
    pub fn use_entry(&self, item: Guid) -> Option<(u32, i32)> {
        let rec = self.tables.item(self.record_of(item)?)?;
        let book_or_scroll = self.is_type(item, ty::BOOK) || self.is_type(item, ty::SCRO);
        let books = usize::try_from(self.spell(item))
            .ok()
            .and_then(|i| self.tables.books.get(i));
        let (n, e) = match books {
            Some(b) if book_or_scroll && b.pspell > 0 => (b.pspell, b.bookskill),
            _ => (rec.pspell, -1),
        };
        let rules = self.econ.hooks.rules();
        let modded = n > 0 && rules.items().is_some_and(|p| p.has_use_fn(n));
        let known = (1..entry::COUNT).contains(&n) || modded;
        known.then_some((n, e))
    }

    /// The dispatcher for player U using item I on target T at (x, y):
    /// true = used.
    pub fn dispatch_use(
        &mut self,
        player: Owner,
        item: Guid,
        target: Owner,
        x: i32,
        y: i32,
    ) -> bool {
        // Only unit types 0 and 1 may use items; the item must exist.
        if player.ty > 1 || self.item_unit(item).is_none() {
            return false;
        }
        // Find the use entry; items without one are not taken.
        let Some((n, e)) = self.use_entry(item) else {
            return false;
        };
        let armed = self.item_flags(item) & ARMED != 0;
        // First use: only entry 1 has a first word, and the entries a mod
        // game's use functions arm first. It arms the item (flag 0x4), sends
        // S→C 0x3F (the spell icon, the GUID, e) and returns 1, so nothing is
        // used yet.
        if !armed && (n == entry::IDENTIFY || self.mod_arms_first(n)) {
            let f = self.item_flags(item);
            self.set_item_flags(item, f | ARMED);
            if let Some(icon) = self.use_spell_icon(item) {
                self.send(player, layouts::use_stackable(icon, item, e as u16));
            }
            return false;
        }
        // Second use: arm the item. Entries without a second word are 12–30 only.
        let f = self.item_flags(item);
        self.set_item_flags(item, f | ARMED);
        let call = UseCall {
            entry: n,
            extra: e,
            player,
            item,
            target,
            x,
            y,
        };
        let r = match self.mod_use(&call) {
            Some(r) => r,
            None => self.builtin_use(&call),
        };
        if !r {
            self.use_failure_reset(player);
            self.send(player, layouts::item_used(Owner::ITEM, item));
        }
        r
    }

    /// The item's use entry is one a mod game's item provider answers
    /// ([`ItemProvider::has_use_fn`](crate::items::provider::ItemProvider::has_use_fn)):
    /// a used item of such an entry is consumed as a used scroll is.
    pub fn mod_use_entry(&self, item: Guid) -> bool {
        let Some((n, _)) = self.use_entry(item) else {
            return false;
        };
        let rules = self.econ.hooks.rules();
        rules.items().is_some_and(|p| p.has_use_fn(n))
    }

    /// Entry `n` is a mod game's use function that arms the item on its
    /// first use ([`ItemProvider::use_arms_first`](crate::items::provider::ItemProvider::use_arms_first)).
    fn mod_arms_first(&self, n: u32) -> bool {
        let rules = self.econ.hooks.rules();
        rules
            .items()
            .is_some_and(|p| p.has_use_fn(n) && p.use_arms_first(n))
    }

    /// A mod game's use function for the call's entry
    /// ([`ItemProvider::use_fn`](crate::items::provider::ItemProvider::use_fn));
    /// `None` without one, or when it leaves the entry to D2Gamma.
    fn mod_use(&mut self, call: &UseCall) -> Option<bool> {
        let rules = self.econ.hooks.rules().clone();
        let p = rules.items().filter(|p| p.has_use_fn(call.entry))?;
        p.use_fn(self, call)
    }

    /// D2Gamma's body of the call's entry: true = used. An entry past
    /// D2Gamma's (a mod game's use function that left it) is refused.
    fn builtin_use(&mut self, call: &UseCall) -> bool {
        let UseCall {
            entry: n,
            player,
            item,
            target,
            x,
            y,
            ..
        } = *call;
        let drinker = || {
            let who = if target.ty == Owner::MONSTER {
                target
            } else {
                player
            };
            self.unit_of(who)
        };
        match n {
            entry::IDENTIFY => self.use_identify(player, target, item),
            entry::TOWN_PORTAL => {
                let (r, item_message) = self.cast_town_portal(player);
                if item_message {
                    self.send(player, layouts::item_used(Owner::ITEM, item));
                }
                r
            }
            entry::POTION => drinker().is_some_and(|u| self.use_entry3(u, item)),
            entry::POTION_SIMPLE => drinker().is_some_and(|u| self.use_entry4(u, item)),
            entry::PERCENT_RESTORE => drinker().is_some_and(|u| self.use_entry5(u, item)),
            entry::REFRESH_BUFF => drinker().is_some_and(|u| self.use_entry6(u, item)),
            entry::OPEN_CUBE => self.open_cube_body(player, item),
            entry::ADD_VALUE_STAT => drinker().is_some_and(|u| self.use_entry8(u, item)),
            entry::TIMED_BUFF => drinker().is_some_and(|u| self.use_entry9(u, item)),
            entry::CAST_FIREBALL_TARGET | entry::CAST_FIREBALL_POS => {
                let Some(caster) = self.unit_of(player) else {
                    return false;
                };
                if self
                    .record_of(item)
                    .and_then(|r| self.tables.item(r))
                    .is_none()
                {
                    return false;
                }
                let tgt = (n == entry::CAST_FIREBALL_TARGET && target != Owner::item(item))
                    .then(|| self.unit_of(target))
                    .flatten();
                let (tx, ty) = if n == entry::CAST_FIREBALL_POS {
                    (x & 0xFFFF, y & 0xFFFF)
                } else {
                    (x, y)
                };
                let e = &mut *self.econ;
                let mut sim = Sim {
                    game: &mut *e.game,
                    units: &mut *e.units,
                    stats: &mut *e.stats,
                    data: e.data,
                };
                e.hooks
                    .cast_item_spell(&mut sim, caster, 47, 1, tgt, (tx, ty))
            }
            _ => false,
        }
    }

    /// The Town Portal cast: true = 1, and whether the cast's own S→C 0x7C
    /// for the item is due. On a cast host
    /// ([`LifecycleHooks::town_portal_cast`]) the whole cast; else up to its
    /// town refusal, the rest requested (module doc).
    fn cast_town_portal(&mut self, player: Owner) -> (bool, bool) {
        let Some(p) = self.unit_of(player).filter(|_| player.is_player()) else {
            return (false, false);
        };
        if let Some((r, item_message)) = self.town_portal_cast_hook(p) {
            return (r != 0, item_message);
        }
        let level = self
            .econ
            .game
            .lists
            .unit(p)
            .and_then(|e| e.room())
            .and_then(|r| self.econ.hooks.room_level(self.econ.game, r));
        if self.in_town(player) || level == Some(LEVEL_FINALE) {
            let _ = crate::units::sound::queue_sound(self.econ.game, p, SOUND_NOT_IN_TOWN, Some(p));
            return (false, false);
        }
        self.state.portal_requests.push(p);
        (true, false)
    }

    /// The cast on the hooks with the call's units and game seed
    /// ([`LifecycleHooks::town_portal_cast`]); `None`: no cast host.
    fn town_portal_cast_hook(&mut self, player: UnitId) -> Option<(u32, bool)> {
        let e = &mut *self.econ;
        let mut sim = Sim {
            game: &mut *e.game,
            units: &mut *e.units,
            stats: &mut *e.stats,
            data: e.data,
        };
        e.hooks
            .town_portal_cast(&mut sim, &mut e.fields.seed, player)
    }

    /// The spell icon byte of a book or scroll (its books
    /// row), else the items record's `spellicon`.
    fn use_spell_icon(&self, item: Guid) -> Option<u8> {
        if self.is_type(item, ty::BOOK) || self.is_type(item, ty::SCRO) {
            let row = usize::try_from(self.spell(item)).ok()?;
            return self.tables.books.get(row).map(|b| b.spellicon);
        }
        Some(self.tables.item(self.record_of(item)?)?.spellicon)
    }

    /// Failure reset: every item of the
    /// player's inventory list with flag 0x4 loses it, each with S→C 0x3F
    /// (`3F FF`, GUID, `FF FF`).
    pub(super) fn use_failure_reset(&mut self, player: Owner) {
        let Some(items) = self
            .unit_of(player)
            .and_then(|p| self.state.inventories.get(&p))
            .map(|i| i.items().to_vec())
        else {
            return;
        };
        for u in items {
            let g = self.guid_of(u);
            let f = self.item_flags(g);
            if f & ARMED != 0 {
                self.set_item_flags(g, f & !ARMED);
                self.send(player, layouts::use_stackable(0xFF, g, 0xFFFF));
            }
        }
    }

    /// The item is a Town Portal scroll.
    pub fn is_portal_scroll(&self, item: Guid) -> bool {
        self.item_code(item) == Some(SCROLL)
    }

    fn record_of(&self, item: Guid) -> Option<usize> {
        let i = self.item_unit(item)?;
        self.state.items.get(&i).map(|d| d.record)
    }

    fn item_code(&self, item: Guid) -> Option<[u8; 4]> {
        self.tables.item(self.record_of(item)?).map(|r| r.code)
    }

    /// Item skill: a book's books `bookskill`, a scroll's `scrollskill`,
    /// else −1. No books row reads −1.
    pub fn book_item_skill(&self, item: Guid) -> i32 {
        let row = usize::try_from(self.spell(item))
            .ok()
            .and_then(|i| self.tables.books.get(i));
        match (self.primary_type(item), row) {
            (t, Some(b)) if t == ty::BOOK => b.bookskill,
            (t, Some(b)) if t == ty::SCRO => b.scrollskill,
            _ => -1,
        }
    }

    /// The Town Portal uses since the last call, by player unit.
    pub fn take_portal_requests(&mut self) -> Vec<UnitId> {
        std::mem::take(&mut self.state.portal_requests)
    }

    /// The walks to ground items since the last call (player, item,
    /// cursor flag).
    pub fn take_item_walks(&mut self) -> Vec<(UnitId, UnitId, bool)> {
        std::mem::take(&mut self.state.item_walks)
    }

    /// Whether `unit` was placed on the ground since the last
    /// [`Self::take_dropped`] (unit flag 0x1000), without taking.
    pub fn was_dropped(&self, unit: UnitId) -> bool {
        self.state.dropped.contains(&unit)
    }

    /// The items placed on the ground since the last call
    /// ([`InvState::dropped`](super::InvState::dropped)).
    pub fn take_dropped(&mut self) -> std::collections::BTreeSet<UnitId> {
        std::mem::take(&mut self.state.dropped)
    }
}

/// The desk as a mod game's item use function sees it (MS7c).
impl<H: LifecycleHooks, R: InvRest + ?Sized> UseHost for InvDesk<'_, '_, H, R> {
    fn unit_of(&self, owner: Owner) -> Option<UnitId> {
        InvDesk::unit_of(self, owner)
    }
    fn item_record(&self, item: Guid) -> Option<usize> {
        self.record_of(item)
    }
    fn item_code(&self, item: Guid) -> Option<[u8; 4]> {
        InvDesk::item_code(self, item)
    }
    fn item_level_req(&self, item: Guid, player: UnitId) -> i32 {
        self.item_unit(item)
            .map_or(0, |i| self.item_level_requirement(i, Some(player)))
    }
    fn apply_property(&mut self, item: Guid, mode: u8, rec: &PropRec) -> bool {
        let Some(u) = self.item_unit(item) else {
            return false;
        };
        let r = self.econ.with_item(u, |s| {
            let mut ctx = PropCtx::item(mode);
            props::apply_property(s.tables, s.item, &mut ctx, rec);
        });
        r.is_ok()
    }
    fn send_item_stat(&mut self, player: Owner, item: Guid, stat: u16) {
        MovePending::send_item_stat(self, player, item, stat)
    }
    fn warp_to_level(&mut self, player: UnitId, level: u32, tile: u32) {
        self.econ.hooks.request_act_change(player, level, tile);
    }
    fn spawn_monster(&mut self, near: UnitId, class: u32, mode: u8) -> Option<UnitId> {
        let e = &mut *self.econ;
        let mut sim = Sim {
            game: &mut *e.game,
            units: &mut *e.units,
            stats: &mut *e.stats,
            data: e.data,
        };
        e.hooks
            .spawn_near(&mut sim, &mut e.fields.seed, near, class, mode)
    }
    fn spawn_object(&mut self, near: UnitId, class: u32, mode: u8) -> Option<UnitId> {
        let e = &mut *self.econ;
        let mut sim = Sim {
            game: &mut *e.game,
            units: &mut *e.units,
            stats: &mut *e.stats,
            data: e.data,
        };
        e.hooks
            .spawn_object_near(&mut sim, &mut e.fields.seed, near, class, mode)
    }
    fn respec(&mut self, player: Owner) {
        MovePending::reset_skills_stats(self, player)
    }
    fn stat(&self, unit: UnitId, stat: u16, layer: u16) -> i32 {
        self.econ.stats.unit_total(unit, stat, layer)
    }
    fn set_stat(&mut self, unit: UnitId, stat: u16, layer: u16, value: i32) {
        let s = &mut *self.econ.stats;
        s.unit_set(&mut *self.econ.hooks, unit, stat, value, layer);
    }
    fn roll(&mut self, unit: UnitId, n: i32) -> u32 {
        self.econ.units.get_mut(unit).map_or(0, |r| r.seed.roll(n))
    }
    fn tables(&self) -> Option<&crate::items::ItemTables> {
        Some(self.econ.tables)
    }
    fn item_quality(&self, item: Guid) -> Option<u8> {
        let u = self.item_unit(item)?;
        self.econ.items.get(u).map(|i| i.quality)
    }
    fn unit_query(&self) -> Option<&dyn crate::rules::UnitQuery> {
        Some(&*self.econ)
    }
}
