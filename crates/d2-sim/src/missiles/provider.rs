//! A mod game's missile overrides (`docs/plans/mods/seams.md` MS6): its
//! server-do and server-hit functions.
//!
//! A `missiles.txt` row names its server-do (`SrvDoFunc`) and server-hit
//! (`SrvHitFunc`) functions by index. The mod answers first and D2Gamma's
//! own body runs when it doesn't:
//! - **Slots.** [`MissileProvider::has`] adds indices past D2Gamma's
//!   tables (server-do 1-52, server-hit 1-70) and fills its empty ones;
//!   the class handler and the hit handler call a slot only when one of
//!   the two has it.
//! - **Bodies.** Every server-do and server-hit call goes through
//!   [`crate::missiles::catalogue::run_srv_do`] /
//!   [`crate::missiles::catalogue::run_srv_hit`], including the calls one
//!   D2Gamma body makes to another, which ask [`MissileProvider::srv_do`] /
//!   [`MissileProvider::srv_hit`] first. A mod body returning `Some`
//!   replaces D2Gamma's for that index wherever it is reached.
//!
//! The bodies get the same world D2Gamma's do, as a `dyn` world, so they
//! can call D2Gamma's missile helpers and bodies. They must stay
//! deterministic: no I/O, no clock, no floats in game state, draws only
//! from the game's seeds.

use std::fmt::Debug;

use crate::game::Game;
use crate::missiles::fill::FillRequest;
use crate::missiles::{CollideMode, Ctx, MissileWorld};
use crate::units::UnitId;

/// Which function table a missile slot is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MissileSlot {
    /// Server-do: runs on the missile's class event (its flight).
    Do,
    /// Server-hit: runs when the missile hits a unit or the floor.
    Hit,
}

/// A mod game's missile functions (MS6). Every method's default leaves
/// D2Gamma's behaviour.
pub trait MissileProvider: Send + Sync + Debug {
    /// Whether the mod has a body for `index` of `slot`. The handlers
    /// call a slot past D2Gamma's table, or an empty one of it, only when
    /// this says so.
    fn has(&self, slot: MissileSlot, index: i16) -> bool {
        let _ = (slot, index);
        false
    }

    /// Server-do `index` for missile `m`: `Some(result)` replaces
    /// D2Gamma's body (2 removes the missile); `None` runs D2Gamma's.
    fn srv_do(
        &self,
        game: &mut Game,
        cx: &mut Ctx<'_, dyn MissileWorld + '_>,
        index: i16,
        m: UnitId,
    ) -> Option<i32> {
        let _ = (game, cx, index, m);
        None
    }

    /// Server-hit `index` for missile `m` hitting `unit` (`None` = the
    /// floor), with the hit handler's current result `c`: `Some(result)`
    /// replaces D2Gamma's body; `None` runs D2Gamma's.
    fn srv_hit(
        &self,
        game: &mut Game,
        cx: &mut Ctx<'_, dyn MissileWorld + '_>,
        index: i16,
        m: UnitId,
        unit: Option<UnitId>,
        c: i32,
    ) -> Option<i32> {
        let _ = (game, cx, index, m, unit, c);
        None
    }

    /// The collide entry (unit callback and collision mask) of
    /// `CollideType` `mode`; `None`: D2Gamma's table, a type past it read
    /// as its last ([`crate::missiles::collide`]). A mod game's data keeps
    /// types past 8, so this gives the mod its own.
    fn collide_mode(&self, mode: u8) -> Option<CollideMode> {
        let _ = mode;
        None
    }

    /// Fills the damage new missile `req.missile` carries from its
    /// creation (its damage stats and data flags): `Some(bits)` replaces
    /// D2Gamma's fill, `bits` are the missile data flag bits to set;
    /// `None` runs D2Gamma's. The fill's reads are
    /// [`crate::missiles::fill::MissileFill`] on the world.
    fn fill_damage(
        &self,
        game: &mut Game,
        cx: &mut Ctx<'_, dyn MissileWorld + '_>,
        req: FillRequest,
    ) -> Option<u32> {
        let _ = (game, cx, req);
        None
    }
}
