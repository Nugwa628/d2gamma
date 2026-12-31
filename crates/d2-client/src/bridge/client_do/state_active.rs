//! Per-tick client state effects (`states.txt` `cltactivefunc`, dispatched
//! through `client_do::dispatch_do_func` during player and monster updates).

use super::*;
use crate::bridge::skills::{SkillEntry, SkillList, NATIVE};

const STAT_MODIFIERLIST_SKILL: u16 = 350;
const STAT_MODIFIERLIST_LEVEL: u16 = 351;
const STATE_SOURCE_UNIT: u16 = 142;
const STAT_SOURCE_TYPE: u16 = 353;
const STAT_SOURCE_GUID: u16 = 354;
const SKILL_VINE_ATTACK: u16 = 294;
const HURRICANE_SOUND_BIT: u32 = 0x2000;

/// Runs `cltactivefunc` for every active state on `key` that has one.
pub fn active_state_effects(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
) -> Result<(), HandlerError> {
    let Some(u) = w.units.get(&key) else {
        return Ok(());
    };
    if u.states.is_empty() {
        return Ok(());
    }
    let active: Vec<(u16, i16)> = u
        .states
        .iter()
        .filter_map(|&s| {
            let f = inputs.tables.states.get(usize::from(s))?.cltactivefunc;
            (f > 0 && i32::from(f) < i32::from(TABLE_LEN)).then_some((s, f as i16))
        })
        .collect();
    if active.is_empty() {
        return Ok(());
    }
    let init_seed = u.seed.map_or(0, |(lo, _)| lo);
    for (state, func) in active {
        let (skill, level) = w
            .units
            .get(&key)
            .and_then(|u| u.state_lists.get(&state))
            .map_or((0u16, 1i32), |list| {
                let s = list
                    .get(&(STAT_MODIFIERLIST_SKILL, 0))
                    .copied()
                    .and_then(|v| u16::try_from(v).ok())
                    .unwrap_or(0);
                let l = list
                    .get(&(STAT_MODIFIERLIST_LEVEL, 0))
                    .copied()
                    .unwrap_or(1);
                (s, l)
            });
        dispatch_do_func(w, inputs, key, func, skill, level, init_seed)?;
    }
    Ok(())
}

/// `cltdofunc` 85 (`openwounds`): throttled blood particle spray.
pub(super) fn state_open_wounds(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
) -> Result<i32, HandlerError> {
    if w.server_ticks.is_multiple_of(6) {
        super::super::blood_spray::spray(w, inputs, key, 1, false)?;
    }
    Ok(1)
}

/// `cltdofunc` 86 (`sanctuary`): random-radius aura-level missile field outside town.
pub(super) fn pal_random_radius_missile_field(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
) -> Result<i32, HandlerError> {
    if super::super::modes::in_town(w, key) {
        return Ok(0);
    }
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let m = missile_class(w, key, &row);
    if !valid_missile(inputs, m) {
        return Ok(0);
    }
    let (radius, spacing) = if inputs.skill_tables.is_some() {
        let r = skill_calc(w, inputs, key, skill, level, |s| s.aurarangecalc)?;
        let s = skill_calc(w, inputs, key, skill, 1, |s| s.aurarangecalc)?;
        if r <= 0 || s <= 0 {
            return Ok(0);
        }
        (r, s)
    } else {
        (6, 2)
    };
    let radius_sq = radius.saturating_mul(radius);
    let range = radius.saturating_mul(2) + 1;
    let roll = unit_roll(w, key, 18) as i32;
    let count = radius_sq / (spacing * spacing) / (roll + 1);
    let Some((cx, cy)) = w.units.get(&key).map(|u| u.cell()) else {
        return Ok(0);
    };
    let (cx, cy) = (i32::from(cx), i32::from(cy));
    let mut rec = CreateRecord {
        flags: flag::POSITION | 0x2000,
        owner: Some(key),
        class: m as u32,
        skill: i32::from(skill),
        level,
        ..CreateRecord::default()
    };
    for _ in 0..count.clamp(0, 64) {
        let ox = unit_roll(w, key, range) as i32 - radius;
        let oy = unit_roll(w, key, range) as i32 - radius;
        if ox * ox + oy * oy < radius_sq {
            rec.x = cx + ox + 2;
            rec.y = cy + oy + 2;
            if let Some(mk) = create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)? {
                let dir = unit_roll(w, key, 64) as u8;
                if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
                    mm.direction = dir;
                }
            }
        }
    }
    Ok(1)
}

/// `cltdofunc` 87 (`shiverarmor`): periodic lobbed aura-level missile around the caster.
pub(super) fn sor_random_radius_missile(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
) -> Result<i32, HandlerError> {
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let m = missile_class(w, key, &row);
    if !valid_missile(inputs, m) {
        return Ok(0);
    }
    let has_entry = w
        .units
        .get(&key)
        .and_then(|u| u.skills.as_ref())
        .is_some_and(|l| l.entries.iter().any(|e| e.skill == skill));
    if !has_entry {
        return Ok(0);
    }
    let (interval, radius, duration) = if inputs.skill_tables.is_some() {
        let i = skill_calc(w, inputs, key, skill, level, |s| s.cltcalc1)?;
        let r = skill_calc(w, inputs, key, skill, level, |s| s.cltcalc2)?;
        let d = skill_calc(w, inputs, key, skill, level, |s| s.cltcalc3)?;
        if i <= 0 || r <= 0 || d <= 0 {
            return Ok(0);
        }
        (i, r, d)
    } else {
        (1, 4, 20)
    };
    let tick = {
        let entry = w
            .units
            .get_mut(&key)
            .and_then(|u| u.skills.as_mut())
            .and_then(|l| l.entries.iter_mut().find(|e| e.skill == skill))
            .expect("checked above");
        let cur = entry.param;
        entry.param = cur.wrapping_add(1);
        cur
    };
    if tick % interval == 0 {
        let Some((ux, uy)) = w.units.get(&key).map(|u| u.cell()) else {
            return Ok(0);
        };
        let tx = i32::from(ux) + unit_roll(w, key, radius * 2 + 1) as i32 - radius;
        let ty = i32::from(uy) + unit_roll(w, key, radius * 2 + 1) as i32 - radius;
        let arc = unit_roll(w, key, duration) as i32;
        let rec = CreateRecord {
            flags: flag::POSITION | flag::TARGET_ABSOLUTE | 0x0100,
            owner: Some(key),
            class: m as u32,
            x: i32::from(ux),
            y: i32::from(uy),
            tx,
            ty,
            arc_height: arc,
            skill: i32::from(skill),
            level,
            owner_dir64: owner_dir64(w, key),
            ..CreateRecord::default()
        };
        create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)?;
    }
    Ok(1)
}

/// `cltdofunc` 88 (`attached`): snaps an attached unit to its source unit's position.
pub(super) fn emon_homing_to_owner(w: &mut ClientWorld, key: UnitKey) -> i32 {
    let source = w
        .units
        .get(&key)
        .and_then(|u| u.state_lists.get(&STATE_SOURCE_UNIT))
        .and_then(|l| {
            let ty = u8::try_from(*l.get(&(STAT_SOURCE_TYPE, 0))?).ok()?;
            let guid = *l.get(&(STAT_SOURCE_GUID, 0))? as u32;
            Some(UnitKey::new(ty, guid))
        });
    let Some(pos) = source.and_then(|s| w.units.get(&s)?.position) else {
        return 0;
    };
    if let Some(u) = w.units.get_mut(&key) {
        u.position = Some(pos);
        return 1;
    }
    0
}

/// `cltdofunc` 89 (`vine_beast`): periodic trail missiles while walking or idle.
pub(super) fn emon_vine_attack(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    _skill: u16,
    _level: i32,
) -> Result<i32, HandlerError> {
    if key.unit_type != MONSTER {
        return Ok(0);
    }
    let Some(row) = inputs
        .tables
        .skills
        .get(usize::from(SKILL_VINE_ATTACK))
        .copied()
    else {
        return Ok(0);
    };
    let (mode, ux, uy, ticks, last_x, last_y) = {
        let Some(u) = w.units.get_mut(&key) else {
            return Ok(0);
        };
        let (x, y) = u.cell();
        let mode = u.mode;
        let list = u.skills.get_or_insert_with(SkillList::default);
        if !list.entries.iter().any(|e| e.skill == SKILL_VINE_ATTACK) {
            list.entries.push(SkillEntry {
                skill: SKILL_VINE_ATTACK,
                base: 1,
                owner: NATIVE,
                ..SkillEntry::default()
            });
        }
        let e = list
            .entries
            .iter_mut()
            .find(|e| e.skill == SKILL_VINE_ATTACK)
            .unwrap();
        let prev = e.param;
        e.param = prev.wrapping_add(1);
        (mode, i32::from(x), i32::from(y), prev, e.param2, e.counter)
    };
    let threshold = if inputs.skill_tables.is_some() {
        skill_calc(w, inputs, key, SKILL_VINE_ATTACK, 1, |s| s.cltcalc2)?
    } else {
        4
    };
    let dist = (ux - last_x).abs().max((uy - last_y).abs());
    let fire = ticks >= threshold || dist >= threshold;
    let missile = match mode {
        1 => i32::from(row.cltmissiled),
        2 => i32::from(row.cltmissile_abc[2]) + unit_roll(w, key, 2) as i32,
        _ => return Ok(1),
    };
    if fire && valid_missile(inputs, missile) && missile > 0 {
        if let Some(e) = w
            .units
            .get_mut(&key)
            .and_then(|u| u.skills.as_mut())
            .and_then(|l| l.entries.iter_mut().find(|e| e.skill == SKILL_VINE_ATTACK))
        {
            e.param = 0;
            e.param2 = ux;
            e.counter = uy;
        }
        create_at(w, inputs, key, missile, (ux, uy), SKILL_VINE_ATTACK, 1)?;
    }
    Ok(1)
}

/// `cltdofunc` 90 (`hurricane`): swirling directed missiles + loop sound toggle outside town.
pub(super) fn multi_missile_directed(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
) -> Result<i32, HandlerError> {
    const OFF_X: [i32; 8] = [7, 5, 0, -5, -7, -5, 0, 5];
    const OFF_Y: [i32; 8] = [0, 5, 7, 5, 0, -5, -7, -5];
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let in_town = super::super::modes::in_town(w, key);
    if row.prgsound > 0 {
        let playing = w
            .units
            .get(&key)
            .and_then(|u| u.skills.as_ref())
            .and_then(|l| l.entries.iter().find(|e| e.skill == skill))
            .is_some_and(|e| e.flags & HURRICANE_SOUND_BIT != 0);
        if in_town {
            if playing {
                if let Some(e) = w
                    .units
                    .get_mut(&key)
                    .and_then(|u| u.skills.as_mut())
                    .and_then(|l| l.entries.iter_mut().find(|e| e.skill == skill))
                {
                    e.flags &= !HURRICANE_SOUND_BIT;
                }
                w.objclient
                    .missile_sounds
                    .push(MissileSound::StopOwnerGroup {
                        owner: key,
                        id: i32::from(row.prgsound),
                    });
            }
        } else if !playing {
            if let Some(e) = w
                .units
                .get_mut(&key)
                .and_then(|u| u.skills.as_mut())
                .and_then(|l| l.entries.iter_mut().find(|e| e.skill == skill))
            {
                e.flags |= HURRICANE_SOUND_BIT;
            }
            w.objclient.missile_sounds.push(MissileSound::Request {
                id: i32::from(row.prgsound),
                missile: key,
            });
        }
    }
    if in_town {
        return Ok(0);
    }
    let count = if inputs.skill_tables.is_some() {
        skill_calc(w, inputs, key, skill, level, |s| s.cltcalc1)?
    } else {
        1
    };
    let spread = if inputs.skill_tables.is_some() {
        skill_calc(w, inputs, key, skill, level, |s| s.cltcalc2)?
    } else {
        0
    };
    let Some((ux, uy)) = w.units.get(&key).map(|u| u.cell()) else {
        return Ok(0);
    };
    let (ux, uy) = (i32::from(ux), i32::from(uy));
    for _ in 0..count.clamp(0, 16) * 3 {
        let idx = (unit_step(w, key) & 7) as usize;
        let (ox, oy) = (OFF_X[idx], OFF_Y[idx]);
        let mut m = i32::from(row.cltmissile_abc[0]);
        if m < 0 {
            continue;
        }
        if row.cltmissile_abc[1] >= 0 {
            if row.cltmissile_abc[2] >= 0 {
                match unit_step(w, key) % 3 {
                    0 => m = i32::from(row.cltmissile_abc[1]),
                    1 => m = i32::from(row.cltmissile_abc[2]),
                    _ => {}
                }
            } else if unit_step(w, key) & 1 == 0 {
                m = i32::from(row.cltmissile_abc[1]);
            }
        }
        if !valid_missile(inputs, m) {
            continue;
        }
        let rec = CreateRecord {
            flags: flag::POSITION | flag::TARGET_RELATIVE,
            owner: Some(key),
            class: m as u32,
            x: ux + ox,
            y: uy + oy,
            tx: oy,
            ty: -ox,
            skill: i32::from(skill),
            level,
            ..CreateRecord::default()
        };
        if let Some(mk) = create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)? {
            let z = if spread > 0 {
                unit_roll(w, key, spread) as i32
            } else {
                0
            };
            if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
                mm.motion.pos = [0, 0, z << 11];
                mm.d28 = ux;
                mm.d2c = uy;
            }
        }
    }
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::client_do::test_util::*;
    use crate::bridge::world::{MonsterClass, StateRow};

    fn add_state_with_func(
        w: &mut ClientWorld,
        i: &mut ModelInputs,
        key: UnitKey,
        state: u16,
        func: u16,
        skill: u16,
        level: i32,
    ) {
        if i.tables.states.len() <= usize::from(state) {
            i.tables
                .states
                .resize(usize::from(state) + 1, StateRow::default());
        }
        i.tables.states[usize::from(state)].cltactivefunc = func;
        let u = w.units.get_mut(&key).unwrap();
        u.states.insert(state);
        let sl = u.state_lists.entry(state).or_default();
        sl.insert((STAT_MODIFIERLIST_SKILL, 0), i32::from(skill));
        sl.insert((STAT_MODIFIERLIST_LEVEL, 0), level);
    }

    #[test]
    fn open_wounds_state_85_sprays_blood_on_throttled_tick() {
        let (mut w, key) = world();
        let mut i = inputs(0);
        i.tables.monsters = vec![Some(MonsterClass {
            bleed: 2,
            ..MonsterClass::default()
        })];
        i.tables.missiles.resize(160, ClientMissileRow::default());
        i.tables.missiles[154] = ClientMissileRow {
            range: 10,
            ..ClientMissileRow::default()
        };
        add_state_with_func(&mut w, &mut i, key, 111, 85, 0, 1);
        w.server_ticks = 6;
        active_state_effects(&mut w, &i, key).unwrap();
        assert!(!w.objclient.missiles.is_empty());
        let before = w.objclient.missiles.len();
        w.server_ticks = 7;
        active_state_effects(&mut w, &i, key).unwrap();
        assert_eq!(w.objclient.missiles.len(), before);
    }

    #[test]
    fn hurricane_state_90_spawns_swirling_missiles_and_plays_prgsound() {
        let (mut w, key) = world();
        let mut i = inputs(0);
        i.tables.skills[usize::from(FROST_NOVA)].cltmissile_abc = [CLASS as i16, -1, -1];
        i.tables.skills[usize::from(FROST_NOVA)].prgsound = 444;
        add_state_with_func(&mut w, &mut i, key, 144, 90, FROST_NOVA, 3);
        active_state_effects(&mut w, &i, key).unwrap();
        assert_eq!(missiles(&w).len(), 3);
        assert!(w.objclient.missile_sounds.contains(&MissileSound::Request {
            id: 444,
            missile: key
        }));
    }

    #[test]
    fn shiver_armor_state_87_lobs_missile_and_advances_param() {
        let (mut w, key) = world();
        let mut i = inputs(0);
        i.tables.skills[usize::from(FROST_NOVA)].cltmissile_abc = [CLASS as i16, -1, -1];
        add_state_with_func(&mut w, &mut i, key, 88, 87, FROST_NOVA, 2);
        active_state_effects(&mut w, &i, key).unwrap();
        assert_eq!(missiles(&w).len(), 1);
        assert_eq!(w.units[&key].skills.as_ref().unwrap().entries[0].param, 1);
    }

    #[test]
    fn attached_state_88_snaps_unit_to_source_position() {
        let (mut w, key) = world();
        let host = UnitKey::new(MONSTER, 5);
        let mut hu = ClientUnit::new(host);
        hu.position = Some((5040, 5020));
        w.units.insert(host, hu);
        let mut i = inputs(0);
        add_state_with_func(&mut w, &mut i, key, 143, 88, 0, 1);
        let sl = w
            .units
            .get_mut(&key)
            .unwrap()
            .state_lists
            .entry(STATE_SOURCE_UNIT)
            .or_default();
        sl.insert((STAT_SOURCE_TYPE, 0), i32::from(MONSTER));
        sl.insert((STAT_SOURCE_GUID, 0), 5);
        active_state_effects(&mut w, &i, key).unwrap();
        assert_eq!(w.units[&key].position, Some((5040, 5020)));
    }
}
