//! Message-driven client skill effects (S->C 0x99/0x9A item casts, 0xA3
//! progressive skills, 0x73 server-sent client missiles, 0xA5 skill end) and
//! the client do-functions they dispatch.

use super::*;
use crate::bridge::output::SkillTarget;
use crate::bridge::world::OBJECT;

const STATE_UNINTERRUPTABLE: u16 = 54;
const WHIRLWIND_SOUND: i32 = 0x9E3;

#[derive(Clone, Copy)]
struct SavedTarget {
    cast_target: Option<CastTarget>,
    mon_unit: Option<UnitKey>,
    mon_point: Option<(u16, u16)>,
    flag_40: bool,
}

fn save_target(w: &ClientWorld, key: UnitKey) -> SavedTarget {
    let u = w.units.get(&key);
    let (mon_unit, mon_point) = if key.unit_type == MONSTER {
        let who = super::super::critter_path::Who::server(key);
        (
            super::super::critter_path::target_unit(w, who),
            super::super::critter_path::target(w, who),
        )
    } else {
        (None, None)
    };
    SavedTarget {
        cast_target: u.and_then(|u| u.cast_target),
        mon_unit,
        mon_point,
        flag_40: u.is_some_and(|u| u.flag_40),
    }
}

fn set_target(w: &mut ClientWorld, key: UnitKey, target: Option<CastTarget>) {
    if key.unit_type == MONSTER {
        let who = super::super::critter_path::Who::server(key);
        match target {
            Some(CastTarget::Unit(t)) => {
                super::super::critter_path::set_target_unit(w, who, Some(t))
            }
            Some(CastTarget::Point(x, y)) => {
                super::super::critter_path::set_target_unit(w, who, None);
                super::super::critter_path::set_target(w, who, x, y);
            }
            None => super::super::critter_path::set_target_unit(w, who, None),
        }
    }
    if let Some(u) = w.units.get_mut(&key) {
        u.cast_target = target;
    }
}

fn restore_target(w: &mut ClientWorld, key: UnitKey, saved: SavedTarget, restore_flag_40: bool) {
    if key.unit_type == MONSTER {
        let who = super::super::critter_path::Who::server(key);
        super::super::critter_path::set_target_unit(w, who, saved.mon_unit);
        if saved.mon_unit.is_none() {
            if let Some((x, y)) = saved.mon_point {
                super::super::critter_path::set_target(w, who, x, y);
            }
        }
    }
    if let Some(u) = w.units.get_mut(&key) {
        u.cast_target = saved.cast_target;
        if restore_flag_40 {
            u.flag_40 = saved.flag_40;
        }
    }
}

/// S->C 0x99 / 0x9A: item-triggered skill cast on a unit or at coordinates.
pub fn skill_event(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    unit: UnitKey,
    skill: u16,
    level: u8,
    target: SkillTarget,
    w_flag: u16,
) -> Result<i32, HandlerError> {
    if !w.units.contains_key(&unit) {
        return Ok(0);
    }
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let saved = save_target(w, unit);
    let cast_target = match target {
        SkillTarget::Unit(t) => {
            if !w.units.contains_key(&t) {
                return Ok(0);
            }
            CastTarget::Unit(t)
        }
        SkillTarget::Point(x, y) => {
            if x == 0 || y == 0 {
                return Ok(0);
            }
            CastTarget::Point(x, y)
        }
    };
    set_target(w, unit, Some(cast_target));
    if row.itemcastsound > 0 {
        w.objclient.missile_sounds.push(MissileSound::Request {
            id: i32::from(row.itemcastsound),
            missile: unit,
        });
    }
    if row.itemcastoverlay > 0 {
        add_unit_overlay(w, inputs, unit, row.itemcastoverlay as u16, 2);
    }
    let res = client_do_with_w(w, inputs, unit, skill, i32::from(level), w_flag);
    restore_target(w, unit, saved, true);
    res
}

/// S->C 0xA3: progressive / delayed skill effect (Thunder Storm, finishers, Volcano, Armageddon).
#[allow(clippy::too_many_arguments)]
pub fn skill_do_event(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    unit: UnitKey,
    target: Option<UnitKey>,
    skill: u16,
    level: i16,
    x: u32,
    y: u32,
    v: u8,
) -> Result<i32, HandlerError> {
    if !w.units.contains_key(&unit) {
        return Ok(0);
    }
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let level = i32::from(level);
    let saved = save_target(w, unit);
    let default_seed = w
        .units
        .get(&unit)
        .and_then(|u| u.seed)
        .map_or(0, |(lo, _)| lo);
    let mut init_seed = default_seed;

    let res = if row.progressive {
        run_progressive_aura(
            w,
            inputs,
            unit,
            target,
            skill,
            level,
            x,
            y,
            v,
            &row,
            &mut init_seed,
        )
    } else {
        if let Some(t) = target.filter(|t| w.units.contains_key(t)) {
            set_target(w, unit, Some(CastTarget::Unit(t)));
            init_seed = u32::from(v);
        } else if x != 0 && y != 0 {
            if let (Ok(px), Ok(py)) = (u16::try_from(x), u16::try_from(y)) {
                set_target(w, unit, Some(CastTarget::Point(px, py)));
                init_seed = u32::from(v);
            }
        }
        if x != 0 && y == 0 {
            init_seed = x;
        }
        let f = row.cltprgfunc[0];
        if f > 0 && f < TABLE_LEN {
            let ran = dispatch_do_func(w, inputs, unit, f, skill, level, init_seed)?;
            if ran != 0 {
                sound_tail(w, inputs, unit, &row);
            }
            Ok(ran)
        } else {
            Ok(0)
        }
    };
    restore_target(w, unit, saved, false);
    res
}

#[allow(clippy::too_many_arguments)]
fn run_progressive_aura(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    unit: UnitKey,
    target: Option<UnitKey>,
    skill: u16,
    level: i32,
    x: u32,
    y: u32,
    v: u8,
    row: &SkillRow,
    init_seed: &mut u32,
) -> Result<i32, HandlerError> {
    let Ok(aura_state) = u16::try_from(row.aurastate) else {
        return Ok(0);
    };
    let Ok(aura_stat) = u16::try_from(row.aurastat1) else {
        return Ok(0);
    };
    let charge = i32::from(v);
    if let Some(u) = w.units.get_mut(&unit) {
        u.state_lists
            .entry(aura_state)
            .or_default()
            .entry((aura_stat, 0))
            .or_insert(charge);
    }
    if let Some(t) = target.filter(|t| w.units.contains_key(t)) {
        set_target(w, unit, Some(CastTarget::Unit(t)));
    } else if x != 0 && y != 0 {
        if let (Ok(px), Ok(py)) = (u16::try_from(x), u16::try_from(y)) {
            set_target(w, unit, Some(CastTarget::Point(px, py)));
        }
    }
    if x != 0 && y == 0 {
        *init_seed = x;
    }
    let idx = charge.saturating_sub(1);
    if row.prgstack && idx > 0 {
        for step in 0..idx.min(row.cltprgfunc.len() as i32) {
            let f = row.cltprgfunc[step as usize];
            if f > 0 && f < TABLE_LEN {
                if let Some(u) = w.units.get_mut(&unit) {
                    u.state_lists
                        .entry(aura_state)
                        .or_default()
                        .insert((aura_stat, 0), step + 1);
                }
                dispatch_do_func(w, inputs, unit, f, skill, level, *init_seed)?;
            }
        }
        if let Some(u) = w.units.get_mut(&unit) {
            u.state_lists
                .entry(aura_state)
                .or_default()
                .insert((aura_stat, 0), idx + 1);
        }
    }
    let Some(&f) = usize::try_from(idx)
        .ok()
        .and_then(|i| row.cltprgfunc.get(i))
    else {
        return Ok(0);
    };
    if !(0..TABLE_LEN).contains(&f) {
        return Ok(0);
    }
    let mut made = false;
    if row.cltmissile > 0 {
        made = if row.lob {
            lob(w, inputs, unit, row.cltmissile as u32, (0, 0), skill, level)?
        } else {
            cast_missile(w, inputs, unit, skill, level)?
        };
        set_flag_40(w, unit);
    }
    let ran = if f > 0 && !null_entry(f) {
        let r = dispatch_do_func(w, inputs, unit, f, skill, level, *init_seed)?;
        if r != 0 {
            sound_tail(w, inputs, unit, row);
        }
        r
    } else {
        set_flag_40(w, unit);
        i32::from(made)
    };
    Ok(ran | i32::from(made))
}

/// S->C 0x73: server-sent client missile create.
#[allow(clippy::too_many_arguments)]
pub fn client_missile_event(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    owner: Option<UnitKey>,
    class: u16,
    x: u32,
    y: u32,
    tx: u32,
    ty: u32,
    current_frame: u16,
    source: UnitKey,
    pierce: u8,
    level: u8,
) -> Result<Option<UnitKey>, HandlerError> {
    if !valid_missile(inputs, i32::from(class)) {
        return Ok(None);
    }
    let mut flags = flag::POSITION;
    if tx != 0 && ty != 0 {
        flags |= flag::TARGET_ABSOLUTE;
    }
    let rec = CreateRecord {
        flags,
        owner,
        class: u32::from(class),
        x: x as i32,
        y: y as i32,
        tx: tx as i32,
        ty: ty as i32,
        level: i32::from(level),
        ..CreateRecord::default()
    };
    let Some(mkey) = create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)? else {
        return Ok(None);
    };
    if let Some(m) = w.objclient.missiles.get_mut(&mkey) {
        m.owner = Some(source);
        if pierce != 0 {
            m.pierce = u32::from(pierce);
        }
        m.current = i32::from(current_frame);
        let frames = m.anim_len >> 8;
        if frames > 0 {
            if let Some(u) = w.objclient.set_c.get_mut(&mkey) {
                if let Some((lo, hi)) = u.seed {
                    let mut seed = d2_sim::rng::Seed::new(lo, hi);
                    let r = seed.roll(frames);
                    u.seed = Some((seed.lo, seed.hi));
                    m.frame = (r as i32) << 8;
                }
            }
        }
    }
    Ok(Some(mkey))
}

/// S->C 0xA5: skill end effect for Charge (67), Whirlwind (76), and Leap / Leap Attack (77, 78).
pub fn skill_end_event(w: &mut ClientWorld, unit: UnitKey, skill: u16, srvdofunc: i16) {
    let set_done_flag = |w: &mut ClientWorld| {
        if let Some(e) = w
            .units
            .get_mut(&unit)
            .and_then(|u| u.skills.as_mut())
            .and_then(|l| l.entries.iter_mut().find(|e| e.skill == skill))
        {
            if e.flags & 1 != 0 {
                e.flags |= 2;
            }
        }
    };
    match srvdofunc {
        67 => {
            set_done_flag(w);
            if let Some(u) = w.units.get_mut(&unit) {
                u.states.remove(&STATE_UNINTERRUPTABLE);
            }
        }
        76 => {
            set_done_flag(w);
            w.objclient
                .missile_sounds
                .push(MissileSound::StopOwnerGroup {
                    owner: unit,
                    id: WHIRLWIND_SOUND,
                });
        }
        77 | 78 => {
            let dest = w
                .units
                .get(&unit)
                .and_then(|u| u.skills.as_ref())
                .and_then(|l| l.current.and_then(|i| l.entries.get(i)))
                .and_then(|e| {
                    let (x, y) = (u16::try_from(e.param).ok()?, u16::try_from(e.param2).ok()?);
                    (x != 0 && y != 0).then_some((x, y))
                });
            if let (Some(pos), Some(u)) = (dest, w.units.get_mut(&unit)) {
                u.position = Some(pos);
            }
        }
        _ => {}
    }
}

fn aura_tier_offset(w: &ClientWorld, key: UnitKey, row: &SkillRow) -> i32 {
    if !row.progressive || row.aurastate < 0 || row.aurastat1 < 0 {
        return 0;
    }
    let Some(state) = u16::try_from(row.aurastate).ok() else {
        return 0;
    };
    let Some(stat) = u16::try_from(row.aurastat1).ok() else {
        return 0;
    };
    let Some(val) = w
        .units
        .get(&key)
        .and_then(|u| u.state_lists.get(&state))
        .and_then(|l| l.get(&(stat, 0)).copied())
    else {
        return 0;
    };
    val.clamp(1, 3) - 1
}

/// `cltdofunc` 9: circular burst of aura-level missiles around the target.
pub(super) fn aura_missile_at_target(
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
    let mut radius = if inputs.skill_tables.is_some() {
        let r = prog_calc(w, inputs, key, skill, level)?;
        if r <= 0 {
            skill_calc(w, inputs, key, skill, level, |s| s.aurarangecalc)?
        } else {
            r
        }
    } else {
        1
    };
    if radius <= 0 {
        radius = 1;
    }
    let (cx, cy) = match path_target_unit(w, key).and_then(|t| w.units.get(&t).map(|u| u.cell())) {
        Some((x, y)) => (i32::from(x), i32::from(y)),
        None => {
            let (x, y) = cast_target_point(w, key);
            if x == 0 || y == 0 {
                return Ok(0);
            }
            (x, y)
        }
    };
    let mut seed = d2_sim::rng::Seed::init_low(cx as u32);
    let max_sq = radius.saturating_mul(radius);
    let range = radius.saturating_mul(2);
    let mut rec = CreateRecord {
        flags: flag::POSITION,
        owner: Some(key),
        class: m as u32,
        skill: i32::from(skill),
        level,
        ..CreateRecord::default()
    };
    for _ in 0..max_sq.min(256) {
        let dx = radius - seed.roll(range) as i32;
        let dy = radius - seed.roll(range) as i32;
        if dx * dx + dy * dy <= max_sq {
            rec.x = cx + dx;
            rec.y = cy + dy;
            create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)?;
        }
    }
    Ok(1)
}

/// `cltdofunc` 10: ring of 64 aura-level missiles at the target unit with table velocity.
pub(super) fn aura_missiles_on_target_velocity(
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
    let Some(mrow) = usize::try_from(m)
        .ok()
        .and_then(|i| inputs.tables.missiles.get(i))
    else {
        return Ok(0);
    };
    let Some(target) = path_target_unit(w, key) else {
        return Ok(0);
    };
    let v = mrow.vel + mrow.vel_lev * level / 8;
    ring_at(w, inputs, key, target, m as u32, skill, level, v)?;
    Ok(1)
}

/// `cltdofunc` 11 and 83: stepped spread of aura-level missiles from the target unit.
pub(super) fn aura_clt_create_missile_at_target(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
    init_seed: u32,
) -> Result<i32, HandlerError> {
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let m = missile_class(w, key, &row);
    if !valid_missile(inputs, m) {
        return Ok(0);
    }
    let Some(target) = path_target_unit(w, key) else {
        return Ok(0);
    };
    let Some((tx, ty)) = w.units.get(&target).map(|u| u.cell()) else {
        return Ok(0);
    };
    let mut step = if inputs.skill_tables.is_some() {
        let r = prog_calc(w, inputs, key, skill, level)?;
        if r <= 0 {
            skill_calc(w, inputs, key, skill, level, |s| s.aurarangecalc)?
        } else {
            r
        }
    } else {
        8
    };
    if step <= 0 {
        step = 8;
    }
    let mut seed = d2_sim::rng::Seed::init_low(init_seed);
    let mut rec = CreateRecord {
        flags: flag::POSITION | flag::TARGET_RELATIVE,
        owner: Some(key),
        class: m as u32,
        x: i32::from(tx),
        y: i32::from(ty),
        skill: i32::from(skill),
        level,
        ..CreateRecord::default()
    };
    let mut idx = 0usize;
    while idx < 64 {
        (rec.tx, rec.ty) = d2_sim::skills::use_::bodies::ring_offset(idx);
        let _ = seed.step();
        if let Some(mk) = create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)? {
            if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
                mm.d28 = row.param1.wrapping_add(1);
            }
        }
        idx += step as usize;
    }
    Ok(1)
}

/// `cltdofunc` 12 & 13: progressive overlay + sound on target (12) or caster (13).
pub(super) fn aura_state_overlay(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    on_target: bool,
) -> Result<i32, HandlerError> {
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let host = if on_target {
        let Some(t) = path_target_unit(w, key) else {
            return Ok(0);
        };
        t
    } else {
        key
    };
    let offset = aura_tier_offset(w, key, &row);
    if row.prgoverlay > 0 {
        let ov = (i32::from(row.prgoverlay) + offset).max(0) as u16;
        add_unit_overlay(w, inputs, host, ov, 2);
    }
    if row.prgsound > 0 {
        let snd = i32::from(row.prgsound) + offset;
        w.objclient.missile_sounds.push(MissileSound::Request {
            id: snd,
            missile: key,
        });
    }
    Ok(1)
}

/// `cltdofunc` 14: spawn aura-level missile at the cast target coordinates.
pub(super) fn aura_cast_attack_at_coords(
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
    let _ = cast_at(w, inputs, key, m, skill, level)?;
    Ok(1)
}

/// `cltdofunc` 15: scatter `prog_calc` aura-level projectiles around the cast target.
pub(super) fn aura_projectile_missile(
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
    let (tx, ty) = cast_target_point(w, key);
    if tx == 0 || ty == 0 {
        return Ok(0);
    }
    let count = if inputs.skill_tables.is_some() {
        prog_calc(w, inputs, key, skill, level)?
    } else {
        1
    };
    if count <= 0 {
        return Ok(0);
    }
    let mut seed = d2_sim::rng::Seed::init_low(tx as u32);
    let mut rec = CreateRecord {
        flags: flag::POSITION | flag::TARGET_RELATIVE,
        owner: Some(key),
        class: m as u32,
        x: tx,
        y: ty,
        skill: i32::from(skill),
        level,
        ..CreateRecord::default()
    };
    for _ in 0..count.min(64) {
        let mut dx = (seed.step() % 40) as i32 - 20;
        let dy = (seed.step() % 40) as i32 - 20;
        if dx == 0 && dy == 0 {
            dx = 20;
        }
        rec.tx = dx;
        rec.ty = dy;
        if let Some(mk) = create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)? {
            if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
                mm.d28 = seed.lo as i32;
                mm.d2c = ((dy as u16 as u32) << 16 | (dx as u16 as u32)) as i32;
            }
        }
    }
    Ok(1)
}

/// `cltdofunc` 84: Thunder Storm bolt dropping onto the target unit.
pub(super) fn thunder_storm_bolt(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
) -> Result<i32, HandlerError> {
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let m = i32::from(row.cltmissile_abc[0]);
    if !valid_missile(inputs, m) {
        return Ok(0);
    }
    let Some(target) = path_target_unit(w, key) else {
        return Ok(1);
    };
    let Some((tx, ty)) = w.units.get(&target).map(|u| u.cell()) else {
        return Ok(1);
    };
    if let Some(mk) = create_at(
        w,
        inputs,
        key,
        m,
        (i32::from(tx), i32::from(ty)),
        skill,
        level,
    )? {
        if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
            mm.motion.pos = [0, 0, 0x118 << 11];
            mm.motion.vel = [0, 0, (-0x28i32) << 11];
            mm.motion.flags |= 1;
        }
    }
    Ok(1)
}

/// `cltdofunc` 91: Volcano / Armageddon dual missile at target coordinates.
pub(super) fn dual_missile_at_coords(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
    init_seed: u32,
) -> Result<i32, HandlerError> {
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let (tx, ty) = cast_target_point(w, key);
    if tx == 0 || ty == 0 {
        return Ok(0);
    }
    let m1 = i32::from(row.cltmissile_abc[0]);
    if valid_missile(inputs, m1) {
        create_at(w, inputs, key, m1, (tx, ty), skill, level)?;
    }
    let m2 = i32::from(row.cltmissile_abc[1]);
    if valid_missile(inputs, m2) {
        if let Some(mk) = create_at(w, inputs, key, m2, (tx, ty), skill, level)? {
            if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
                mm.d28 = init_seed as i32;
            }
        }
    }
    Ok(1)
}

/// `cltdofunc` 92: dual falling missiles with Z motion offsets (Armageddon / Diablogeddon).
pub(super) fn dual_missile_with_z(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
) -> Result<i32, HandlerError> {
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let (ox, oz, vx, vz) = if inputs.skill_tables.is_some() {
        let range = skill_calc(w, inputs, key, skill, level, |s| s.aurarangecalc)?;
        let a = skill_calc(w, inputs, key, skill, level, |s| s.cltcalc1)?;
        let b = skill_calc(w, inputs, key, skill, level, |s| s.cltcalc2)?;
        let c = skill_calc(w, inputs, key, skill, level, |s| s.cltcalc3)?;
        if range <= 0 || a <= 0 || b <= 0 || c <= 0 {
            return Ok(0);
        }
        (c.wrapping_mul(a), b.wrapping_mul(a), -c, -b)
    } else {
        (0, 0, 0, 0)
    };
    let (tx, ty) = cast_target_point(w, key);
    if tx == 0 || ty == 0 {
        return Ok(0);
    }
    for &m in &row.cltmissile_abc[..2] {
        if valid_missile(inputs, i32::from(m)) {
            if let Some(mk) = create_at(w, inputs, key, i32::from(m), (tx, ty), skill, level)? {
                if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
                    mm.motion.pos = [ox << 11, 0, oz << 11];
                    mm.motion.vel = [vx << 11, 0, vz << 11];
                    mm.motion.flags |= 1;
                }
            }
        }
    }
    Ok(1)
}

/// `cltdofunc` 93: CorpseCycler / VineCycler blood spray + `cltmissileb` on target unit.
pub(super) fn blood_and_missile_b(
    w: &mut ClientWorld,
    inputs: &ModelInputs,
    key: UnitKey,
    skill: u16,
    level: i32,
) -> Result<i32, HandlerError> {
    let Some(row) = inputs.tables.skills.get(usize::from(skill)).copied() else {
        return Ok(0);
    };
    let m = i32::from(row.cltmissile_abc[1]);
    if !valid_missile(inputs, m) {
        return Ok(0);
    }
    let Some(target) = path_target_unit(w, key) else {
        return Ok(0);
    };
    super::super::blood_spray::spray(w, inputs, target, 3, false)?;
    let rec = CreateRecord {
        owner: Some(target),
        origin: Some(target),
        class: m as u32,
        skill: i32::from(skill),
        level,
        ..CreateRecord::default()
    };
    create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)?;
    Ok(1)
}

/// `cltdofunc` 96: offset missile from caster+target delta toward target coordinates.
pub(super) fn offset_missile_count(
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
    set_flag_40(w, key);
    let count = if inputs.skill_tables.is_some() {
        calc1(w, inputs, key, skill, level)?
    } else {
        0
    };
    let Some((ux, uy)) = w.units.get(&key).map(|u| u.cell()) else {
        return Ok(0);
    };
    let (ox, oy) = path_target_unit(w, key)
        .and_then(|t| w.units.get(&t).map(|u| u.cell()))
        .map_or((0, 0), |(tx, ty)| {
            (i32::from(tx) - i32::from(ux), i32::from(ty) - i32::from(uy))
        });
    let (tx, ty) = cast_target_point(w, key);
    if tx == 0 || ty == 0 {
        return Ok(0);
    }
    let rec = CreateRecord {
        flags: flag::POSITION | flag::TARGET_ABSOLUTE,
        owner: Some(key),
        class: m as u32,
        x: i32::from(ux) + ox,
        y: i32::from(uy) + oy,
        tx,
        ty,
        skill: i32::from(skill),
        level,
        ..CreateRecord::default()
    };
    let Some(mk) = create(w, &inputs.tables.missiles, &rec, inputs.high_light_quality)? else {
        return Ok(0);
    };
    if let Some(mm) = w.objclient.missiles.get_mut(&mk) {
        mm.d28 = count;
    }
    Ok(1)
}

/// Helper to spawn a client missile at an object or unit position (used by object skill events).
#[allow(dead_code)]
fn unit_is_object(key: UnitKey) -> bool {
    key.unit_type == OBJECT
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::client_do::test_util::*;
    use crate::bridge::world::ClientUnit;

    const TARGET: UnitKey = UnitKey::new(MONSTER, 9);

    fn world_with_target() -> (ClientWorld, UnitKey) {
        let (mut w, key) = world();
        let mut t = ClientUnit::new(TARGET);
        t.position = Some((5010, 5004));
        w.units.insert(TARGET, t);
        (w, key)
    }

    #[test]
    fn skill_event_item_cast_creates_missile_overlay_sound_and_restores_target() {
        let (mut w, key) = world_with_target();
        w.units.get_mut(&key).unwrap().cast_target = Some(CastTarget::Point(4999, 4999));
        let mut i = inputs(25);
        i.tables.skills[usize::from(FROST_NOVA)].itemcastsound = 77;
        i.tables.skills[usize::from(FROST_NOVA)].itemcastoverlay = 42;
        i.tables.skills[usize::from(FROST_NOVA)].dosound = 88;
        i.tables.skills[usize::from(FROST_NOVA)].tgtsound = 99;
        i.tables.skills[usize::from(FROST_NOVA)].tgtoverlay = 43;

        let r = skill_event(&mut w, &i, key, FROST_NOVA, 3, SkillTarget::Unit(TARGET), 1).unwrap();
        assert_eq!(r, 1);
        assert_eq!(missiles(&w).len(), 64);
        assert!(w.hit_overlays.iter().any(|o| o.unit == key && o.id == 42));
        assert!(w
            .hit_overlays
            .iter()
            .any(|o| o.unit == TARGET && o.id == 43));
        assert!(w.objclient.missile_sounds.contains(&MissileSound::Request {
            id: 77,
            missile: key
        }));
        assert!(w.objclient.missile_sounds.contains(&MissileSound::Request {
            id: 88,
            missile: key
        }));
        assert!(w.objclient.missile_sounds.contains(&MissileSound::Request {
            id: 99,
            missile: TARGET
        }));
        assert_eq!(
            w.units[&key].cast_target,
            Some(CastTarget::Point(4999, 4999))
        );
        assert!(!w.units[&key].flag_40);
    }

    #[test]
    fn skill_do_thunder_storm_spawns_falling_bolt_and_sound() {
        let (mut w, key) = world_with_target();
        let mut i = inputs(0);
        i.tables.skills[usize::from(FROST_NOVA)].cltprgfunc = [84, 0, 0];
        i.tables.skills[usize::from(FROST_NOVA)].cltmissile_abc = [CLASS as i16, -1, -1];
        i.tables.skills[usize::from(FROST_NOVA)].dosound = 1234;

        let r = skill_do_event(&mut w, &i, key, Some(TARGET), FROST_NOVA, 5, 0, 0, 0).unwrap();
        assert_eq!(r, 1);
        let ms = missiles(&w);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].pos, (5010 << 16 | 0x8000, 5004 << 16 | 0x8000));
        assert_eq!(ms[0].motion.pos, [0, 0, 0x118 << 11]);
        assert_eq!(ms[0].motion.vel, [0, 0, (-0x28i32) << 11]);
        assert!(w.objclient.missile_sounds.contains(&MissileSound::Request {
            id: 1234,
            missile: key
        }));
    }

    #[test]
    fn skill_do_progressive_finisher_runs_stack_and_overlay() {
        let (mut w, key) = world_with_target();
        let mut i = inputs(0);
        let row = &mut i.tables.skills[usize::from(FROST_NOVA)];
        row.progressive = true;
        row.prgstack = true;
        row.aurastate = 10;
        row.aurastat1 = 319;
        row.cltprgfunc = [12, 10, 0];
        row.prgoverlay = 50;
        row.prgsound = 300;
        row.cltmissile_abc = [CLASS as i16, CLASS as i16, CLASS as i16];

        let r = skill_do_event(&mut w, &i, key, Some(TARGET), FROST_NOVA, 4, 0, 0, 2).unwrap();
        assert_eq!(r, 1);
        assert!(w
            .hit_overlays
            .iter()
            .any(|o| o.unit == TARGET && o.id == 50));
        assert!(w.objclient.missile_sounds.contains(&MissileSound::Request {
            id: 300,
            missile: key
        }));
        assert_eq!(missiles(&w).len(), 64);
    }

    #[test]
    fn client_missile_event_creates_set_c_missile_with_source_and_frame() {
        let (mut w, key) = world_with_target();
        let i = inputs(0);
        let mk = client_missile_event(
            &mut w,
            &i,
            Some(key),
            CLASS as u16,
            5005,
            5006,
            5010,
            5004,
            12,
            TARGET,
            3,
            7,
        )
        .unwrap()
        .expect("missile created");
        let m = w.objclient.missiles[&mk];
        assert_eq!(m.owner, Some(TARGET));
        assert_eq!(m.pierce, 3);
        assert_eq!(m.current, 12);
        assert_eq!(m.level, 7);
    }

    #[test]
    fn skill_end_event_handles_charge_and_whirlwind() {
        let (mut w, key) = world();
        w.units
            .get_mut(&key)
            .unwrap()
            .states
            .insert(STATE_UNINTERRUPTABLE);
        skill_end_event(&mut w, key, 107, 67);
        assert!(!w.units[&key].states.contains(&STATE_UNINTERRUPTABLE));
        skill_end_event(&mut w, key, 151, 76);
        assert!(w
            .objclient
            .missile_sounds
            .contains(&MissileSound::StopOwnerGroup {
                owner: key,
                id: WHIRLWIND_SOUND
            }));
    }
}
