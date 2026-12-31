//! A mod game's item overrides (`docs/plans/mods/seams.md` MS7).
//!
//! **Property functions (MS7a).** Every property record an item gets
//! (affixes, quality rows, gems and runes, uniques, sets, runewords, craft
//! lists) runs the seven slots of its `properties` row; each slot names a
//! property function by id. For a slot whose function the provider
//! [`has`](ItemProvider::has_property_fn), [`ItemProvider::property_fn`]
//! runs first, also for ids D2Gamma has no function for; `None` runs
//! D2Gamma's own function. A slot whose function neither side knows ends
//! the row, as an empty slot does. Slot 0's result is the `prev` value the
//! later slots of the record see.
//!
//! The provider works on the item through [`PropHost`]: the same stat
//! writer D2Gamma's functions use (the stat's value shift, the target list
//! of the current mode, a foreign owner such as the player for set
//! bonuses) and the item seed for draws. It must stay deterministic: no
//! I/O, no clock, no floats in game state, draws only from the item seed.
//!
//! **Item events (MS7b).** Skills and item properties register event
//! handlers on a unit (on hit, on getting hit, on a kill, ...); each names
//! an event function by id. When a handler runs, a function the provider
//! [`has`](ItemProvider::has_event_fn) runs first through
//! [`ItemProvider::event_fn`], also for ids D2Gamma has no function for;
//! `None` runs D2Gamma's own (`combat::events::call`). The function gets the
//! game as a [`SkillHost`] (the same view a mod game's skill bodies get),
//! the handler's call and the event's damage record when there is one.
//!
//! **Stat callbacks (MS7e).** For a callback-enabled stat, the provider
//! runs before the server callback when `has_stat_callback` answers its
//! id. `Some(())` replaces the callback; `None` runs D2Gamma's item event
//! registration, skill updates and vital rescaling. The event carries
//! the owner, propagation unit, stat/layer key and old/new total. The
//! total is already stored; hooks must avoid recursive writes to their
//! triggering stat and keep all writes deterministic.
//!
//! **Item use (MS7c).** An item's use function (`pSpell` of its items row,
//! or of its books row for tomes and scrolls) runs when a player uses the
//! item. For an id the provider [`has`](ItemProvider::has_use_fn),
//! [`ItemProvider::use_fn`] runs first, also for ids past D2Gamma's 30
//! (such an item then counts as usable); `None` runs D2Gamma's own body.
//! Identify keeps its two steps (the first use arms the item); the
//! provider runs on the second, as for an entry it marks
//! [`ItemProvider::use_arms_first`] (an item used on another item). The
//! function works through [`UseHost`]: the units' stats and the items,
//! property records on a target item, and the actions an item may start
//! (a warp, a monster or object, a skill and stat reset), and answers
//! whether the item was used: a refused use gets D2Gamma's failure reset;
//! a used item is consumed by the item-move handler as a used scroll is
//! (a tome loses a charge instead).
//!
//! **Item generation (MS7d).** Creating an item picks its quality, then
//! runs that quality's routine (affixes, a unique or set row, a quality
//! row). For a quality the provider [`has`](ItemProvider::has_quality_fn),
//! [`ItemProvider::quality_fn`] runs first, also for qualities past
//! D2Gamma's (a request names one, `ItemRequest::quality`); `None` runs
//! D2Gamma's routine, and a quality neither side knows creates no item.
//! The routine works on the new item through [`GenHost`]: draws on the
//! item seed, D2Gamma's property path for property records. After it the
//! item is finished as D2Gamma's are (the ethereal roll, automagic affixes;
//! sockets only for low, normal and superior items). A charm whose affix
//! rolls find nothing is a fatal creation error unless the provider
//! [`keeps`](ItemProvider::keeps_charm_without_affix) it.
//!
//! The provider comes from the game's rules, which the item tables carry
//! ([`ItemTables::rules`]): every path that creates an item or applies
//! properties reads the item tables, in the server and in the client's
//! item views alike.

use std::fmt::Debug;

use super::item_rules::{ItemMove, MoveView, Requirement, RequirementView, RunewordItem};
use super::tables::{ItemTables, PropRec};
use super::{ItemRequest, ItemStats};
use crate::combat::events::EventCall;
use crate::combat::DamageRecord;
use crate::items::moves::{Guid, Owner};
use crate::rules::SkillHost;
use crate::stats::{CallbackEvent, StatHost, StatLists};
use crate::units::UnitId;

/// A mod game's item overrides (MS7). Every method's default leaves
/// D2Gamma's behaviour.
pub trait ItemProvider: Send + Sync + Debug {
    /// The provider answers property function `func`.
    fn has_property_fn(&self, func: u8) -> bool {
        let _ = func;
        false
    }
    /// Runs property function `call.func` for one slot (only asked for a
    /// function [`ItemProvider::has_property_fn`] answers); returns the
    /// function's result (slot 0's becomes the record's `prev`), or
    /// `None` to run D2Gamma's function for that id.
    fn property_fn(&self, host: &mut dyn PropHost, call: &PropCall) -> Option<i32> {
        let _ = (host, call);
        None
    }
    /// The provider answers event function `func`.
    fn has_event_fn(&self, func: i32) -> bool {
        let _ = func;
        false
    }
    /// Runs event function `func` for one handler (only asked for a
    /// function [`ItemProvider::has_event_fn`] answers): `call` holds the
    /// event, the handler's unit (H), the other unit (O), the registered
    /// key and level; `record` the event's damage record, if any. Returns
    /// 1 when it acted, 0 when not, or `None` to run D2Gamma's function for
    /// that id.
    fn event_fn(
        &self,
        w: &mut dyn SkillHost,
        func: i32,
        call: &EventCall<UnitId>,
        record: Option<&mut DamageRecord>,
    ) -> Option<i32> {
        let _ = (w, func, call, record);
        None
    }
    /// Answers callbacks for stat `stat`. Its loaded row must enable
    /// `fCallback` and its unit list must have a value callback.
    fn has_stat_callback(&self, stat: u16) -> bool {
        let _ = stat;
        false
    }
    /// Runs after the changed total is stored. `Some(())` replaces the
    /// server callback; `None` falls through. Use `host` for writes that
    /// may notify other callbacks. Do not recursively write this stat.
    fn stat_callback(
        &self,
        lists: &mut StatLists,
        host: &mut dyn StatHost,
        event: &CallbackEvent,
    ) -> Option<()> {
        let _ = (lists, host, event);
        None
    }
    /// The provider answers item use function `entry`.
    fn has_use_fn(&self, entry: u32) -> bool {
        let _ = entry;
        false
    }
    /// Runs item use function `call.entry` (only asked for an entry
    /// [`ItemProvider::has_use_fn`] answers): `Some(true)` when the item
    /// was used, `Some(false)` when the use is refused, `None` to run
    /// D2Gamma's body for that entry.
    fn use_fn(&self, host: &mut dyn UseHost, call: &UseCall) -> Option<bool> {
        let _ = (host, call);
        None
    }
    /// Use function `entry` takes two uses, as identify does: the first
    /// arms the item (the cursor then picks a target) and
    /// [`ItemProvider::use_fn`] runs on the second. Only asked for an
    /// entry [`ItemProvider::has_use_fn`] answers. Default: one use.
    fn use_arms_first(&self, entry: u32) -> bool {
        let _ = entry;
        false
    }
    /// The bonus tiers of a set item that are active (bit k: the item's
    /// partial list k, `SET_STATES[k]`) when the owner wears the set
    /// pieces of `worn` (bit n: the piece in set slot n, this item's own
    /// bit included). `setitem` is the item's `setitems` row. `None`: the
    /// row's `add func` decides, as in D2Gamma.
    fn set_tiers(&self, t: &ItemTables, setitem: usize, worn: u32) -> Option<u32> {
        let _ = (t, setitem, worn);
        None
    }
    /// The provider answers quality `quality` (`items::q`).
    fn has_quality_fn(&self, quality: u8) -> bool {
        let _ = quality;
        false
    }
    /// Runs the routine of `quality` on a new item (only asked for a
    /// quality [`ItemProvider::has_quality_fn`] answers; the item already
    /// has that quality): `Some(true)` when the item is made,
    /// `Some(false)` when the creation fails (no item), `None` to run
    /// D2Gamma's routine for that quality.
    fn quality_fn(&self, host: &mut dyn GenHost, quality: u8, rq: &ItemRequest) -> Option<bool> {
        let _ = (host, quality, rq);
        None
    }
    /// The ethereal roll of a new item of `quality`, asked after its
    /// quality routine (for every item; the engine's own roll is for item
    /// formats from 100): `Some(true)` makes the item ethereal (the engine
    /// sets the flag; the provider changes the stats it wants through
    /// `host` first), `Some(false)` keeps it plain, `None` runs the
    /// engine's roll.
    fn ethereal_roll(&self, host: &mut dyn GenHost, quality: u8, rq: &ItemRequest) -> Option<bool> {
        let _ = (host, quality, rq);
        None
    }
    /// The sockets of a new item of `quality`, asked after the ethereal
    /// roll (for every item; the engine's own roll is for low, normal and
    /// superior items): `Some(n)` gives it `n` sockets (none for `n` ≤ 0),
    /// `None` runs the engine's roll.
    fn socket_roll(&self, host: &mut dyn GenHost, quality: u8, rq: &ItemRequest) -> Option<i32> {
        let _ = (host, quality, rq);
        None
    }
    /// Whether a charm whose affix rolls find no affix is still made, with
    /// no affix (the charm routine of the normal quality). Default: the
    /// creation fails ([`super::Fatal::Charm`]).
    fn keeps_charm_without_affix(&self) -> bool {
        false
    }
    /// The runeword a socketed item forms
    /// ([`super::item_rules::runeword_for`], asked for every match):
    /// `Some(Some(row))` the runes row, `Some(None)` none, `None` the
    /// engine's match.
    fn runeword(&self, t: &ItemTables, item: &RunewordItem<'_>) -> Option<Option<usize>> {
        let _ = (t, item);
        None
    }
    /// Whether a unit meets an item's requirements (to use it, to wear
    /// it; a hireling's too): `Some(ok)` replaces the engine's answer
    /// (`req.engine`), `None` keeps it.
    fn requirements(&self, h: &dyn RequirementView, req: &Requirement) -> Option<bool> {
        let _ = (h, req);
        None
    }
    /// Whether a player's item message may run (asked before the
    /// engine's checks): `false` refuses it (result 0, nothing moves, as
    /// a failed requirement); the hook may tell the client through `h`.
    fn may_move(&self, h: &mut dyn MoveView, mv: &ItemMove<'_>) -> bool {
        let _ = (h, mv);
        true
    }
}

/// One item use, as an item use function sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UseCall {
    /// The use function id (`pSpell`).
    pub entry: u32,
    /// The books row's `BookSkill`, −1 without one.
    pub extra: i32,
    /// The player using the item.
    pub player: Owner,
    /// The item.
    pub item: Guid,
    /// The target: the item itself when used from the grid, the player,
    /// or another item (identify).
    pub target: Owner,
    /// The point of a use at a point; 0 otherwise.
    pub x: i32,
    pub y: i32,
}

/// The game as an item use function sees it.
pub trait UseHost {
    /// The unit of a type and GUID.
    fn unit_of(&self, owner: Owner) -> Option<UnitId>;
    /// The item's row in the combined items array.
    fn item_record(&self, item: Guid) -> Option<usize>;
    /// The item's code (`code` of its items row).
    fn item_code(&self, item: Guid) -> Option<[u8; 4]>;
    /// The item's level requirement for `player` (its items row, quality,
    /// affixes and stat 92, as the equip test reads it); 0 for no such
    /// item.
    fn item_level_req(&self, item: Guid, player: UnitId) -> i32 {
        let _ = (item, player);
        0
    }
    /// Applies a property record to the item's own list in `mode`
    /// (`props::mode`), as item generation does: draws on the item seed,
    /// the stat's value shift. `false`: no such item, nothing applied.
    fn apply_property(&mut self, item: Guid, mode: u8, rec: &PropRec) -> bool {
        let _ = (item, mode, rec);
        false
    }
    /// Sends the item's base stat `stat` to `player`'s client (S→C 0x3E),
    /// after the use changed it.
    fn send_item_stat(&mut self, player: Owner, item: Guid, stat: u16) {
        let _ = (player, item, stat);
    }
    /// Moves `player` to level `level`, arriving at its tile `tile` (the
    /// warp tile index; 0 for the level's default): run after the use
    /// returns, as a quest's warp is.
    fn warp_to_level(&mut self, player: UnitId, level: u32, tile: u32) {
        let _ = (player, level, tile);
    }
    /// A monster of `class` (a `monstats` row) in `mode`, created near
    /// `near` on the game seed; `None` when none is created.
    fn spawn_monster(&mut self, near: UnitId, class: u32, mode: u8) -> Option<UnitId> {
        let _ = (near, class, mode);
        None
    }
    /// An object of `class` (an `objects` row) in `mode`, created at
    /// `near`'s position and room; `None` when none is created.
    fn spawn_object(&mut self, near: UnitId, class: u32, mode: u8) -> Option<UnitId> {
        let _ = (near, class, mode);
        None
    }
    /// Resets `player`'s skills and stats, as a Token of Absolution does
    /// (the game's own reset, with a mod's reset hook when it has one).
    fn respec(&mut self, player: Owner) {
        let _ = player;
    }
    /// A unit's stat total on `layer`.
    fn stat(&self, unit: UnitId, stat: u16, layer: u16) -> i32;
    /// Sets a unit's base stat on `layer`.
    fn set_stat(&mut self, unit: UnitId, stat: u16, layer: u16, value: i32);
    /// A draw in `0..n` on the unit's seed (0 for n ≤ 0 or no unit).
    fn roll(&mut self, unit: UnitId, n: i32) -> u32;
    /// The game's item tables (item types, rows); `None` from a host
    /// without them.
    fn tables(&self) -> Option<&ItemTables> {
        None
    }
    /// The item's quality (`items::q`); `None` for no such item.
    fn item_quality(&self, item: Guid) -> Option<u8> {
        let _ = item;
        None
    }
    /// The unit facts every world host answers ([`crate::rules::UnitQuery`]);
    /// `None` from a host that has none.
    fn unit_query(&self) -> Option<&dyn crate::rules::UnitQuery> {
        None
    }
}

/// One slot of a property record, as a property function sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PropCall {
    /// The slot's function id.
    pub func: u8,
    /// The property mode (`props::mode`: affix, quality row, gem, ...).
    pub mode: u8,
    /// The record: `properties` row, `param`, `min`, `max`.
    pub rec: PropRec,
    /// The slot's `set` column: the stat is set instead of added.
    pub set: bool,
    /// The slot's stat id.
    pub stat: u16,
    /// The slot's `val` column.
    pub val: u16,
    /// Slot 0's result for later slots of the record; 0 in slot 0.
    pub prev: i32,
}

/// The item a property function writes, and the writer D2Gamma's own
/// functions use.
pub trait PropHost {
    /// The game's item tables.
    fn tables(&self) -> &ItemTables;
    /// The item's row in the combined items array.
    fn record(&self) -> usize;
    /// The item level properties read (`ilvl`, or the level a quality sets).
    fn item_level(&mut self) -> i32;
    /// The item's quality (`items::q`).
    fn quality(&self) -> u8;
    /// `min` if equal, else a roll in `min..=max` on the item seed
    /// (`props::roll_value`).
    fn roll(&mut self, min: i32, max: i32) -> i32;
    /// Adds (or with `set`, sets) `value` shifted by the stat's
    /// `valshift` in the mode's target list (the item's own, or the
    /// foreign owner's); returns `value`, or 0 when nothing was written
    /// (value 0, or a stat past `itemstatcost`).
    fn add_stat(&mut self, set: bool, stat: u16, layer: u16, value: i32) -> i32;
    /// Adds (or with `set`, sets) `value` as it is in the mode's target
    /// list: no value shift, no stat range test, and a 0 is written like
    /// any other value. A host without raw writes writes nothing.
    fn write_raw(&mut self, set: bool, stat: u16, layer: u16, value: i32) {
        let _ = (set, stat, layer, value);
    }
    /// The value of `stat` on `layer` in the mode's target list (the
    /// item's own, or the foreign owner's); 0 when it has none.
    fn target_stat(&mut self, stat: u16, layer: u16) -> i32 {
        let _ = (stat, layer);
        0
    }
    /// The item's own stats (base values and lists).
    fn item_stats(&mut self) -> &mut dyn ItemStats;
}

/// A new item as a mod game's quality routine sees it.
pub trait GenHost {
    /// The game's item tables.
    fn tables(&self) -> &ItemTables;
    /// The item's row in the combined items array.
    fn record(&self) -> usize;
    /// The item level (`ilvl`, at least 1).
    fn item_level(&mut self) -> i32;
    /// A draw in `0..n` on the item seed (0 for n ≤ 0).
    fn roll(&mut self, n: i32) -> u32;
    /// Sets the item's file index (the row of its quality's table: a
    /// unique, a set item, a quality row; −1 for none).
    fn set_file_index(&mut self, index: i32);
    /// Applies a property record to the item's own list in `mode`
    /// (`props::mode`), as D2Gamma's routines do (`props::apply_property`).
    fn apply_property(&mut self, mode: u8, rec: &PropRec);
    /// The item's own stats (base values and lists).
    fn item_stats(&mut self) -> &mut dyn ItemStats;
}
