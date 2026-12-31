use super::*;
use crate::bridge::items::{mode, ItemArtRow};
use crate::bridge::output::Output;
use crate::bridge::world::{UnitKey, PLAYER};
use crate::ui::draw::UiDraw;
use crate::ui::geom::Point;
use crate::ui::panel::{NoStrings, UiCtx, UiEvent};
use crate::ui::panels::inv_items::tests::{world as item_world, Fixture};
use crate::ui::states::id;

const INV_00: Point = Point::new(419 + 14, 315 + 14);

fn scroll_ui() -> Ui {
    let mut u = ui(Some(areas()), true);
    let mut art = ItemArtRows::default();
    let row = |f: &str| ItemArtRow {
        inv_w: 1,
        inv_h: 1,
        inv_file: f.into(),
        flippy_file: String::new(),
        beltable: false,
    };
    art.0.insert(*b"bks ", row("invbks"));
    art.0.insert(*b"bkd ", row("invbkd"));
    art.0.insert(*b"tr1 ", row("invtr1"));
    u.ui.set_item_art(art);
    u.ui.set_item_frame_sizes(BTreeMap::from([
        ("invbks".to_string(), (28, 28)),
        ("invbkd".to_string(), (28, 28)),
        ("invtr1".to_string(), (28, 28)),
    ]));
    u
}

fn items_world(items: &[Fixture]) -> ClientWorld {
    let mut w = item_world(items, None);
    let p = w.local_player.unwrap();
    w.units.get_mut(&p).unwrap().mode = 1;
    w.expansion = 1;
    w
}

fn draws_at(u: &Ui, w: &ClientWorld, tick: u64) -> Vec<UiDraw> {
    let ctx = UiCtx {
        tick,
        world: w,
        strings: &NoStrings,
    };
    let mut out = Vec::new();
    u.root.draw(&ctx, &mut out);
    out
}

fn images(u: &Ui, draws: &[UiDraw]) -> Vec<(String, u32)> {
    let files = u.ui.files();
    draws
        .iter()
        .filter_map(|d| match d {
            UiDraw::Image(r) => {
                assert!(r.clip.w > 0 && r.clip.h > 0, "zero clip on {:?}", r.image);
                Some((files.name(r.image.file)?.to_string(), r.image.frame))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn right_click_bks_opens_quest_scroll_and_draws_base() {
    let mut u = scroll_ui();
    let w = items_world(&[(7, mode::STORED, (0, 0, 0, 1), b"bks ")]);
    u.ui.before_event(UiEvent::CursorMoved(Point::new(0, 0)), &w);
    u.ui.set_ui(u32::from(id::INVENTORY), 0, false).unwrap();
    u.ui.sync_root(&mut u.root);
    u.send(&w, UiEvent::CursorMoved(INV_00));
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Right,
            at: INV_00,
        },
    );
    assert!(u.ui.is_open(id::INI_SCROLL));
    assert!(u
        .root
        .open_panels()
        .contains(&PanelId(u16::from(id::INI_SCROLL))));
    let d = draws_at(&u, &w, 0);
    let imgs = images(&u, &d);
    for frame in 0..4 {
        assert!(
            imgs.contains(&("menu\\scroin".to_string(), frame)),
            "missing menu\\scroin frame {frame}: {imgs:?}"
        );
    }
    assert!(imgs.contains(&("panel\\buysellbtn".to_string(), 10)));
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: Point::new(200, 200),
        },
    );
    assert!(!u.ui.is_open(id::INI_SCROLL));
}

#[test]
fn right_click_bkd_sends_3e_and_code4_animates_stones() {
    let mut u = scroll_ui();
    let w = items_world(&[(0x1234, mode::STORED, (0, 0, 0, 1), b"bkd ")]);
    u.ui.before_event(UiEvent::CursorMoved(Point::new(0, 0)), &w);
    u.ui.set_ui(u32::from(id::INVENTORY), 0, false).unwrap();
    u.ui.sync_root(&mut u.root);
    u.send(&w, UiEvent::CursorMoved(INV_00));
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Right,
            at: INV_00,
        },
    );
    assert!(u.ui.is_open(id::INI_SCROLL));
    assert!(u
        .root
        .take_intents()
        .iter()
        .any(|i| i.0 == [0x3E, 0x34, 0x12, 0, 0]));
    let waiting = images(&u, &draws_at(&u, &w, 10));
    assert!(!waiting.iter().any(|(n, _)| n == "menu\\scroin2"));
    u.ui.apply_output(
        &Output::QuestSpecial {
            code: 4,
            words: [0, 1, 2, 3, 4, 0],
        },
        &w,
    )
    .unwrap();
    u.ui.sync_root(&mut u.root);
    // Tick 0 stamps start; tick 2 (80 ms > 50 ms) advances counter to 1.
    let _ = draws_at(&u, &w, 0);
    let animated = images(&u, &draws_at(&u, &w, 2));
    assert!(
        animated.contains(&("menu\\scroin2".to_string(), 0)),
        "expected stone 0 icon: {animated:?}"
    );
    assert!(
        animated.contains(&("menu\\scroin3".to_string(), 1)),
        "expected stone 0 glyph: {animated:?}"
    );
}

#[test]
fn chat_type_7_opens_recipe_scroll_and_draws_text() {
    let mut u = scroll_ui();
    let w = items_world(&[]);
    let msg = Output::ChatLine {
        kind: 7,
        lang: 0,
        unit: UnitKey::new(PLAYER, 1),
        b8: 4,
        b9: 0,
        name: Vec::new(),
        text: b"3 Gems = 1 Better Gem".to_vec(),
        present: true,
        player_name: None,
    };
    u.ui.apply_output(&msg, &w).unwrap();
    u.ui.sync_root(&mut u.root);
    assert!(u.ui.is_open(id::RECIPE_SCROLL));
    assert!(u
        .root
        .open_panels()
        .contains(&PanelId(u16::from(id::RECIPE_SCROLL))));
    let d = draws_at(&u, &w, 0);
    let imgs = images(&u, &d);
    for frame in 0..4 {
        assert!(
            imgs.contains(&("menu\\recipescroll".to_string(), frame)),
            "missing menu\\recipescroll frame {frame}: {imgs:?}"
        );
    }
    let has_text = d.iter().any(|item| match item {
        UiDraw::Text(t) => {
            String::from_utf16_lossy(&t.text) == "3 Gems = 1 Better Gem"
                && t.style.font == 4
                && t.style.color == 4
        }
        _ => false,
    });
    assert!(has_text, "expected recipe text draw: {d:?}");
    u.send(
        &w,
        UiEvent::Press {
            button: PointerButton::Left,
            at: Point::new(200, 200),
        },
    );
    assert!(!u.ui.is_open(id::RECIPE_SCROLL));
}
