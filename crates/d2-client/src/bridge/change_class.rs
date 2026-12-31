//! A monster that turns into another class: Baal leaving his throne, a whipped minion.

use super::dispatch::HandlerError;
use super::modes::monster_mode;
use super::monster_anim::{first_frame, mode_init, mode_set};
use super::msg::{lighting, units};
use super::objects::create_client_unit;
use super::skills::{assign, Owner, SkillList};
use super::world::{ClientWorld, ModelInputs, UnitKey, MONSTER};
use d2_sim::rng::Seed;

/// The state list's stat that holds the new class.
pub const STAT_NEW_CLASS: u16 = 355;
/// Baal on his throne: he turns to face down the room.
const BAAL_THRONE: u32 = 543;
/// The unit is not drawn (flag-ex).
const FLAG_EX_NO_DRAW: u32 = 0x4_0000;
/// The full life bar.
const FULL_LIFE: i32 = 0x8000;

/// `changeclass` begins: the monster becomes the class its state list names.
pub fn set(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    state: u16,
) -> Result<(), HandlerError> {
    let Some(u) = w.units.get(&key).filter(|_| key.unit_type == MONSTER) else {
        return Ok(());
    };
    let Some(list) = u.state_lists.get(&state) else {
        return Ok(());
    };
    let class = list.get(&(STAT_NEW_CLASS, 0)).map_or(0, |&c| c as u32);
    let mode = match u.mode {
        monster_mode::SKILL1 => monster_mode::SKILL1,
        _ => monster_mode::NEUTRAL,
    };
    transform(w, inputs, key, class)?;
    mode_set(w, inputs, key, mode);
    super::critter_path::server_velocity(w, inputs, key);
    if class == BAAL_THRONE {
        let (x, y) = w.units[&key].cell();
        super::critter_path::face_point(w, key, x, y.wrapping_add(10));
    }
    Ok(())
}

/// A dying fetish shaman: its mount falls as a unit of this client, the monster becomes the rider.
pub fn split_at_death(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    class: u32,
) -> Result<(), HandlerError> {
    let row = inputs.tables.monsters.get(class as usize);
    let Some(rider) = row.and_then(|c| c.as_ref()).and_then(|c| c.death_class) else {
        return Ok(());
    };
    let u = &w.units[&key];
    let ((x, y), hit) = (u.cell(), u.hit_class);
    let room = w.room_at(x, y).map(|r| r.room);
    let id = room.and_then(|r| Some(w.drlg.as_ref()?.drlg.active_room(r)?.id));
    if let (Some(id), Some(mount)) = (id, create_client_unit(w, MONSTER, class, x, y)) {
        w.room_units.place(super::world::view_key(mount), room);
        super::critter_path::setup(w, inputs, mount, id, x.into(), y.into());
        super::critter_path::mode_only(w, inputs, mount, monster_mode::DEATH, 0);
        if let Some(m) = w.objclient.set_c.get_mut(&mount) {
            m.flag_2 = Some(false);
            m.hit_class = hit;
        }
    }
    transform(w, inputs, key, rider.into())
}

/// Rebuilds the monster `key` as `class`; its states stay.
fn transform(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    class: u32,
) -> Result<(), HandlerError> {
    let row = inputs.tables.monsters.get(class as usize);
    let Some(row) = row.and_then(|c| c.as_ref()) else {
        return Ok(());
    };
    let Some(setup) = &row.setup else {
        return Ok(());
    };
    let difficulty = w.difficulty;
    w.palshift_classes.insert(class);
    lighting::remove_own_light(w, key);
    let Some(u) = w.units.get_mut(&key) else {
        return Ok(());
    };
    u.class = class;
    u.palette_index = 0;
    units::setup_resistances(u, setup, difficulty);
    for (stat, v) in [
        (67, 100),
        (68, 100),
        (69, 100),
        (6, FULL_LIFE),
        (7, FULL_LIFE),
    ] {
        u.stats.insert(stat, v);
    }
    mode_init(w, inputs, key, monster_mode::NEUTRAL);
    first_frame(w, key);
    if let Some(u) = w.units.get_mut(&key) {
        units::setup_flags(u, setup);
        u.flag_ex &= !FLAG_EX_NO_DRAW;
    }
    lighting::monster_light(w, key, row);
    let Some(u) = w.units.get_mut(&key) else {
        return Ok(());
    };
    let owner = Owner {
        unit_type: MONSTER,
        class,
    };
    let mut list = SkillList::default();
    for (skill, level, _) in setup.skills {
        if let Ok(skill) = u16::try_from(skill) {
            assign(
                &mut list,
                &inputs.tables.skills,
                owner,
                skill,
                level.into(),
                false,
            )?;
        }
    }
    let fx = std::mem::take(&mut list.fx);
    u.skills = Some(list);
    u.used_skill = None;
    let dir = match u.seed {
        Some((lo, hi)) if !row.npc => {
            let mut s = Seed::new(lo, hi);
            let dir = (s.step() & 0x3F) as u8;
            u.seed = Some((s.lo, s.hi));
            Some(dir)
        }
        _ => None,
    };
    if let Some(dir) = dir {
        u.path_dir = Some(dir);
        if let Some(p) = w.objclient.s_paths.get_mut(&key) {
            p.direction = dir;
            p.new_direction = dir;
        }
    }
    super::passive::apply(w, inputs, key, fx)?;
    Ok(())
}

#[cfg(test)]
#[path = "change_class_tests.rs"]
mod tests;
