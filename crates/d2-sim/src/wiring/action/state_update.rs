//! The state-change messages of a unit: for every state whose state-changed
//! bit is set on the unit (set by the state toggle, cleared by the room
//! clean-up), S->C 0xA8 SetState when the unit has it and its stat list has
//! entries, 0xA7 DelayedState when it has it without entries, 0xA9 EndState
//! when it no longer has it. A state past those messages' byte (a mod
//! game's) changes in the wide state message instead
//! ([`crate::units::wide_states`]).
//!
//! Called from the monster update and the player update, which follow it
//! with the stat sends ([`View::player_stat_sends`]) for a player.

use crate::units::messages::SendStat;
use crate::units::wide_states::{stack_count_message, state_change, StateChange};
use crate::units::{UnitId, UnitType};

use super::{Pending, View};

impl<X: Pending> View<'_, X> {
    /// Sends authoritative totals in the explicitly selected mod wire.
    pub(super) fn mod_stat_totals(&mut self, receiver: UnitId, unit: UnitId) {
        let Some(r) = self.units.get(unit) else {
            return;
        };
        let (ty, guid) = (r.ty as u8, r.guid);
        if let Some(named) = self
            .h
            .rules
            .stat_rules()
            .filter(|_| self.h.rules.wide_stat_ids())
        {
            let mut ids: Vec<_> = named
                .custom_stats()
                .map(|(_, id)| id)
                .chain(named.targets().iter().copied())
                .collect();
            ids.sort_unstable();
            ids.dedup();
            for id in ids {
                let mut bytes = vec![0xB8, 1, ty];
                bytes.extend_from_slice(&guid.to_le_bytes());
                bytes.extend_from_slice(&id.to_le_bytes());
                bytes.extend_from_slice(&self.stats.unit_total(unit, id, 0).to_le_bytes());
                self.emit(receiver, bytes);
            }
        }
    }

    /// Sends the changed-state messages of `unit` to `receiver`.
    pub fn state_change_messages(&mut self, receiver: UnitId, unit: UnitId) {
        let Some(r) = self.units.get(unit) else {
            return;
        };
        if !matches!(r.ty, UnitType::Player | UnitType::Monster) {
            return;
        }
        let (ty, guid) = (r.ty as u8, r.guid);
        self.mod_stat_totals(receiver, unit);
        let Some((bits, changed)) = self.stats.state_bits(unit) else {
            return;
        };
        let count = self.stats.data().states.count();
        let mut out: Vec<Vec<u8>> = Vec::new();
        for (w, cw) in changed.iter().enumerate() {
            for b in 0..32 {
                let s = w * 32 + b;
                if cw & (1 << b) == 0 || s >= count || self.state_nosend(s) {
                    continue;
                }
                let has = bits.get(w).is_some_and(|x| x & (1 << b) != 0);
                let entries: Vec<(u16, u16, i32)> = if has {
                    self.state_list(unit, s as u16)
                        .map(|l| {
                            self.stats
                                .base_entries(l)
                                .into_iter()
                                .map(|(k, v)| (k as u32 as u16, crate::stats::key_stat(k), v))
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let change = match (has, entries.is_empty()) {
                    (false, _) => StateChange::End,
                    (true, true) => StateChange::Delayed,
                    (true, false) => StateChange::Set,
                };
                let bodies = self.h.bodies.as_deref();
                let stat = |id: u16| {
                    bodies
                        .and_then(|b| b.stat(i32::from(id)))
                        .map(|r| SendStat {
                            bits: r.send_bits,
                            param_bits: r.send_param_bits,
                            signed: r.signed,
                        })
                };
                out.extend(state_change(change, ty, guid, s as u16, &entries, stat));
                if has {
                    out.extend(self.stack_count_message(unit, ty, guid, s as u16));
                }
            }
        }
        for m in out {
            self.emit(receiver, m);
        }
    }

    /// The message of the stack count of `state` on `unit` when the mod
    /// gave the state stack rules (the list's count, 1 when the list was made
    /// another way).
    fn stack_count_message(&self, unit: UnitId, ty: u8, guid: u32, state: u16) -> Option<Vec<u8>> {
        self.h.rules.state_rules()?.get(i32::from(state))?;
        let l = self.state_list(unit, state)?;
        let count = self.stats.stacks(l).max(1);
        Some(stack_count_message(ty, guid, state, count))
    }

    /// The stat sends of a player update for stats 67, 68, 12, 0, 2: each
    /// base value (layer 0) whose key is present and in the mod array
    /// ([`crate::stats::StatLists::single_stat`]), as S->C 0x1D / 0x1E /
    /// 0x1F.
    ///
    /// TODO: which unit's stats a
    /// client gets for another player's update (Q ≠ U) is not stated;
    /// D2Gamma sends only the receiver's own (single player: U = Q).
    pub fn player_stat_sends(&mut self, receiver: UnitId, unit: UnitId) {
        if receiver != unit {
            return;
        }
        for s in [67, 68, 12, 0, 2] {
            let Some(v) = self.stats.single_stat(unit, s) else {
                continue;
            };
            if let Some(m) = super::vitals_sync::stat_message(s, v) {
                self.emit(receiver, m);
            }
        }
    }

    /// Sends `m`, or holds it for [`super::ActionSim::flush_player_tail`]
    /// while a player's tail is captured.
    fn emit(&mut self, receiver: UnitId, m: Vec<u8>) {
        if self.h.defer_player_tail && self.h.capture_tail {
            self.h.player_tail.push((receiver, m));
        } else {
            self.h.x.send(receiver, &m);
        }
    }

    fn state_nosend(&self, s: usize) -> bool {
        self.h
            .bodies
            .as_deref()
            .and_then(|b| b.state_nosend.get(s))
            .copied()
            .unwrap_or(false)
    }
}
