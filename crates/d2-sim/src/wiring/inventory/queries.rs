//! The item queries and socket effects that the inventory seams answer
//! from d2-sim's own state: the item tables, the item store, the stat
//! lists, the unit records and the inventory state. The [`InvRest`]
//! methods of the same names are no longer asked by [`InvDesk`].
//! Nothing here decides a rule: the rules are `items::inventory`'s and
//! `items::props`'s; this file gathers their inputs.

use super::{InvDesk, InvError, InvRest};
use crate::items::affixes::affix;
use crate::items::inventory::{level_requirement, AffixReq, LevelReqItem, LevelReqUnit};
use crate::items::recharge::{self, Recharged};
use crate::items::{props, replenish_timer_at, stat};
use crate::stats::{key_layer, key_stat};
use crate::units::lifecycle::LifecycleHooks;
use crate::units::record::flags2;
use crate::units::{UnitId, UnitType};

/// Stat 92 `item_levelreq`.
pub const STAT_LEVELREQ: u16 = 92;
/// Stat 97 `item_nonclassskill`.
pub const STAT_NONCLASSSKILL: u16 = 97;
/// Stat 107 `item_singleskill`.
pub const STAT_SINGLESKILL: u16 = 107;
/// Entries the extended-list read copies per stat (at most 64).
const MAX_ENTRIES: usize = 64;
/// Item timer event 3: replenish.
const EVENT_REPLENISH: u32 = 3;

impl<H: LifecycleHooks, R: InvRest + ?Sized> InvDesk<'_, '_, H, R> {
    /// The items class of an item unit (its item data's record).
    pub(super) fn class_of(&self, u: UnitId) -> Option<usize> {
        self.econ.items.get(u).map(|i| i.record)
    }

    /// Two-handed: items `2handed` ≠ 0.
    pub fn is_two_handed(&self, u: UnitId) -> bool {
        self.class_of(u)
            .and_then(|r| self.tables.item(r))
            .is_some_and(|r| r.twohanded != 0)
    }

    /// Ammo type: the primary type's itemtypes `shoots`
    /// (a bow shoots arrows), as an itemtypes row (−1: the link's miss value, which
    /// no equivalence test matches). `None`: no item record or type row, or
    /// `shoots` 0 (blank: row 0 is `None`, and only launchers have a
    /// non-zero link), so the ammo pairing never pairs two
    /// non-launchers.
    pub fn ammo_of(&self, u: UnitId) -> Option<i16> {
        let r = self.class_of(u)?;
        let shoots = self.econ.tables.itype_of(r)?.shoots;
        (shoots != 0).then_some(shoots as i16)
    }

    /// Book / scroll spell: the item's spell index (suffix slot
    /// 0). 0 without item data.
    pub fn spell_of(&self, u: UnitId) -> i32 {
        self.econ.items.get(u).map_or(0, |i| i32::from(i.suffix[0]))
    }

    /// The unit the level requirement is computed for: class, whether it is a
    /// player, unit flag 0x2000000.
    pub fn level_req_unit(&self, unit: UnitId) -> Option<LevelReqUnit> {
        let r = self.econ.units.get(unit)?;
        Some(LevelReqUnit {
            class: r.class,
            player: r.ty == UnitType::Player,
            expansion: r.flags2 & flags2::EXPANSION != 0,
        })
    }

    /// The entries of `stat` in the item's extended stat list
    /// (at most 64, list order) as (layer, value); a plain
    /// list or none gives none.
    pub(super) fn extended_entries(&self, u: UnitId, s: u16) -> Vec<(u16, i32)> {
        let stats = &*self.econ.stats;
        let Some(l) = stats.unit_list(u).filter(|&l| stats.is_extended(l)) else {
            return Vec::new();
        };
        stats
            .full_entries(l)
            .into_iter()
            .filter(|&(k, _)| key_stat(k) == s)
            .map(|(k, v)| (key_layer(k), v))
            .take(MAX_ENTRIES)
            .collect()
    }

    /// Everything the level requirement reads of `u`: the item's affix rows
    /// (prefixes and suffixes; id 0 or unknown: none), the
    /// set / unique `lvl req` of the file index, the version, items
    /// `levelreq`, the items of the item's own inventory (recursive), the
    /// skills of stats 107 and 97 (skill ids ≥ the skills count skipped)
    /// and stat 92. No item data → quality 2 and nothing else.
    pub fn level_req_item(&self, u: UnitId) -> LevelReqItem {
        let Some(it) = self.econ.items.get(u) else {
            return LevelReqItem {
                quality: 2,
                ..LevelReqItem::default()
            };
        };
        let t = self.econ.tables;
        let aff = |id: u16| {
            affix(t, id).map(|a| AffixReq {
                levelreq: a.levelreq,
                class: a.class,
                classlevelreq: a.classlevelreq,
            })
        };
        let row = usize::try_from(it.file_index).ok();
        let skill = |layer: u16| t.skills.get(usize::from(layer));
        LevelReqItem {
            quality: it.quality,
            automagic: aff(it.auto_affix),
            prefixes: it.prefix.map(aff),
            suffixes: it.suffix.map(aff),
            set_lvlreq: row.and_then(|i| t.setitems.get(i)).map_or(0, |s| s.lvl_req),
            unique_lvlreq: row.and_then(|i| t.uniques.get(i)).map(|r| r.lvl_req),
            version: it.format,
            class_levelreq: self
                .tables
                .item(it.record)
                .map_or(0, |r| i32::from(r.levelreq)),
            fillers: self
                .state
                .inventories
                .get(&u)
                .map(|inv| {
                    inv.items()
                        .iter()
                        .map(|&f| self.level_req_item(f))
                        .collect()
                })
                .unwrap_or_default(),
            single_skills: self
                .extended_entries(u, STAT_SINGLESKILL)
                .into_iter()
                .filter_map(|(l, _)| skill(l).map(|s| s.reqlevel))
                .collect(),
            nonclass_skills: self
                .extended_entries(u, STAT_NONCLASSSKILL)
                .into_iter()
                .filter_map(|(l, _)| skill(l).map(|s| (s.reqlevel, i32::from(s.charclass))))
                .collect(),
            stat_levelreq: self.econ.stats.unit_total(u, STAT_LEVELREQ, 0),
        }
    }

    /// The item level requirement of `item` for `unit` (none: no unit given, or
    /// no unit record).
    pub fn item_level_requirement(&self, item: UnitId, unit: Option<UnitId>) -> i32 {
        let who = unit.and_then(|u| self.level_req_unit(u));
        level_requirement(&self.level_req_item(item), who.as_ref())
    }

    /// Socket filler properties on a filler just linked into `target`: the
    /// filler's gems row and the target's apply type (items
    /// `gemapplytype`: weapon, armor/helm or shield); the properties land in the filler's own list.
    pub fn apply_filler_properties(&mut self, filler: UnitId, target: UnitId) {
        let apply = self
            .class_of(target)
            .and_then(|r| self.econ.tables.item(r))
            .map_or(0, |r| r.gemapplytype);
        // A rune's mode 5 passes the socketed item as the extra unit.
        if let Err(e) = self.econ.with_item(filler, |s| {
            let mut on = s.unit_stats(target);
            props::apply_socket_filler_into(s.tables, s.item, apply, Some(&mut on))
        }) {
            self.state.errors.push(InvError::Economy(e));
        }
        // The filler's root list (not its property list) is
        // attached under the target, so the filler keeps its own properties
        // and the target's totals include them.
        if let Some(l) = self.econ.stats.unit_list(filler) {
            self.econ
                .stats
                .equip(&mut *self.econ.hooks, target, Some(l), false, true);
        }
        self.sync_in();
    }

    /// The runeword step of a socket fill on `target`:
    /// the runeword record that matches the target's inventory, then
    /// its properties (a `server` row needs the expansion flag; a target that
    /// already has a runeword list is left as is), then the replenish
    /// timers (event 3 when not scheduled).
    /// True when the runeword properties ran. The `server` gate decides
    /// the expansion question.
    pub fn activate_runeword_on(&mut self, target: UnitId) -> bool {
        self.socket_runeword(target).0
    }

    /// The socket count (stat 194) and the filler class ids of `target`'s
    /// inventory in insertion order: the inputs of the runeword match.
    fn runeword_inputs(&self, target: UnitId) -> (u8, Vec<usize>) {
        let fillers = self
            .state
            .inventories
            .get(&target)
            .map(|inv| {
                inv.items()
                    .iter()
                    .filter_map(|&f| self.class_of(f))
                    .collect()
            })
            .unwrap_or_default();
        let sockets = self.econ.stats.unit_total(target, stat::NUMSOCKETS, 0) as u8;
        (sockets, fillers)
    }

    /// Whether `target` still matches a runeword row.
    pub fn runeword_matches(&self, target: UnitId) -> bool {
        let Some(it) = self.econ.items.get(target) else {
            return false;
        };
        let (sockets, fillers) = self.runeword_inputs(target);
        self.runeword_of(target, it.record, it.quality, sockets, &fillers)
            .is_some()
    }

    /// The runes row `target` forms ([`crate::items::item_rules::runeword_for`]).
    fn runeword_of(
        &self,
        target: UnitId,
        record: usize,
        quality: u8,
        sockets: u8,
        fillers: &[usize],
    ) -> Option<usize> {
        let stat = |s| self.econ.stats.unit_total(target, s, 0);
        let item = crate::items::item_rules::RunewordItem {
            record,
            quality,
            sockets,
            fillers,
            stat: &stat,
        };
        crate::items::item_rules::runeword_for(self.econ.tables, &item)
    }

    /// [`InvDesk::activate_runeword_on`], then the recharge
    /// that the socket fill runs after the timers
    /// whenever a runeword row matched. Returns (runeword ran, the
    /// recharged charged skills for the S→C 0x3E that follows).
    pub fn socket_runeword(&mut self, target: UnitId) -> (bool, Vec<Recharged>) {
        let Some(it) = self.econ.items.get(target) else {
            return (false, Vec::new());
        };
        let (sockets, fillers) = self.runeword_inputs(target);
        let Some(row) = self.runeword_of(target, it.record, it.quality, sockets, &fillers) else {
            return (false, Vec::new());
        };
        let ladder = self.econ.fields.ladder;
        let scheduled = self
            .econ
            .game
            .timers
            .unit_timers(target)
            .into_iter()
            .any(|id| {
                self.econ
                    .game
                    .timers
                    .event(id)
                    .is_some_and(|(e, _, _)| u32::from(e) == EVENT_REPLENISH)
            });
        let frame = self.econ.game.frame as u32;
        let rate = self.econ.game.tick_rate;
        // Runeword properties: I is the filler just inserted (the last
        // of the socketed item's inventory list), O the socketed item.
        let Some(filler) = self
            .state
            .inventories
            .get(&target)
            .and_then(|inv| inv.items().last().copied())
        else {
            return (false, Vec::new());
        };
        let ran = self.econ.with_item(filler, |s| {
            let mut socketed = s.unit_stats(target);
            props::activate_runeword(s.tables, s.item, &mut socketed, row, ladder)
        });
        let ran = ran.and_then(|ran| {
            if !ran {
                return Ok((false, None));
            }
            if let Some(i) = self.econ.items.get_mut(target) {
                i.flags |= crate::items::flag::RUNEWORD;
            }
            self.econ.with_item(target, |s| {
                (
                    true,
                    replenish_timer_at(&s.item.stats, scheduled, frame, rate),
                )
            })
        });
        self.sync_in();
        let ran = match ran {
            Ok((ran, at)) => {
                if let Some(f) = at {
                    // TODO: the event's arguments are
                    // not written; scheduled with 0, 0 (as at creation).
                    if let Err(e) =
                        self.econ
                            .game
                            .schedule_event(target, EVENT_REPLENISH, f as i32, None, 0, 0)
                    {
                        self.state.errors.push(InvError::Economy(e.into()));
                    }
                }
                ran
            }
            Err(e) => {
                self.state.errors.push(InvError::Economy(e));
                false
            }
        };
        (ran, self.recharge_item(target))
    }

    /// Recharge on `item`: its
    /// stat-204 entries of the extended list; each below its maximum is
    /// set on the item's own lists, else on the items of
    /// its own inventory in node order until one takes it.
    pub fn recharge_item(&mut self, item: UnitId) -> Vec<Recharged> {
        let entries = self.extended_entries(item, recharge::CHARGED_SKILL);
        let inner: Vec<UnitId> = self
            .state
            .inventories
            .get(&item)
            .map(|inv| inv.items().to_vec())
            .unwrap_or_default();
        let mut sets = Vec::new();
        let out = recharge::recharge(&entries, |k, m| sets.push((k, m)));
        for (k, m) in sets {
            for u in std::iter::once(item).chain(inner.iter().copied()) {
                match self
                    .econ
                    .with_item(u, |s| recharge::set_charges(&mut s.item.stats, k, m))
                {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(e) => self.state.errors.push(InvError::Economy(e)),
                }
            }
        }
        self.sync_in();
        out
    }

    pub fn repair_broken_item(&mut self, item: UnitId) {
        let Some(d) = self.state.items.get_mut(&item) else {
            return;
        };
        d.flags =
            (d.flags | crate::items::moves::iflag::REPAIRED) & !crate::items::moves::iflag::BROKEN;
        let owner = d.inv;
        let mode = d.mode;
        let loc = d.body_loc;
        let guid = self.guid_of(item);
        self.sync_out();
        if let Some(u) = owner {
            if !matches!(
                loc,
                crate::items::inventory::body::SWAP_RIGHT
                    | crate::items::inventory::body::SWAP_LEFT
            ) {
                self.weapon_link_on(u, item, true);
                if mode == 1
                    || (mode == 0
                        && crate::items::inventory::active_inventory_item(
                            self,
                            self.tables,
                            item,
                            u,
                        ))
                {
                    self.link_item_stats(u, item);
                }
            }
            if self.state.equip_rules {
                self.run_inventory_pass(u, false);
            }
            if let Some(o) = self.owner_of(u) {
                self.with_inv(o, |inv, _| inv.push_update(guid));
            }
            crate::items::inventory::InvWorld::owner_refresh(self, u);
            if self.state.equip_rules {
                self.run_set_item_update(u, item, 0, 0);
                self.run_weapon_bookkeeping(u);
            }
        }
        self.sync_out();
        self.flush_equip();
    }

    pub fn break_item(&mut self, item: UnitId) {
        let Some(d) = self.state.items.get_mut(&item) else {
            return;
        };
        d.flags |= crate::items::moves::iflag::BROKEN;
        let owner = d.inv;
        let equipped = d.mode == 1;
        let guid = self.guid_of(item);
        self.sync_out();
        if let (Some(u), true) = (owner, equipped) {
            self.weapon_link_on(u, item, false);
            self.unlink_item_stats(u, item);
        }
        if let Some(u) = owner {
            if self.state.equip_rules {
                self.run_inventory_pass(u, false);
            }
        }
        if let Some(o) = owner.and_then(|u| self.owner_of(u)) {
            self.with_inv(o, |inv, _| inv.push_update(guid));
        }
        if let Some(u) = owner {
            crate::items::inventory::InvWorld::owner_refresh(self, u);
            if self.state.equip_rules {
                self.run_set_item_update(u, item, 1, 1);
            }
        }
        self.sync_out();
        self.flush_equip();
    }

    /// Replenish timers of `u` (self-repair and self-recharging ammo
    /// items): event 3 at frame + 2500 / r + 1 for the
    /// first of stats 252, 253 with a total r ≠ 0, when none is scheduled.
    pub fn schedule_replenish(&mut self, u: UnitId) {
        let scheduled = self.econ.game.timers.unit_timers(u).into_iter().any(|id| {
            self.econ
                .game
                .timers
                .event(id)
                .is_some_and(|(e, _, _)| u32::from(e) == EVENT_REPLENISH)
        });
        let frame = self.econ.game.frame as u32;
        let rate = self.econ.game.tick_rate;
        let at = match self.econ.with_item(u, |s| {
            replenish_timer_at(&s.item.stats, scheduled, frame, rate)
        }) {
            Ok(at) => at,
            Err(e) => {
                self.state.errors.push(InvError::Economy(e));
                None
            }
        };
        if let Some(f) = at {
            if let Err(e) = self
                .econ
                .game
                .schedule_event(u, EVENT_REPLENISH, f as i32, None, 0, 0)
            {
                self.state.errors.push(InvError::Economy(e.into()));
            }
        }
    }

    /// Attack-end depleted quiver/throwable cleanup: break magic+ weapons at 0 qty or remove and auto-reload.
    pub fn attack_cleanup(&mut self, player: UnitId) {
        use crate::items::inventory::{body, mode, page, ty};
        use crate::items::moves::{iflag, Owner};

        const STAT_QUANTITY: u16 = 70;
        const STAT_ITEM_THROWABLE: u16 = 125;
        const QUALITY_MAGIC: u8 = 4;

        if self.econ.units.get(player).map(|r| r.ty) != Some(crate::units::UnitType::Player) {
            return;
        }
        if !self.state.inventories.contains_key(&player) {
            return;
        }
        let owner = Owner::player(self.guid_of(player));
        let saved_left = self.rest.mouse_skill(owner, true);
        let saved_right = self.rest.mouse_skill(owner, false);

        for loc in [body::RIGHT_HAND, body::LEFT_HAND] {
            let Some(item) = self
                .state
                .inventories
                .get(&player)
                .and_then(|inv| inv.body_item(loc))
            else {
                continue;
            };
            let Some(d) = self.state.items.get(&item).copied() else {
                continue;
            };
            let Some(rec) = self.tables.item(d.record).copied() else {
                continue;
            };
            let itype = usize::try_from(rec.type_)
                .ok()
                .and_then(|t| self.econ.tables.itemtypes.get(t));
            let stackable = rec.stackable != 0;
            let throwable = itype.is_some_and(|t| t.throwable != 0);
            let throw_stat = self.econ.stats.unit_total(item, STAT_ITEM_THROWABLE, 0) != 0;
            let qty = self.econ.stats.unit_total(item, STAT_QUANTITY, 0);
            if !(stackable || throwable || throw_stat) || qty > 0 {
                continue;
            }
            if throw_stat {
                self.econ
                    .stats
                    .unit_set(&mut *self.econ.hooks, item, STAT_QUANTITY, 0, 0);
                continue;
            }
            let magic_or_better = self
                .econ
                .items
                .get(item)
                .is_some_and(|it| it.quality >= QUALITY_MAGIC);
            if self.tables.is_type(d.record, ty::WEAP) && magic_or_better {
                if d.flags & iflag::BROKEN == 0 {
                    self.break_item(item);
                    let _ = crate::units::sound::queue_sound(self.econ.game, player, 9, None);
                }
                continue;
            }
            let reload = itype.is_some_and(|t| t.reload != 0);
            let guid = self.guid_of(item);
            if let Err(e) = crate::items::moves::handlers::exhaust_stack(self, owner, guid) {
                self.state.errors.push(InvError::Move(e));
                continue;
            }
            if reload {
                let replacement = self.state.inventories.get(&player).and_then(|inv| {
                    inv.items().iter().copied().find(|&cand| {
                        cand != item
                            && self.state.items.get(&cand).is_some_and(|cd| {
                                cd.mode == mode::STORED
                                    && cd.page == page::INVENTORY
                                    && cd.record == d.record
                                    && cd.flags & iflag::BROKEN == 0
                            })
                            && self.econ.stats.unit_total(cand, STAT_QUANTITY, 0) > 0
                    })
                });
                if let Some(cand) = replacement {
                    let cand_guid = self.guid_of(cand);
                    if let Err(e) = crate::items::moves::handlers::equip_stored_to_body(
                        self, owner, cand_guid, loc,
                    ) {
                        self.state.errors.push(InvError::Move(e));
                    }
                }
            }
        }

        if self.state.equip_rules {
            for (left, saved) in [(true, saved_left), (false, saved_right)] {
                let Some(sk) = saved else { continue };
                if sk.0 != 0
                    && self.rest.has_skill_owned(owner, sk)
                    && self.rest.mouse_skill(owner, left) != Some(sk)
                    && !matches!(self.rest.skill_use_state(owner, sk), 2 | 7)
                {
                    self.rest.select_skill(owner, left, sk);
                }
            }
        }
    }

    /// Attack-end zero-durability weapon break check across equipped body slots.
    pub fn weapon_cleanup(&mut self, player: UnitId) {
        use crate::items::inventory::{mode, node, ty};
        use crate::items::moves::{iflag, MovePending};

        const STAT_DURABILITY: u16 = 72;

        if self.econ.units.get(player).map(|r| r.ty) != Some(crate::units::UnitType::Player) {
            return;
        }
        let limit = self
            .state
            .inventories
            .get(&player)
            .map_or(0, |inv| inv.items().len());
        for _ in 0..=limit {
            let to_break = self.state.inventories.get(&player).and_then(|inv| {
                inv.items().iter().copied().find(|&item| {
                    let Some(d) = self.state.items.get(&item) else {
                        return false;
                    };
                    if d.node_kind != node::BODY
                        || d.mode != mode::EQUIPPED
                        || !matches!(d.body_loc, 1..=10)
                        || d.flags & iflag::BROKEN != 0
                    {
                        return false;
                    }
                    if !self.tables.is_type(d.record, ty::WEAP) {
                        return false;
                    }
                    if !self.merge_allowed(self.guid_of(item)) {
                        return false;
                    }
                    self.econ.stats.unit_total(item, STAT_DURABILITY, 0) <= 0
                })
            });
            let Some(item) = to_break else {
                break;
            };
            self.break_item(item);
            let _ = crate::units::sound::queue_sound(self.econ.game, player, 9, None);
        }
    }

    /// Item timer event 3: self-repair durability (stat 252) or replenish quantity (stat 253).
    pub fn run_item_replenish(&mut self, item: UnitId) {
        if !self.state.items.contains_key(&item) {
            return;
        }
        struct DeskReplenish<'x, 'd, 'a, H, R: ?Sized> {
            desk: &'x mut InvDesk<'d, 'a, H, R>,
            item: UnitId,
        }
        impl<H: LifecycleHooks, R: InvRest + ?Sized> crate::units::replenish::ReplenishItem
            for DeskReplenish<'_, '_, '_, H, R>
        {
            fn frame(&self) -> i32 {
                self.desk.econ.game.frame
            }
            fn tick_rate(&self) -> crate::tick::TickRate {
                self.desk.econ.game.tick_rate
            }
            fn total(&self, stat: u16) -> i32 {
                self.desk.econ.stats.unit_total(self.item, stat, 0)
            }
            fn set_base(&mut self, stat: u16, value: i32) {
                let e = &mut *self.desk.econ;
                e.stats.unit_set(&mut *e.hooks, self.item, stat, value, 0);
            }
            fn broken(&self) -> bool {
                self.desk
                    .state
                    .items
                    .get(&self.item)
                    .is_some_and(|d| d.flags & crate::items::moves::iflag::BROKEN != 0)
            }
            fn has_durability(&self) -> bool {
                let g = self.desk.guid_of(self.item);
                crate::items::moves::MovePending::merge_allowed(self.desk, g)
            }
            fn max_durability(&self) -> i32 {
                self.desk.econ.stats.unit_total(self.item, 73, 0)
            }
            fn stackable(&self) -> bool {
                self.desk
                    .state
                    .items
                    .get(&self.item)
                    .and_then(|d| self.desk.tables.item(d.record))
                    .is_some_and(|r| r.stackable != 0)
            }
            fn max_stack(&self) -> i32 {
                let base = self
                    .desk
                    .state
                    .items
                    .get(&self.item)
                    .and_then(|d| self.desk.tables.item(d.record))
                    .map_or(0, |r| r.maxstack as i32);
                base.wrapping_add(self.desk.econ.stats.unit_total(self.item, 254, 0))
            }
            fn notify_owner(&mut self, stat: u16, value: i32) {
                let owner_guid = self
                    .desk
                    .state
                    .items
                    .get(&self.item)
                    .map(|d| d.owner_guid)
                    .filter(|&g| g != crate::items::inventory::NO_GUID);
                let Some(og) = owner_guid else {
                    return;
                };
                if self
                    .desk
                    .econ
                    .game
                    .lists
                    .find_unit(crate::units::UnitType::Player, og)
                    .is_some()
                {
                    let guid = self.desk.guid_of(self.item);
                    let msg = crate::units::messages::update_item_stat(guid, stat, value, 0);
                    crate::items::moves::MovePending::send(
                        self.desk,
                        crate::items::moves::Owner::player(og),
                        msg.to_vec(),
                    );
                }
            }
            fn repair(&mut self) {
                self.desk.repair_broken_item(self.item);
                let max = self.max_durability();
                if max > 0 {
                    self.set_base(crate::units::replenish::STAT_DURABILITY, max);
                    self.notify_owner(crate::units::replenish::STAT_DURABILITY, max);
                }
            }
            fn reschedule(&mut self, frame: i32) {
                if let Err(e) = self.desk.econ.game.schedule_event(
                    self.item,
                    EVENT_REPLENISH,
                    frame,
                    None,
                    0,
                    0,
                ) {
                    self.desk.state.errors.push(InvError::Economy(e.into()));
                }
            }
        }
        let mut host = DeskReplenish { desk: self, item };
        crate::units::replenish::handler(&mut host);
    }
}
