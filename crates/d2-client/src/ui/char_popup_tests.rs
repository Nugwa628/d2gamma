use super::*;
use crate::assets::path::MemorySource;
use crate::bridge::items::{mode, ItemArtRow};
use crate::bridge::skills::{SkillEntry, SkillList};
use crate::bridge::world::{KindData, PlayerData};
use crate::ui::char_feed::{CharTables, DescRow};
use crate::ui::draw::UiDraw;
use crate::ui::geom::Point;
use crate::ui::original::character_bind_tests::tbl;
use crate::ui::panel::{StringLookup, UiCtx, UiEvent};
use crate::ui::panels::inv_items::tests::world as item_world;
use crate::ui::states::id;
use d2_data::tables::{Monlvl, Monstats, Record};

fn zero<T: Record>() -> T {
    T::decode(&vec![0u8; T::SIZE])
}

fn test_fonts() -> FontMeasure {
    let mut src = MemorySource::default();
    for id in CHARACTER_FONTS {
        src.insert(crate::ui::font_info(id).unwrap().tbl_path, tbl(6));
    }
    FontMeasure::load(&src, &CHARACTER_FONTS).unwrap()
}

struct PopupStrings;
impl StringLookup for PopupStrings {
    fn get(&self, _: &str) -> Option<&[u16]> {
        None
    }
    fn get_id(&self, id: u16) -> Option<&[u16]> {
        static AVG: [u16; 21] = [
            b'A' as u16,
            b'v' as u16,
            b'e' as u16,
            b'r' as u16,
            b'a' as u16,
            b'g' as u16,
            b'e' as u16,
            b' ' as u16,
            b'c' as u16,
            b'h' as u16,
            b'a' as u16,
            b'n' as u16,
            b'c' as u16,
            b'e' as u16,
            b' ' as u16,
            b't' as u16,
            b'o' as u16,
            b' ' as u16,
            b'h' as u16,
            b'i' as u16,
            b't' as u16,
        ];
        static MON_X: [u16; 8] = [
            b'%' as u16,
            b's' as u16,
            b':' as u16,
            b' ' as u16,
            b'%' as u16,
            b'd' as u16,
            b'%' as u16,
            b'%' as u16,
        ];
        static HIT1: [u16; 14] = [
            b'H' as u16,
            b'i' as u16,
            b't' as u16,
            b' ' as u16,
            b'%' as u16,
            b's' as u16,
            b':' as u16,
            b' ' as u16,
            b'%' as u16,
            b'd' as u16,
            b'%' as u16,
            b'%' as u16,
            b' ' as u16,
            b'!' as u16,
        ];
        static HIT2: [u16; 24] = [
            b'B' as u16,
            b'l' as u16,
            b'k' as u16,
            b':' as u16,
            b' ' as u16,
            b'%' as u16,
            b'd' as u16,
            b'%' as u16,
            b'%' as u16,
            b'\n' as u16,
            b'H' as u16,
            b'i' as u16,
            b't' as u16,
            b' ' as u16,
            b'%' as u16,
            b's' as u16,
            b':' as u16,
            b' ' as u16,
            b'%' as u16,
            b'd' as u16,
            b'%' as u16,
            b'%' as u16,
            b' ' as u16,
            b'!' as u16,
        ];
        static FALLEN: [u16; 6] = [
            b'F' as u16,
            b'a' as u16,
            b'l' as u16,
            b'l' as u16,
            b'e' as u16,
            b'n' as u16,
        ];
        static ZOMBIE: [u16; 6] = [
            b'Z' as u16,
            b'o' as u16,
            b'm' as u16,
            b'b' as u16,
            b'i' as u16,
            b'e' as u16,
        ];
        static ATK: [u16; 6] = [
            b'A' as u16,
            b't' as u16,
            b't' as u16,
            b'a' as u16,
            b'c' as u16,
            b'k' as u16,
        ];
        static AR_LBL: [u16; 9] = [
            b'%' as u16,
            b's' as u16,
            b'\n' as u16,
            b'R' as u16,
            b'a' as u16,
            b't' as u16,
            b'i' as u16,
            b'n' as u16,
            b'g' as u16,
        ];
        match id {
            4159 => Some(&AVG),
            10103 => Some(&MON_X),
            10104 => Some(&HIT1),
            10105 => Some(&HIT2),
            500 => Some(&FALLEN),
            501 => Some(&ZOMBIE),
            4065 => Some(&AR_LBL),
            5382 => Some(&ATK),
            _ => None,
        }
    }
}

fn char_popup_setup(with_shield: bool) -> (Ui, ClientWorld) {
    let mut u = ui(Some(areas()), true);
    u.ui.set_fonts(test_fonts());
    u.ui.set_resist_penalties(vec![0, -40, -100]);
    let mut chars = CharTables {
        tohit_factor: vec![5, 5, 5, 20, 20, 0, 0],
        ..Default::default()
    };
    chars.skill_desc.insert(
        0,
        DescRow {
            name_id: 5382,
            descdam: 1,
            descatt: 1,
            src_dam: 128,
        },
    );
    u.ui.set_char_tables(chars);
    let mut monstats: Vec<Monstats> = (0..25).map(|_| zero()).collect();
    monstats[19].namestr = 500;
    monstats[19].level = 1;
    monstats[19].ac = 100;
    monstats[19].a1th = 100;
    monstats[19].noratio = true;
    monstats[19].killable = true;
    monstats[20].namestr = 501;
    monstats[20].level = 5;
    monstats[20].ac = 200;
    monstats[20].a1th = 200;
    monstats[20].noratio = true;
    monstats[20].killable = true;
    let mut hud = crate::ui::original::hud::HudTables::default();
    hud.hover.monstats = std::sync::Arc::new(monstats);
    hud.hover.monlvl = std::sync::Arc::new((0..10).map(|_| zero::<Monlvl>()).collect());
    u.ui.set_hud_tables(hud);

    let fixtures: Vec<_> = if with_shield {
        vec![(99, mode::BODY, (5, 0, 0, 0), b"buc ")]
    } else {
        Vec::new()
    };
    let mut w = item_world(&fixtures, None);
    w.expansion = 1;
    let key = w.local_player.unwrap();
    let unit = w.units.get_mut(&key).unwrap();
    unit.class = 3; // Paladin
    unit.mode = 1;
    unit.kind = KindData::Player(PlayerData {
        name: *b"Paladin\0\0\0\0\0\0\0\0\0",
        ..Default::default()
    });
    unit.stats.insert(0, 30);
    unit.stats.insert(2, 55); // Dex = 55
    unit.stats.insert(12, 10); // Level = 10
    unit.stats.insert(19, 100); // ToHit = 100
    unit.stats.insert(31, 80); // Defense = 80
    if with_shield {
        unit.stats.insert(20, 50); // ToBlock = 50
    }
    let mut skills = SkillList {
        left: Some(0),
        right: Some(0),
        ..Default::default()
    };
    skills.entries.push(SkillEntry {
        skill: 0,
        base: 1,
        owner: u32::MAX,
        ..Default::default()
    });
    unit.skills = Some(skills);
    if with_shield {
        let mut art = ItemArtRows::default();
        art.0.insert(
            *b"buc ",
            ItemArtRow {
                inv_w: 2,
                inv_h: 2,
                inv_file: "invbuc".into(),
                flippy_file: String::new(),
                beltable: false,
            },
        );
        u.ui.set_item_art(art);
    }
    u.ui.before_event(UiEvent::CursorMoved(Point::new(0, 0)), &w);
    u.ui.set_ui(u32::from(id::CHARACTER), 0, false).unwrap();
    u.ui.sync_root(&mut u.root);
    (u, w)
}

fn draw_texts(u: &mut Ui, w: &ClientWorld, at: Point) -> Vec<String> {
    u.ui.before_event(UiEvent::CursorMoved(at), w);
    let ctx = UiCtx {
        tick: 0,
        world: w,
        strings: &PopupStrings,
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
fn character_ar_hover_draws_to_hit_popup() {
    let (mut u, w) = char_popup_setup(false);
    let texts = draw_texts(&mut u, &w, Point::new(300, 215));
    assert!(
        texts.iter().any(|t| t == "Average chance to hit"),
        "missing AR popup header: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("Fallen: ") && t.ends_with('%')),
        "missing AR monster chance line: {texts:?}"
    );
}

#[test]
fn character_defense_hover_draws_to_be_hit_and_block_popup() {
    let (mut u, w) = char_popup_setup(false);
    let texts = draw_texts(&mut u, &w, Point::new(300, 265));
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("Hit Fallen: ") && t.contains('%')),
        "missing defense popup without shield: {texts:?}"
    );

    let (mut u2, w2) = char_popup_setup(true);
    let texts2 = draw_texts(&mut u2, &w2, Point::new(300, 265));
    assert!(
        texts2
            .iter()
            .any(|t| t.starts_with("Blk: ") && t.contains("Hit Fallen: ")),
        "missing defense+block popup with shield: {texts2:?}"
    );
}

#[test]
fn hovering_a_world_monster_updates_character_popup_target() {
    let (mut u, mut w) = char_popup_setup(false);
    let mon_key = crate::bridge::world::UnitKey::new(crate::bridge::world::MONSTER, 77);
    let mut mon = crate::bridge::world::ClientUnit::new(mon_key);
    mon.class = 20;
    w.units.insert(mon_key, mon);
    u.ui.note_hovered_unit(&w, Some(mon_key));
    let texts = draw_texts(&mut u, &w, Point::new(300, 215));
    assert!(
        texts
            .iter()
            .any(|t| t.starts_with("Zombie: ") && t.ends_with('%')),
        "expected updated hovered monster Zombie: {texts:?}"
    );
}
