use super::super::world::{ClientUnit, MonsterClass, MonsterSetup, PLAYER};
use super::*;

const STATE: u16 = 142;

fn inputs() -> ModelInputs {
    let mut i = ModelInputs::default();
    i.tables.monsters = vec![None; 560];
    for (class, frames) in [(543, 8), (559, 12), (461, 16)] {
        let mut c = MonsterClass {
            setup: Some(MonsterSetup {
                is_att: class == 461,
                ..MonsterSetup::default()
            }),
            ..MonsterClass::default()
        };
        for m in [1, 2, 8] {
            c.anims[m] = Some((frames, 256));
        }
        i.tables.monsters[class] = Some(c);
    }
    i
}

/// A monster of class 543 in `mode` whose state list names `new`.
fn changed(unit_type: u8, mode: u32, new: Option<i32>) -> ClientUnit {
    let i = inputs();
    let key = UnitKey::new(unit_type, 7);
    let mut w = ClientWorld::default();
    let mut u = ClientUnit::new(key);
    u.class = 543;
    u.mode = mode;
    u.position = Some((90, 11));
    u.seed = Some((1, 666));
    u.stats.insert(6, 100);
    u.states.insert(STATE);
    if let Some(c) = new {
        u.state_lists
            .insert(STATE, [((STAT_NEW_CLASS, 0), c)].into());
    }
    w.units.insert(key, u);
    set(&mut w, &i, key, STATE).unwrap();
    w.units.remove(&key).unwrap()
}

#[test]
fn baal_leaves_his_throne_in_his_walking_form() {
    let u = changed(MONSTER, 1, Some(559));
    assert_eq!((u.class, u.mode, u.frame_count), (559, 1, 12 << 8));
    assert_eq!(u.stats[&6], FULL_LIFE);
    assert!(u.states.contains(&STATE));
}

#[test]
fn a_whipped_minion_keeps_its_skill_mode() {
    let u = changed(MONSTER, 8, Some(461));
    assert_eq!((u.class, u.mode, u.frame_count), (461, 8, 16 << 8));
    assert!(u.flag_4);
}

#[test]
fn without_a_named_class_the_unit_stays() {
    assert_eq!(changed(MONSTER, 2, None).class, 543);
    assert_eq!(changed(PLAYER, 2, Some(559)).class, 543);
}

#[test]
fn a_dying_fetish_shaman_becomes_the_rider() {
    let mut i = inputs();
    let key = UnitKey::new(MONSTER, 7);
    let dying = |i: &ModelInputs| {
        let mut w = ClientWorld::default();
        let mut u = ClientUnit::new(key);
        (u.class, u.mode, u.position) = (543, 1, Some((90, 11)));
        w.units.insert(key, u);
        split_at_death(&mut w, i, key, 543).unwrap();
        w.units[&key].class
    };
    assert_eq!(dying(&i), 543);
    i.tables.monsters[543].as_mut().unwrap().death_class = Some(461);
    assert_eq!(dying(&i), 461);
}

#[test]
fn the_fallen_mount_lies_dead_when_its_death_is_over() {
    let mut i = inputs();
    for (falls, mode) in [(true, 12), (false, 0)] {
        let row = i.tables.monsters[543].as_mut().unwrap();
        row.spl_end_death = falls;
        row.anims[12] = Some((1, 256));
        let mut w = ClientWorld::default();
        let key = create_client_unit(&mut w, MONSTER, 543, 90, 11).unwrap();
        let u = w.objclient.set_c.get_mut(&key).unwrap();
        (u.mode, u.frame, u.frame_count, u.speed) = (0, 7 << 8, 8 << 8, Some(256));
        super::super::critter_path::update(&mut w, &i, key);
        assert_eq!(w.objclient.set_c[&key].mode, mode);
    }
}

#[test]
fn dismounted_fetish_rider_is_selectable_and_attackable_after_0x08_and_0x07() {
    use super::super::modes::mode_request;
    use super::super::output::Outputs;
    let mut i = inputs();
    i.tables.monsters[543].as_mut().unwrap().death_class = Some(461);
    let rider_row = i.tables.monsters[461].as_mut().unwrap();
    rider_row.modes = 1 << 1;
    rider_row.setup.as_mut().unwrap().is_sel = true;
    let key = UnitKey::new(MONSTER, 7);
    let mut w = ClientWorld::default();
    let mut u = ClientUnit::new(key);
    (u.class, u.mode, u.position) = (543, 1, Some((90, 11)));
    w.units.insert(key, u);
    let out = Outputs::default();
    // 0x08 splits the dying shaman into rider class 461 and runs death_switch (clearing flags).
    mode_request(&mut w, &i, key, 0x08, [0; 7], &out).unwrap();
    assert_eq!(w.units[&key].class, 461);
    assert_eq!(w.units[&key].flag_2, Some(false));
    // 0x07 (neutral / reinit) restores selectability and attackability for the dismounted rider.
    mode_request(&mut w, &i, key, 0x07, [90, 11, 0, 0, 0, 0, 0], &out).unwrap();
    let rider = &w.units[&key];
    assert_eq!(rider.class, 461);
    assert_eq!(rider.flag_2, Some(true));
    assert!(rider.flag_4);
}
