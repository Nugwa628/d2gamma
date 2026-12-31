use super::*;
use crate::bridge::items::{mode, ItemArtRow};
use crate::bridge::skills::{SkillEntry, SkillList};
use crate::bridge::world::{ClientUnit, KindData, UnitKey, PLAYER};
use crate::ui::item_tip_build::{ItemText, TipCtx, TipUnit};
use crate::ui::item_tip_world::WorldUnit;
use crate::ui::panels::inv_items::tests::world as item_world;
use crate::ui::panels::shop::TxKind;
use crate::ui::states::id;
use d2_data::tables::{Record, Skills};
use d2_sim::items::tables::{ItemRec, ItemTables};
use d2_sim::skills::SkillTables;

const INV_00: Point = Point::new(419 + 14, 315 + 14);

fn compact_item_stream(code: &[u8; 4], flags: u32) -> Vec<u8> {
    use d2_proto::item_bits::hflag;
    let bits: Vec<(u32, u32)> = vec![
        (hflag::COMPACT | flags, 32),
        (0x65, 10),
        (u32::from(mode::STORED), 3),
        (0, 4),
        (0, 4),
        (0, 4),
        (1, 3),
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

fn shop_fixture() -> (Ui, ClientWorld) {
    let mut u = ui(Some(areas()), true);
    u.ui.set_item_tips(crate::ui::item_tip::tests::tips());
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
    u.ui.set_item_frame_sizes(BTreeMap::from([("invcap".to_string(), (28, 28))]));
    let mut w = item_world(&[(9, mode::STORED, (0, 0, 0, 1), b"cap ")], None);
    let p = w.local_player.unwrap();
    w.units.get_mut(&p).unwrap().mode = 1;
    let unit = w.units.get_mut(&UnitKey::new(4, 9)).unwrap();
    if let KindData::Item(d) = &mut unit.kind {
        d.flags = 0x10;
        d.last.as_mut().unwrap().stream = compact_item_stream(b"cap ", 0x10);
    }
    let prices = ShopPrices::default();
    prices.set(9, 123);
    u.ui.set_shop_prices(prices);
    u.ui.before_event(UiEvent::CursorMoved(Point::new(0, 0)), &w);
    u.ui.open_shop(50, 154);
    u.ui.sync_root(&mut u.root);
    assert!(u.ui.is_open(id::NPC_SHOP));
    (u, w)
}

fn tip_texts(u: &Ui, w: &ClientWorld) -> Vec<String> {
    let ctx = UiCtx {
        tick: 0,
        world: w,
        strings: &NoStrings,
    };
    let mut out = Vec::new();
    u.root.draw(&ctx, &mut out);
    out.into_iter()
        .filter_map(|d| match d {
            UiDraw::Text(t) => Some(String::from_utf16_lossy(&t.text)),
            _ => None,
        })
        .collect()
}

#[test]
fn shop_sell_mode_and_player_item_sell_repair_tooltips() {
    let (mut u, w) = shop_fixture();
    u.send(&w, UiEvent::CursorMoved(INV_00));
    let texts = tip_texts(&u, &w);
    assert!(
        texts.iter().any(|t| t.contains("Sell value: 123")),
        "expected Sell value in player tooltip with shop open, got {texts:?}"
    );

    // Click Charsi's Sell button (index 1, base_frame 4) -> enters sell_mode.
    let ctx = UiCtx {
        tick: 0,
        world: &w,
        strings: &NoStrings,
    };
    let sell_btn = u
        .root
        .ui_elements(&ctx)
        .into_iter()
        .find(|e| e.id == "shop.button(1)")
        .expect("shop.button(1) exposed");
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: sell_btn.at,
        },
    );
    assert!(u.ui.shop_state().sell_mode());
    assert!(!u.ui.shop_state().repair_mode());

    // Clicking player item in sell mode opens Sell confirm dialog with price 123.
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: INV_00,
        },
    );
    let (kind, _) = u.ui.shop_state().confirm().expect("sell confirm dialog");
    assert_eq!(kind, TxKind::Sell);

    // Click Charsi's Repair button (index 2, base_frame 6) -> enters repair_mode.
    let rep_btn = u
        .root
        .ui_elements(&ctx)
        .into_iter()
        .find(|e| e.id == "shop.button(2)")
        .expect("shop.button(2) exposed");
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: rep_btn.at,
        },
    );
    assert!(u.ui.shop_state().repair_mode());
    assert!(!u.ui.shop_state().sell_mode());
    u.send(&w, UiEvent::CursorMoved(INV_00));
    let texts = tip_texts(&u, &w);
    assert!(
        texts.iter().any(|t| t.contains("Repair cost: 123")),
        "expected Repair cost in repair mode, got {texts:?}"
    );
}

#[test]
fn holy_shield_adds_smite_damage_and_block_to_shield_tooltip() {
    let mut rec = <Skills as Record>::decode(&[0u8; Skills::SIZE]);
    rec.mindam = 10;
    rec.maxdam = 14;
    rec.hitshift = 8;
    rec.param5 = 14;
    rec.param6 = 38;
    let mut skills = vec![<Skills as Record>::decode(&[0u8; Skills::SIZE]); 118];
    skills[117] = rec;
    let st = SkillTables {
        skills,
        skilldesc: Vec::new(),
        missiles: Vec::new(),
        skills_code: Vec::new(),
        miss_code: Vec::new(),
        level_cap: 20,
        stat_count: 359,
        data_rules: d2_data::bin::DataRules::Original,
    };

    let mut w = ClientWorld::default();
    let p = UnitKey::new(PLAYER, 1);
    w.local_player = Some(p);
    let mut u = ClientUnit::new(p);
    u.class = 3;
    let mut sl = SkillList::default();
    sl.entries.push(SkillEntry {
        skill: 117,
        base: 1,
        ..SkillEntry::default()
    });
    u.skills = Some(sl);
    w.units.insert(p, u);

    let wu = WorldUnit::local(&w).unwrap().with_skills(Some(&st));
    assert_eq!(wu.holy_shield(), None);

    w.units.get_mut(&p).unwrap().states.insert(101);
    let wu = WorldUnit::local(&w).unwrap().with_skills(Some(&st));
    let (lo, hi, block) = wu.holy_shield().expect("holy shield active");
    assert_eq!((lo, hi), (10, 14));
    assert!(block > 0, "expected positive Holy Shield block bonus");
}

#[test]
fn barbarian_two_handed_sword_shows_both_one_and_two_hand_damage() {
    let mut w = ClientWorld::default();
    let p = UnitKey::new(PLAYER, 1);
    w.local_player = Some(p);
    let mut u = ClientUnit::new(p);
    u.class = 4;
    w.units.insert(p, u);
    assert!(WorldUnit::local(&w).unwrap().one_or_two_handed(true));
    assert!(!WorldUnit::local(&w).unwrap().one_or_two_handed(false));

    let extra = ItemTables {
        items: vec![ItemRec {
            code: *b"2hs ",
            type_: 45,
            mindam: 2,
            maxdam: 9,
            mindam2: 5,
            maxdam2: 17,
            ..ItemRec::default()
        }],
        ..ItemTables::default()
    };
    let mut tips = crate::ui::item_tip::tests::tips_with(extra);
    tips.core.codes.insert(
        *b"2hs ",
        ItemText {
            name_id: 7,
            mindam: 2,
            maxdam: 9,
            mindam2: 5,
            maxdam2: 17,
            twohanded: 1,
            one_or_two: 1,
            ..Default::default()
        },
    );
    let sword = d2_proto::item_bits::ItemBits {
        flags: 0x10,
        code: *b"2hs ",
        quality: 2,
        ..Default::default()
    };

    let barb = WorldUnit::local(&w).unwrap();
    let barb_ctx = TipCtx {
        player: Some(&barb),
        unit: Some(&barb),
        ..TipCtx::default()
    };
    let barb_lines: Vec<String> = tips
        .tip_lines_of(&sword, &barb_ctx)
        .iter()
        .map(|l| String::from_utf16_lossy(&l.text))
        .collect();
    assert!(
        barb_lines
            .iter()
            .any(|l| l.contains("One-Hand Damage: 2 to 9")),
        "Barbarian must see One-Hand Damage line, got {barb_lines:?}"
    );
    assert!(
        barb_lines
            .iter()
            .any(|l| l.contains("Two-Hand Damage: 5 to 17")),
        "Barbarian must see Two-Hand Damage line, got {barb_lines:?}"
    );

    w.units.get_mut(&p).unwrap().class = 1;
    let sorc = WorldUnit::local(&w).unwrap();
    assert!(!sorc.one_or_two_handed(true));
    let sorc_ctx = TipCtx {
        player: Some(&sorc),
        unit: Some(&sorc),
        ..TipCtx::default()
    };
    let sorc_lines: Vec<String> = tips
        .tip_lines_of(&sword, &sorc_ctx)
        .iter()
        .map(|l| String::from_utf16_lossy(&l.text))
        .collect();
    assert!(
        sorc_lines
            .iter()
            .any(|l| l.contains("Two-Hand Damage: 5 to 17")),
        "Sorceress must see Two-Hand Damage line, got {sorc_lines:?}"
    );
    assert!(
        !sorc_lines.iter().any(|l| l.contains("One-Hand Damage:")),
        "Sorceress must not see One-Hand Damage line, got {sorc_lines:?}"
    );
}
