use super::*;
use crate::bridge::items::{mode, ItemArtRow};
use crate::bridge::world::{
    ClientUnit, ItemData, ItemRecord, KindData, PetRecord, PlayerData, UnitKey, MONSTER,
    PET_HIRELING, PLAYER,
};
use crate::ui::panel::StringLookup;
use crate::ui::states::id;

struct MercStrs;

impl StringLookup for MercStrs {
    fn get(&self, _key: &str) -> Option<&[u16]> {
        None
    }
    fn get_id(&self, id: u16) -> Option<&[u16]> {
        match id {
            0x0400 => Some(&[b'K' as u16, b'y' as u16, b'l' as u16, b'e' as u16]),
            0x0FD9 => Some(&[b'L' as u16, b'v' as u16, b'l' as u16]),
            0x0FE4 => Some(&[b'L' as u16, b'i' as u16, b'f' as u16, b'e' as u16]),
            0x0FDC => Some(&[b'S' as u16, b't' as u16, b'r' as u16]),
            _ => None,
        }
    }
}

fn item_stream(m: u8, body: u8, code: &[u8; 4]) -> Vec<u8> {
    use d2_proto::item_bits::hflag;
    let bits: Vec<(u32, u32)> = vec![
        (hflag::COMPACT | hflag::IDENTIFIED, 32),
        (0x65, 10),
        (u32::from(m), 3),
        (u32::from(body), 4),
        (0, 4),
        (0, 4),
        (0, 3),
        (u32::from_le_bytes(*code), 32),
    ];
    let (mut out, mut acc, mut n) = (Vec::new(), 0u64, 0u32);
    for (v, w) in bits {
        acc |= u64::from(v) << n;
        n += w;
        while n >= 8 {
            out.push(acc as u8);
            acc >>= 8;
            n -= 8;
        }
    }
    if n > 0 {
        out.push(acc as u8);
    }
    out
}

fn merc_world() -> (ClientWorld, UnitKey) {
    let p = UnitKey::new(PLAYER, 1);
    let mut w = ClientWorld {
        expansion: 1,
        local_player: Some(p),
        ..Default::default()
    };
    let mut pu = ClientUnit::new(p);
    pu.class = 1;
    pu.mode = 1;
    pu.kind = KindData::Player(PlayerData::default());
    w.units.insert(p, pu);

    let m = UnitKey::new(MONSTER, 50);
    let mut mu = ClientUnit::new(m);
    mu.class = 0x10F;
    mu.stats.insert(0, 45);
    mu.stats.insert(2, 60);
    mu.stats.insert(6, 120 << 8);
    mu.stats.insert(7, 120 << 8);
    mu.stats.insert(12, 8);
    mu.stats.insert(13, 12500);
    mu.stats.insert(21, 5);
    mu.stats.insert(22, 10);
    mu.stats.insert(30, 15000);
    mu.stats.insert(31, 40);
    mu.stats.insert(39, 25);
    w.units.insert(m, mu);
    w.pets.push(PetRecord {
        pet_type: PET_HIRELING,
        class: 0x10F,
        pet: 50,
        owner: 1,
        f1c: 75,
        extra: Some([0, 0x0400, 0]),
        gone: false,
    });
    (w, m)
}

#[test]
fn merc_inv_draws_background_stats_empty_slots_and_closes() {
    let mut u = ui(Some(areas()), true);
    let (w, _) = merc_world();
    u.send(
        &w,
        UiEvent::Action(ActionId(Action::ToggleHireling.index() as u16)),
    );
    assert!(u.ui.is_open(id::MERC_INV));

    let ctx = UiCtx {
        tick: 1,
        world: &w,
        strings: &MercStrs,
    };
    let mut draws = Vec::new();
    u.root.draw(&ctx, &mut draws);
    let files = u.ui.files();
    let npcinv_id = files.id("panel\\npcinv").expect("npcinv registered");
    let bg_frames: Vec<u32> = draws
        .iter()
        .filter_map(|d| match d {
            UiDraw::Image(r) if r.image.file == npcinv_id => {
                assert!(r.clip.w > 0 && r.clip.h > 0);
                Some(r.image.frame)
            }
            _ => None,
        })
        .collect();
    assert_eq!(bg_frames, vec![0, 1, 2, 3]);

    let armor_id = files.id("panel\\inv_armor").unwrap();
    assert!(draws
        .iter()
        .any(|d| matches!(d, UiDraw::Image(r) if r.image.file == armor_id)));

    let texts: Vec<String> = draws
        .iter()
        .filter_map(|d| match d {
            UiDraw::Text(t) => Some(String::from_utf16_lossy(&t.text)),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t == "Kyle"),
        "merc name missing: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "90 / 120"),
        "merc life missing: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "12,500"),
        "merc xp missing: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "45"),
        "merc str missing: {texts:?}"
    );

    let close = u
        .root
        .ui_elements(&ctx)
        .into_iter()
        .find(|e| e.id == "merc_inv.close")
        .expect("merc_inv.close");
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: close.at,
        },
    );
    u.send(
        &w,
        UiEvent::Release {
            button: PointerButton::Left,
            at: close.at,
        },
    );
    assert!(!u.ui.is_open(id::MERC_INV));
}

#[test]
fn merc_inv_unequip_and_equip_send_0x61() {
    let mut u = ui(Some(areas()), true);
    let mut art = ItemArtRows::default();
    art.0.insert(
        *b"cap ",
        ItemArtRow {
            inv_w: 1,
            inv_h: 1,
            inv_file: "invcap".into(),
            flippy_file: String::new(),
            beltable: false,
        },
    );
    u.ui.set_item_art(art);
    u.ui.set_item_tips(crate::ui::item_tip::tests::tips());

    let (mut w, merc) = merc_world();
    let helm_key = UnitKey::new(4, 99);
    let mut helm = ClientUnit::new(helm_key);
    helm.kind = KindData::Item(ItemData {
        flags: 0x10,
        last: Some(ItemRecord {
            id: 0x9D,
            action: 0x06,
            category: 0,
            owner: Some(merc),
            seq: 1,
            stream: item_stream(mode::BODY, 1, b"cap "),
        }),
        ..ItemData::default()
    });
    w.units.insert(helm_key, helm);

    u.send(
        &w,
        UiEvent::Action(ActionId(Action::ToggleHireling.index() as u16)),
    );
    assert!(u.ui.is_open(id::MERC_INV));

    let ctx = UiCtx {
        tick: 1,
        world: &w,
        strings: &MercStrs,
    };
    let head = u
        .root
        .ui_elements(&ctx)
        .into_iter()
        .find(|e| e.id == "merc_inv.slot(1)")
        .expect("merc_inv.slot(1)");
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: head.at,
        },
    );
    u.send(
        &w,
        UiEvent::Release {
            button: PointerButton::Left,
            at: head.at,
        },
    );
    let intents: Vec<Vec<u8>> = u.root.take_intents().into_iter().map(|i| i.0).collect();
    assert_eq!(intents, vec![vec![0x61, 1, 0]]);

    // Now hold a cap on the cursor and click the head slot -> sends [0x61, 0, 0].
    let cur_key = UnitKey::new(4, 100);
    let mut cur = ClientUnit::new(cur_key);
    cur.kind = KindData::Item(ItemData {
        flags: 0x10,
        last: Some(ItemRecord {
            id: 0x9C,
            action: 0x04,
            category: 0,
            owner: w.local_player,
            seq: 2,
            stream: item_stream(mode::CURSOR, 0, b"cap "),
        }),
        ..ItemData::default()
    });
    w.units.insert(cur_key, cur);
    let lp = w.local_player.unwrap();
    if let KindData::Player(pd) = &mut w.units.get_mut(&lp).unwrap().kind {
        pd.cursor_item = Some(100);
    }
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: head.at,
        },
    );
    u.send(
        &w,
        UiEvent::Release {
            button: PointerButton::Left,
            at: head.at,
        },
    );
    let intents: Vec<Vec<u8>> = u.root.take_intents().into_iter().map(|i| i.0).collect();
    assert_eq!(intents, vec![vec![0x61, 0, 0]]);
}
