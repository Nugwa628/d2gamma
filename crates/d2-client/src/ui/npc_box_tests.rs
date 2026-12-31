use super::*;
use crate::bridge::output::Output;
use crate::bridge::world::{ClientUnit, MONSTER, PLAYER};
use crate::controls::Action;
use crate::ui::layout::Screen;
use crate::ui::original::UiConfig;
use crate::ui::panel::ActionId;
use crate::ui::{NoPanelRules, Routed};

const KASHYA: u32 = 150;
const AKARA: u32 = 148;
const CAIN: u32 = 244;
const NPC: u32 = 77;
const ME: UnitKey = UnitKey {
    unit_type: PLAYER,
    guid: 1,
};

struct Strs(Vec<(u16, Vec<u16>)>);

impl Strs {
    fn new() -> Self {
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        Strs(vec![
            (3381, w("Talk")),
            (3396, w("Trade")),
            (3397, w("Hire")),
            (3382, w("Go East")),
            (3400, w("cancel")),
            (3401, w("ok")),
            (11168, w("Reset")),
            (4142, w("cancel")),
            (4021, w("Identify Items: ")),
            (22696, w("Resurrect %s: %d")),
            (11021, w("Rogue")),
        ])
    }
}

impl StringLookup for Strs {
    fn get(&self, _: &str) -> Option<&[u16]> {
        None
    }
    fn get_id(&self, id: u16) -> Option<&[u16]> {
        self.0.iter().find(|(i, _)| *i == id).map(|(_, t)| &t[..])
    }
}

fn utf(t: &[u16]) -> String {
    String::from_utf16_lossy(t)
}

/// A player at (1000, 1000) level `level` and the NPC of `class` beside.
fn world(class: u32, level: i32) -> ClientWorld {
    let mut w = ClientWorld::default();
    let mut p = ClientUnit::new(ME);
    p.position = Some((1000, 1000));
    p.stats.insert(12, level);
    w.units.insert(ME, p);
    w.local_player = Some(ME);
    let mut n = ClientUnit::new(UnitKey::new(MONSTER, NPC));
    n.class = class;
    n.position = Some((1004, 1000));
    w.units.insert(n.key, n);
    w
}

fn setup() -> (OriginalUi, UiRoot) {
    let config = UiConfig {
        screen: Screen::R800,
        expansion_installed: true,
    };
    let ui = OriginalUi::new(config, None).unwrap();
    let mut root = UiRoot::new(Box::new(NoPanelRules));
    ui.install(&mut root).unwrap();
    (ui, root)
}

/// One event through the root and the play UI.
fn send(ui: &mut OriginalUi, root: &mut UiRoot, w: &ClientWorld, e: UiEvent) -> Routed {
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: w,
        strings: &s,
    };
    ui.before_event(e, w);
    let r = root.dispatch(e, &ctx);
    ui.after_event(root, e, r).unwrap();
    r
}

fn click(ui: &mut OriginalUi, root: &mut UiRoot, w: &ClientWorld, at: Point) {
    let button = PointerButton::Left;
    send(ui, root, w, UiEvent::Press { button, at });
    send(ui, root, w, UiEvent::Release { button, at });
}

fn open(ui: &mut OriginalUi, root: &mut UiRoot, w: &ClientWorld, class: u32, level: i32) {
    ui.open_npc_menu(NPC, class, level, w);
    ui.npc_menu_poll(w, root, &Strs::new());
}

fn bytes(i: &ClientIntent) -> Vec<u8> {
    i.0.clone()
}

// The menu is ui 8 (the root mirrors it), Kashya's build sends the
// hire-list request 0x38 [3][NPC][player], and the box is the
// auto-laid-out spec box above the NPC: the name item (color 4, not
// selectable), the options, then `lowercasecancel`.
#[test]
fn kashyas_menu_is_ui_8_with_the_hire_request_and_the_box_above_her() {
    let _guard = crate::ui::ui_space::test_lock();
    let (mut ui, mut root) = setup();
    let w = world(KASHYA, 10);
    open(&mut ui, &mut root, &w, KASHYA, 10);
    assert!(ui.is_open(8), "SetUIState(8, on)");
    assert!(root.open_panels().contains(&NPC_MENU_PANEL));
    let mut want = vec![0x38, 3, 0, 0, 0];
    want.extend_from_slice(&NPC.to_le_bytes());
    want.extend_from_slice(&ME.guid.to_le_bytes());
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        vec![want]
    );
    let m = ui.npc_menu().expect("the box is built");
    let kinds: Vec<_> = m.rows.iter().map(|r| r.kind).collect();
    // Level 10 > 7: hire in slot 1.
    assert_eq!(
        kinds,
        vec![Some(OptionKind::Talk), Some(OptionKind::Hire), None]
    );
    let (r, items) = ui.npc_menu_box().unwrap();
    let texts: Vec<(String, u8)> = items.iter().map(|(t, c)| (utf(t), *c)).collect();
    assert_eq!(
        texts,
        vec![
            (String::new(), 4),
            ("Talk".into(), 0),
            ("Hire".into(), 0),
            ("cancel".into(), 0)
        ]
    );
    // With no fonts (8 px a unit): w = 8 × 6 + 20, h = 21 + 3 × 15 +
    // 15; x = anchor x − w / 2, y = anchor y − h / 3.
    let (ax, ay) = npc_anchor(&w, NPC, 0).unwrap();
    assert_eq!((r.r - r.l, r.b - r.t), (68, 81));
    assert_eq!((r.l, r.t), (ax - 34, ay - 27));
}

// The box hangs over its NPC: the NPC's frame point, mapped into the UI box.
// Under UI Scale the box is laid out on the UI frame (75 %: 800 x 600 on
// 1067 x 800, the box 133 columns in), so the point is mapped onto it; the
// frame's own `ui_left` (0 here) left it at the frame pixel.
#[test]
fn the_npc_box_anchor_follows_the_npc_under_ui_scale() {
    use crate::rules::camera::FrameSize;
    use crate::ui::ui_space::{current, set_native, set_ui_scale, test_lock, UI_SCALE_DEFAULT};
    let _guard = test_lock();
    let w = world(AKARA, 1);
    for mode in [0, 1] {
        let frame = npc_anchor(&w, NPC, mode).unwrap();
        set_native(true);
        set_ui_scale(75);
        let space = current();
        let scaled = npc_anchor(&w, NPC, mode);
        set_ui_scale(UI_SCALE_DEFAULT);
        set_native(false);
        assert_eq!(space.frame, FrameSize::D2GAMMA);
        assert_eq!(space.ui.ui_left(), 133);
        let b = space.frame_to_box(Point::new(frame.0, frame.1));
        assert_eq!(scaled, Some((b.x, b.y)), "mode {mode}");
        assert_ne!(scaled, Some(frame));
    }
}

// Cancel ends the interaction: C→S 0x30 [1][GUID] and SetUIState(8, off).
#[test]
fn cancel_sends_0x30_and_turns_ui_8_off() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    assert!(root.take_intents().is_empty(), "no hire request for Akara");
    let p = ui.npc_menu_row_point(2).unwrap();
    click(&mut ui, &mut root, &w, p);
    let mut want = vec![0x30, 1, 0, 0, 0];
    want.extend_from_slice(&NPC.to_le_bytes());
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        vec![want]
    );
    assert!(!ui.is_open(8));
    assert!(ui.npc_menu().is_none());
}

// Esc (and Space) with the NPC menu up: the box consumes the key and runs
// p1, the interaction ends (C->S 0x30), and the game menu stays shut.
#[test]
fn esc_ends_the_interaction_and_does_not_open_the_game_menu() {
    for key in [Action::GameMenu, Action::ClearScreen] {
        let (mut ui, mut root) = setup();
        let w = world(AKARA, 1);
        open(&mut ui, &mut root, &w, AKARA, 1);
        root.take_intents();
        send(
            &mut ui,
            &mut root,
            &w,
            UiEvent::Action(ActionId(key.index() as u16)),
        );
        let mut want = vec![0x30, 1, 0, 0, 0];
        want.extend_from_slice(&NPC.to_le_bytes());
        assert_eq!(
            root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
            vec![want],
            "{key:?}"
        );
        assert!(!ui.is_open(8));
        assert!(!ui.is_open(9), "the game menu stays shut");
        assert!(ui.npc_menu().is_none());
    }
}

// With ui 8 open the gate refuses the inventory hot key (C[8][1] = 2).
#[test]
fn the_inventory_key_is_refused_while_the_menu_is_up() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    let a = UiEvent::Action(ActionId(Action::ToggleInventory.index() as u16));
    send(&mut ui, &mut root, &w, a);
    assert!(!ui.is_open(1), "refused by the NPC menu");
}

// An NPC class without a record gets record 0 (Akara's talk, trade).
#[test]
fn a_class_without_a_record_gets_record_0() {
    let (mut ui, mut root) = setup();
    let w = world(999, 1);
    open(&mut ui, &mut root, &w, 999, 1);
    let kinds: Vec<_> = ui.npc_menu().unwrap().rows.iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        vec![Some(OptionKind::Talk), Some(OptionKind::Trade), None]
    );
}

// Without the NPC in the model the build ends the interaction.
#[test]
fn no_npc_ends_the_interaction() {
    let (mut ui, mut root) = setup();
    let mut w = world(AKARA, 1);
    w.units.remove(&UnitKey::new(MONSTER, NPC));
    open(&mut ui, &mut root, &w, AKARA, 1);
    assert!(ui.npc_menu().is_none());
    assert!(!ui.is_open(8));
    assert_eq!(root.take_intents()[0].0[0], 0x30);
}

// The Resurrect slot reads `hireresurrect2` with the mercenary's name
// (id 0x421 → string 11021) and the cost.
#[test]
fn resurrect_row_is_captioned_by_hireresurrect2_with_the_name() {
    let (mut ui, mut root) = setup();
    let mut w = world(KASHYA, 10);
    w.expansion = 1;
    {
        let mut st = ui.npcm.borrow_mut();
        st.resurrect = Some(500);
        st.merc_name = 0x421;
    }
    open(&mut ui, &mut root, &w, KASHYA, 10);
    let (_, items) = ui.npc_menu_box().unwrap();
    let texts: Vec<String> = items.iter().map(|(t, _)| utf(t)).collect();
    assert!(
        texts.contains(&"Resurrect Rogue: 500".to_string()),
        "{texts:?}"
    );
    let m = ui.npc_menu().unwrap();
    let r = m
        .rows
        .iter()
        .find(|r| r.kind == Some(OptionKind::Resurrect))
        .unwrap();
    assert_eq!(r.cost, Some(500));
}

// Identify sends C→S 0x34 and waits (state 10); S→C 0x2A result 3 resets
// Cain's counts and rebuilds the menu, whose identify caption reads the
// count again.
#[test]
fn identify_waits_for_0x2a_and_the_result_rebuilds_the_menu() {
    let (mut ui, mut root) = setup();
    let w = world(CAIN, 1);
    ui.open_npc_menu_with(NPC, CAIN, 1, 2, &w);
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    let m = ui.npc_menu().unwrap();
    let k = m
        .rows
        .iter()
        .position(|r| r.kind == Some(OptionKind::Identify))
        .unwrap();
    assert_eq!(m.rows[k].cost, Some(200));
    let (_, items) = ui.npc_menu_box().unwrap();
    assert!(items.iter().any(|(t, _)| utf(t) == "Identify Items: 200"));
    let p = ui.npc_menu_row_point(k).unwrap();
    click(&mut ui, &mut root, &w, p);
    let mut want = vec![0x34];
    want.extend_from_slice(&NPC.to_le_bytes());
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        vec![want]
    );
    assert_eq!(ui.npc_menu_state(), MENU_WAITING);
    assert!(ui.npc_menu().is_none(), "the box closed for the send");
    let mut b = [0u8; 15];
    b[0] = 0x2A;
    b[2] = 3;
    ui.apply_output(&Output::NpcTransaction { bytes: b, gold: 0 }, &w)
        .unwrap();
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert_eq!(ui.npc_menu_state(), 1);
    assert!(ui.npc_menu().is_some(), "the menu is built again");
    assert!(ui.is_open(8));
}

// A refused Resurrect (S->C 0x2A result 9: no hireling unit to revive, or
// 12: not enough gold) builds the menu again: the box is back, ui 8 stays
// open, and Esc ends the interaction (C->S 0x30) instead of finding no box.
#[test]
fn a_refused_resurrect_builds_the_menu_again_and_esc_ends_it() {
    for result in [9u8, 12] {
        let (mut ui, mut root) = setup();
        let mut w = world(KASHYA, 10);
        w.expansion = 1;
        {
            let mut st = ui.npcm.borrow_mut();
            st.resurrect = Some(500);
            st.merc_name = 0x421;
        }
        open(&mut ui, &mut root, &w, KASHYA, 10);
        root.take_intents();
        let k = ui
            .npc_menu()
            .unwrap()
            .rows
            .iter()
            .position(|r| r.kind == Some(OptionKind::Resurrect))
            .unwrap();
        let p = ui.npc_menu_row_point(k).unwrap();
        click(&mut ui, &mut root, &w, p);
        let mut want = vec![0x62];
        want.extend_from_slice(&NPC.to_le_bytes());
        assert_eq!(
            root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
            vec![want]
        );
        assert_eq!(ui.npc_menu_state(), MENU_WAITING);
        let mut b = [0u8; 15];
        b[0] = 0x2A;
        b[2] = result;
        ui.apply_output(&Output::NpcTransaction { bytes: b, gold: 0 }, &w)
            .unwrap();
        ui.npc_menu_poll(&w, &mut root, &Strs::new());
        root.take_intents();
        assert_eq!(ui.npc_menu_state(), MENU_FAILED, "result {result}");
        assert!(
            ui.npc_menu_box().is_some(),
            "result {result}: the box is back"
        );
        assert!(ui.is_open(8));
        let esc = UiEvent::Action(ActionId(Action::GameMenu.index() as u16));
        send(&mut ui, &mut root, &w, esc);
        let mut want = vec![0x30, 1, 0, 0, 0];
        want.extend_from_slice(&NPC.to_le_bytes());
        assert_eq!(
            root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
            vec![want],
            "result {result}: Esc ends the interaction"
        );
        assert!(!ui.is_open(8));
    }
}

// Talk closes the box; the talk's end with flag 1 builds the menu
// again.
#[test]
fn talk_closes_the_box_and_its_end_rebuilds_the_menu() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    let p = ui.npc_menu_row_point(0).unwrap();
    click(&mut ui, &mut root, &w, p);
    let m = ui.npc_menu().unwrap();
    assert!(m.talking);
    assert!(ui.npc_menu_box().is_none());
    assert!(root.take_intents().is_empty(), "talk sends nothing");
    let p = ui.npc_topic_cancel_point().expect("the topic box");
    click(&mut ui, &mut root, &w, p);
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert!(ui.npc_menu_box().is_some());
    assert!(!ui.npc_menu().unwrap().talking);
}

// Hire opens the hire list (the box closes); its Back builds the NPC
// menu again.
#[test]
fn hire_opens_the_list_and_back_rebuilds_the_menu() {
    let (mut ui, mut root) = setup();
    let w = world(KASHYA, 10);
    open(&mut ui, &mut root, &w, KASHYA, 10);
    root.take_intents();
    let p = ui.npc_menu_row_point(1).unwrap();
    click(&mut ui, &mut root, &w, p);
    assert_eq!(ui.hire_list().up, Some(NPC));
    assert!(ui.npc_menu_box().is_none());
    // Back: the box's Back item at (W − 490) / 2, y = (H − 40) / 2 − 195 +
    // 21 + 315.
    click(&mut ui, &mut root, &w, Point::new(400, 85 + 21 + 315 - 2));
    assert_eq!(ui.hire_list().up, None);
    assert!(root.take_intents().is_empty());
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert!(ui.npc_menu_box().is_some(), "Back built the menu again");
}

// A press outside the box ends the interaction (D2Gamma's own until the
// window handlers are specified) and the selection follows the pointer.
#[test]
fn the_pointer_selects_and_an_outside_press_ends_the_chat() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    assert_eq!(
        ui.npcm.borrow().bx.as_ref().unwrap().selected,
        1,
        "the first selectable item"
    );
    let p = ui.npc_menu_row_point(1).unwrap();
    send(&mut ui, &mut root, &w, UiEvent::CursorMoved(p));
    assert_eq!(ui.npcm.borrow().bx.as_ref().unwrap().selected, 2);
    // Style 1: the selected item draws in color 3.
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: &w,
        strings: &s,
    };
    let mut out: Vec<UiDraw> = Vec::new();
    root.draw(&ctx, &mut out);
    let trade = out
        .iter()
        .find_map(|d| match d {
            UiDraw::Text(t) if utf(&t.text) == "Trade" => Some(t.style.color),
            _ => None,
        })
        .unwrap();
    assert_eq!(trade, 3);
    click(&mut ui, &mut root, &w, Point::new(5, 5));
    assert_eq!(root.take_intents()[0].0[0], 0x30);
    assert!(!ui.is_open(8));
}

// A player who has a hireling: the hire row opens the confirm dialog
// (kind 5, `VerifyTransaction9`, Yes / No) instead of sending; No brings
// the hire list back, Yes sends C→S 0x36 and opens the waiting note.
#[test]
fn hiring_over_a_hireling_asks_first() {
    let (mut ui, mut root) = setup();
    let mut w = world(KASHYA, 10);
    w.expansion = 1;
    w.pets.push(crate::bridge::world::PetRecord {
        class: 271,
        pet_type: crate::bridge::world::PET_HIRELING,
        pet: 900,
        owner: ME.guid,
        f1c: 100,
        gone: false,
        extra: None,
    });
    open(&mut ui, &mut root, &w, KASHYA, 10);
    root.take_intents();
    ui.apply_output(&Output::HireListReset, &w).unwrap();
    ui.apply_output(
        &Output::HireOffer {
            name: 3000,
            seed: 5,
        },
        &w,
    )
    .unwrap();
    let p = ui.npc_menu_row_point(1).unwrap();
    click(&mut ui, &mut root, &w, p);
    assert_eq!(ui.hire_list().up, Some(NPC));
    // Row 0 of the list at 800 × 600: list y 120.
    click(&mut ui, &mut root, &w, Point::new(200, 120 + 8));
    assert!(root.take_intents().is_empty(), "nothing sent yet");
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    let (kind, _) = ui.shop_state().confirm().expect("the confirm dialog");
    assert_eq!(kind, TxKind::Hire);
    let no = ui.shop_confirm_point(false).unwrap();
    click(&mut ui, &mut root, &w, no);
    assert!(ui.shop_state().confirm().is_none());
    assert_eq!(ui.hire_list().up, Some(NPC), "No: the hire list again");
    assert!(root.take_intents().is_empty());
    click(&mut ui, &mut root, &w, Point::new(200, 120 + 8));
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    let yes = ui.shop_confirm_point(true).unwrap();
    click(&mut ui, &mut root, &w, yes);
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        vec![crate::ui::hire_list::hire_intent(NPC, 3000).0]
    );
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert_eq!(ui.npc_menu_state(), MENU_WAITING);
    assert!(ui.npc_waiting_note());
}

// A hire's reply comes back before the next poll: the play frame polls the
// UI, routes the click (C→S 0x36 leaves that frame) and the server's next
// pump delivers S→C 0x2A result 5 before the next frame's poll. The reply
// still closes the waiting (no note is left up), Kashya's menu is built
// again, Esc ends the interaction and a second Esc opens the game menu.
#[test]
fn a_hire_reply_before_the_next_poll_clears_the_wait_and_esc_still_works() {
    let (mut ui, mut root) = setup();
    let mut w = world(KASHYA, 10);
    w.expansion = 1;
    w.units.get_mut(&ME).unwrap().mode = 1;
    open(&mut ui, &mut root, &w, KASHYA, 10);
    root.take_intents();
    ui.apply_output(&Output::HireListReset, &w).unwrap();
    ui.apply_output(
        &Output::HireOffer {
            name: 3000,
            seed: 5,
        },
        &w,
    )
    .unwrap();
    let p = ui.npc_menu_row_point(1).unwrap();
    click(&mut ui, &mut root, &w, p);
    assert_eq!(ui.hire_list().up, Some(NPC));
    click(&mut ui, &mut root, &w, Point::new(200, 120 + 8));
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        vec![crate::ui::hire_list::hire_intent(NPC, 3000).0]
    );
    // The server's reply to the hire: the list again, then 0x2A result 5,
    // all before the next poll.
    ui.apply_output(&Output::HireListReset, &w).unwrap();
    let mut b = [0u8; 15];
    b[0] = 0x2A;
    b[2] = 5;
    ui.apply_output(&Output::NpcTransaction { bytes: b, gold: 0 }, &w)
        .unwrap();
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert!(!ui.npc_waiting_note(), "the reply closed the waiting");
    assert_ne!(ui.npc_menu_state(), MENU_WAITING);
    assert!(ui.npc_menu_box().is_some(), "Kashya's menu is up again");
    assert_eq!(ui.hire_list().up, None, "the list stays shut");
    // The rebuild asks for the hire list again, as the first build did.
    let sent = root.take_intents();
    assert_eq!(sent.len(), 1);
    assert_eq!(&sent[0].0[..2], &[0x38, 3]);
    let esc = UiEvent::Action(ActionId(Action::GameMenu.index() as u16));
    send(&mut ui, &mut root, &w, esc);
    let mut want = vec![0x30, 1, 0, 0, 0];
    want.extend_from_slice(&NPC.to_le_bytes());
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        vec![want],
        "Esc ends the interaction"
    );
    assert!(!ui.is_open(8));
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    send(&mut ui, &mut root, &w, esc);
    assert!(ui.is_open(9), "the next Esc opens the game menu");
}

// The box background is the rectangle `(x, y, w, h, 0, 1)`: the sink's
// rectangle over the box, color 0, mode 1 (no cel).
#[test]
fn the_box_frame_is_the_dark_rectangle() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    let (r, _) = ui.npc_menu_box().unwrap();
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: &w,
        strings: &s,
    };
    let mut out: Vec<UiDraw> = Vec::new();
    root.draw(&ctx, &mut out);
    let want = RectRequest::sized(r.l, r.t, r.r - r.l, r.b - r.t, 0, 1);
    assert!(out.contains(&UiDraw::Rect(want)), "{out:?}");
}

// The box background is followed by the `menu\boxpieces` border
// Around (x, y, x + w − 1, y + h − 1): one cel
// draw per piece, in the routine's order (playtest B014).
#[test]
fn the_box_frame_is_followed_by_the_boxpieces_border() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    let (r, _) = ui.npc_menu_box().unwrap();
    let file = ui
        .files()
        .id(crate::ui::box_border::BOXPIECES_FILE)
        .expect("boxpieces is registered");
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: &w,
        strings: &s,
    };
    let mut out: Vec<UiDraw> = Vec::new();
    root.draw(&ctx, &mut out);
    let got: Vec<(u32, i32, i32)> = out
        .iter()
        .filter_map(|d| match d {
            UiDraw::Image(i) if i.image.file == file => Some((i.image.frame, i.at.x, i.at.y)),
            _ => None,
        })
        .collect();
    let want = crate::ui::box_border::border_pieces(r.l, r.t, r.r - 1, r.b - 1);
    assert_eq!(got, want);
    // The backing rectangle comes first.
    let frame = out
        .iter()
        .position(|d| matches!(d, UiDraw::Rect(q) if q.x0 == r.l && q.y0 == r.t))
        .expect("the backing rectangle");
    let first = out
        .iter()
        .position(|d| matches!(d, UiDraw::Image(i) if i.image.file == file))
        .expect("a border piece");
    assert!(frame < first);
}

// Playtest B016: Esc (and Space) with the shop up closes the shop (the
// close-all of command 56 / 38 takes ui 0x0C), the shop's close ends the
// interaction (C->S 0x30, ui 8 off) and the game menu stays shut.
#[test]
fn esc_closes_the_shop_and_ends_the_interaction() {
    for key in [Action::GameMenu, Action::ClearScreen] {
        let (mut ui, mut root) = setup();
        let w = world(AKARA, 1);
        open(&mut ui, &mut root, &w, AKARA, 1);
        ui.open_shop(NPC, AKARA);
        ui.shop_poll(&w, &mut root);
        assert!(ui.is_open(0x0C), "the shop is up");
        root.take_intents();
        send(
            &mut ui,
            &mut root,
            &w,
            UiEvent::Action(ActionId(key.index() as u16)),
        );
        ui.shop_poll(&w, &mut root);
        assert!(!ui.is_open(0x0C), "{key:?}: the shop closes");
        assert!(!ui.is_open(9), "{key:?}: the game menu stays shut");
        assert!(!ui.is_open(8), "{key:?}: the interaction ends");
        let mut want = vec![0x30, 1, 0, 0, 0];
        want.extend_from_slice(&NPC.to_le_bytes());
        assert_eq!(
            root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
            vec![want],
            "{key:?}"
        );
    }
}

// Playtest B001 (not reproduced; probe): after a trade closed by the shop's own close, Esc
// opens the game menu (no NPC interaction is left to eat the key).
#[test]
fn esc_opens_the_game_menu_after_a_trade_ended() {
    let (mut ui, mut root) = setup();
    let mut w = world(AKARA, 1);
    w.units.get_mut(&ME).unwrap().mode = 1;
    open(&mut ui, &mut root, &w, AKARA, 1);
    ui.open_shop(NPC, AKARA);
    ui.shop_poll(&w, &mut root);
    ui.set_ui(0x0C, 1, false).unwrap();
    ui.shop_poll(&w, &mut root);
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert!(!ui.is_open(8));
    let before: Vec<u8> = (0..38u8).filter(|&i| ui.is_open(i)).collect();
    let r = send(
        &mut ui,
        &mut root,
        &w,
        UiEvent::Action(ActionId(Action::GameMenu.index() as u16)),
    );
    assert!(
        ui.is_open(9),
        "the game menu opens ({r:?}, open before {before:?})"
    );
}

/// S→C 0x27 type 1 with one kind-0 entry (string `str0`).
fn npc_text_out(str0: u16) -> Output {
    let mut bytes = [0u8; 40];
    bytes[0] = 0x27;
    bytes[1] = 1;
    bytes[2] = 6;
    bytes[6] = 1;
    bytes[10..12].copy_from_slice(&str0.to_le_bytes());
    Output::NpcText {
        bytes,
        present: true,
        object_class: 0,
    }
}

fn npc_dialog_out(class: u32) -> Output {
    Output::NpcDialog(Box::new(crate::bridge::output::NpcDialog {
        kind: 1,
        guid: NPC,
        quest_flags: [0; 96],
        unit: UnitKey::new(MONSTER, NPC),
        class,
        interact: true,
        f4b1a10: None,
        cursor_item: false,
        level: 1,
        unidentified: 0,
        expansion: false,
        npc_monsters: vec![UnitKey::new(MONSTER, NPC)],
    }))
}

// 0x62 (1, G) arrives while the B2 line
// still talks (menu state 0, the talk flag = 1): the client ends the
// interaction with C→S 0x30 [1][G] and no menu opens afterwards.
#[test]
fn npc_dialog_end_during_the_b2_line_ends_the_chat() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    ui.apply_output(&npc_text_out(0x25), &w).unwrap();
    ui.apply_output(&npc_dialog_out(AKARA), &w).unwrap();
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    root.take_intents();
    assert_eq!(ui.npc_menu_state(), 0, "B2: the line talks, no menu yet");
    ui.apply_output(&Output::NpcDialogEnd { kind: 1 }, &w)
        .unwrap();
    for _ in 0..3 {
        ui.npc_menu_poll(&w, &mut root, &Strs::new());
    }
    let mut want = vec![0x30, 1, 0, 0, 0];
    want.extend_from_slice(&NPC.to_le_bytes());
    let sent = root.take_intents().iter().map(bytes).collect::<Vec<_>>();
    assert!(sent.contains(&want), "{sent:02x?}");
    assert_eq!(ui.npc_menu_state(), 0);
    assert!(ui.npc_menu().is_none(), "the end callback opens no menu");
    // A second 0x62 finds no interaction: nothing more is sent.
    ui.apply_output(&Output::NpcDialogEnd { kind: 1 }, &w)
        .unwrap();
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    let again = root.take_intents().iter().map(bytes).collect::<Vec<_>>();
    assert!(!again.contains(&want), "{again:02x?}");
}

// The menu's choices have ids, top down, and clicking one by its id runs
// it: Akara's third choice is Cancel, which ends the interaction.
#[test]
fn the_menu_choices_have_ids_and_a_click_by_id_runs_them() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: &w,
        strings: &s,
    };
    let els = root.ui_elements(&ctx);
    let ids: Vec<&str> = els.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["npc.menu(0)", "npc.menu(1)", "npc.menu(2)"]);
    let p = ui.npc_menu_row_point(2).unwrap();
    assert!(els[2].rect.contains(p), "Cancel's point is in npc.menu(2)");
    let at = crate::ui::ui_ids::find(&els, "npc.menu(2)").unwrap().at;
    click(&mut ui, &mut root, &w, at);
    assert_eq!(root.take_intents().first().map(|i| i.0[0]), Some(0x30));
    assert!(!ui.is_open(8));
    let ctx = UiCtx {
        tick: 0,
        world: &w,
        strings: &s,
    };
    assert!(root.ui_elements(&ctx).is_empty(), "the box is gone");
}

#[test]
fn resizing_an_open_npc_menu_preserves_rows_selection_and_waiting_deadline() {
    let (mut ui, mut root) = setup();
    let world = world(KASHYA, 10);
    open(&mut ui, &mut root, &world, KASHYA, 10);
    ui.open_waiting_note(&Strs::new(), 1234);
    let (rows, selected, deadline, pending) = {
        let st = ui.npcm.borrow();
        (
            st.rows.clone(),
            st.bx.as_ref().unwrap().selected,
            st.note.as_ref().unwrap().deadline,
            st.pending.len(),
        )
    };
    for frame in crate::ui::test_frames::FRAMES {
        let screen = Screen::for_frame(frame);
        ui.resize_screen(screen);
        {
            let st = ui.npcm.borrow();
            assert_eq!(st.rows, rows);
            assert_eq!(st.bx.as_ref().unwrap().selected, selected);
            assert_eq!(st.note.as_ref().unwrap().deadline, deadline);
            assert_eq!(
                st.pending.len(),
                pending,
                "resize must not replay hire requests"
            );
            let bx = st.bx.as_ref().unwrap();
            assert!(bx.pos.0 >= 0 && bx.pos.0 + bx.size.0 <= screen.w);
            assert!(bx.pos.1 >= 0 && bx.pos.1 + bx.size.1 <= screen.h - 48);
            let note = &st.note.as_ref().unwrap().bx;
            assert!(note.pos.1 >= 0 && note.pos.1 + note.size.1 <= screen.h - 48);
        }
        let at = ui.npc_menu_row_point(0).unwrap();
        assert!(at.y >= 0 && at.y < screen.h);
        ui.resize_screen(Screen::R800);
    }
}

// The preview's automatic chat close must not end an NPC interaction while
// its B2 greeting is still playing (the menu is not built yet then).
#[test]
fn an_open_interaction_includes_the_b2_greeting() {
    let (mut ui, mut root) = setup();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    assert!(ui.npc_interaction_up());
    assert!(ui.npc_menu_up());
    let (ui, _root) = setup();
    {
        let mut st = ui.npcm.borrow_mut();
        st.talk.menu_after = Some((NPC, AKARA, 1, 0));
        st.talk.pending_open = Some(crate::ui::messages::dialog::DialogOpen::Npc {
            unit: Some(NPC),
            id: 900,
        });
    }
    assert!(!ui.npc_menu_up(), "the greeting is not the built menu");
    assert!(ui.npc_interaction_up(), "the interaction is still open");
}

/// A mod panel that draws nothing: its presence makes the client fill
/// the mod panels' reads.
struct ModBox;

impl Panel for ModBox {
    fn id(&self) -> PanelId {
        PanelId(crate::mods::MOD_PANEL_IDS)
    }
    fn rect(&self) -> Rect {
        Rect::new(0, 0, 0, 0)
    }
    fn draw(&self, _ctx: &UiCtx, _out: &mut dyn UiDrawSink) {}
    fn hit(&self, _p: Point) -> Option<WidgetId> {
        None
    }
    fn event(&mut self, _e: UiEvent, _ctx: &UiCtx) -> UiResponse {
        UiResponse::Ignored
    }
}

impl crate::mods::PanelFactory for ModBox {
    fn make(&self, _files: &crate::ui::panels::UiFiles) -> Box<dyn Panel> {
        Box::new(ModBox)
    }
}

/// The play UI of a mod game that draws the NPC menu's box itself.
fn setup_mod_box() -> (OriginalUi, UiRoot) {
    let config = UiConfig {
        screen: Screen::R800,
        expansion_installed: true,
    };
    let mut ui = OriginalUi::new(config, None).unwrap();
    ui.set_mods(
        crate::mods::ClientMods::new()
            .with_panel(crate::mods::PanelPlace::Add { open: true }, ModBox)
            .without_npc_menu_box(),
    );
    let mut root = UiRoot::new(Box::new(NoPanelRules));
    ui.install(&mut root).unwrap();
    (ui, root)
}

/// A mod panel's choice of row `n`, as the client carries it out.
fn choose_row(ui: &mut OriginalUi, root: &mut UiRoot, w: &ClientWorld, n: usize) {
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: w,
        strings: &s,
    };
    ctx.request(crate::ui::mod_io::ModRequest::NpcRow(n));
    ui.apply_mod_requests(root).unwrap();
    ui.npc_menu_poll(w, root, &s);
}

fn texts_drawn(root: &UiRoot, w: &ClientWorld) -> Vec<String> {
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: w,
        strings: &s,
    };
    let mut out: Vec<UiDraw> = Vec::new();
    root.draw(&ctx, &mut out);
    out.iter()
        .filter_map(|d| match d {
            UiDraw::Text(t) => Some(utf(&t.text)),
            _ => None,
        })
        .collect()
}

// The mod game draws the box: the game's NPC panel draws none of it and
// exposes no row; the mod panel reads the box's items and rows as the
// game built them.
#[test]
fn a_mod_game_reads_the_npc_menu_and_the_game_draws_no_box() {
    let (mut ui, mut root) = setup_mod_box();
    let w = world(KASHYA, 10);
    open(&mut ui, &mut root, &w, KASHYA, 10);
    ui.refresh_mod_io();
    let s = Strs::new();
    let ctx = UiCtx {
        tick: 0,
        world: &w,
        strings: &s,
    };
    let m = ctx.npc_menu().expect("the menu is up");
    assert_eq!(
        (m.guid, m.class, m.talking, m.waiting),
        (NPC, KASHYA, false, false)
    );
    let items: Vec<(String, Option<usize>)> =
        m.items.iter().map(|i| (utf(&i.text), i.row)).collect();
    assert_eq!(
        items,
        vec![
            (String::new(), None),
            ("Talk".into(), Some(0)),
            ("Hire".into(), Some(1)),
            ("cancel".into(), Some(2)),
        ]
    );
    let kinds: Vec<_> = m.rows.iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds,
        vec![Some(OptionKind::Talk), Some(OptionKind::Hire), None]
    );
    let drawn = texts_drawn(&root, &w);
    assert!(!drawn.contains(&"Talk".to_string()), "{drawn:?}");
    assert!(root
        .ui_elements(&ctx)
        .iter()
        .all(|e| !e.id.starts_with("npc.menu")));
    // D2Gamma's own UI still draws it.
    let (mut ui, mut root) = setup();
    open(&mut ui, &mut root, &w, KASHYA, 10);
    assert!(texts_drawn(&root, &w).contains(&"Talk".to_string()));
}

// A row the mod panel chooses runs as a click on it: Talk opens the talk,
// Trade asks for the shop, Cancel ends the chat.
#[test]
fn a_mod_panels_row_runs_the_games_option() {
    let (mut ui, mut root) = setup_mod_box();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    root.take_intents();
    choose_row(&mut ui, &mut root, &w, 0);
    assert!(ui.npc_menu().unwrap().talking, "talk");
    assert!(root.take_intents().is_empty(), "talk sends nothing");

    let (mut ui, mut root) = setup_mod_box();
    open(&mut ui, &mut root, &w, AKARA, 1);
    let trade = ui
        .npc_menu()
        .unwrap()
        .rows
        .iter()
        .position(|r| r.kind == Some(OptionKind::Trade))
        .expect("Akara trades");
    choose_row(&mut ui, &mut root, &w, trade);
    assert_eq!(ui.npcm.borrow().shop_request, Some((NPC, AKARA)));

    let (mut ui, mut root) = setup_mod_box();
    open(&mut ui, &mut root, &w, AKARA, 1);
    root.take_intents();
    let cancel = ui.npc_menu().unwrap().rows.len() - 1;
    choose_row(&mut ui, &mut root, &w, cancel);
    let mut want = vec![0x30, 1, 0, 0, 0];
    want.extend_from_slice(&NPC.to_le_bytes());
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        vec![want]
    );
    assert!(!ui.is_open(8));
}

// With the box the mod game's, a press that reaches the game's NPC panel
// is outside the menu, even where the game's box would be: the chat ends
// and no option runs.
#[test]
fn a_press_that_reaches_the_hidden_box_ends_the_chat() {
    let (mut ui, mut root) = setup_mod_box();
    let w = world(AKARA, 1);
    open(&mut ui, &mut root, &w, AKARA, 1);
    root.take_intents();
    let p = ui.npc_menu_row_point(0).unwrap();
    click(&mut ui, &mut root, &w, p);
    assert_eq!(root.take_intents()[0].0[0], 0x30);
    assert!(!ui.is_open(8));
    assert!(ui.npc_menu().is_none(), "Talk did not run");
}

fn live_world(class: u32) -> ClientWorld {
    let mut w = world(class, 20);
    w.units.get_mut(&ME).unwrap().mode = 1;
    w
}

fn quest_flags(bits: &[(usize, usize)]) -> Output {
    let mut record = [0; 96];
    for (quest, bit) in bits {
        let n = 16 * quest + bit;
        record[n / 8] |= 1 << (n % 8);
    }
    Output::QuestFlags { record }
}

fn message(id: u8, a: u32, b: u32, c: Option<u32>) -> Vec<u8> {
    let mut v = vec![id];
    for n in [Some(a), Some(b), c].into_iter().flatten() {
        v.extend_from_slice(&n.to_le_bytes());
    }
    v
}

#[test]
fn travel_ends_the_talk_and_then_asks_for_the_level() {
    const WARRIV: u32 = 155;
    let (mut ui, mut root) = setup();
    let w = live_world(WARRIV);
    ui.apply_output(&quest_flags(&[(6, 0)]), &w).unwrap();
    open(&mut ui, &mut root, &w, WARRIV, 20);
    let rows = ui.npc_menu().unwrap().rows;
    assert_eq!(rows[1].kind, Some(OptionKind::Travel(40)));
    let at = ui.npc_menu_row_point(1).unwrap();
    click(&mut ui, &mut root, &w, at);
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        [message(0x30, 1, NPC, None), message(0x38, 0, NPC, Some(40))]
    );
    assert!(!ui.is_open(8));
}

#[test]
fn the_respec_asks_first_and_its_cancel_brings_the_menu_back() {
    let (mut ui, mut root) = setup();
    let w = live_world(AKARA);
    let open_confirm = |ui: &mut OriginalUi, root: &mut UiRoot| {
        let at = ui.npc_menu_row_point(2).unwrap();
        click(ui, root, &w, at);
        ui.npc_menu_poll(&w, root, &Strs::new());
        let strings: Vec<u16> = ui
            .npc_menu()
            .unwrap()
            .rows
            .iter()
            .map(|r| r.string)
            .collect();
        assert_eq!(strings, [STR_OK, STR_BACK]);
        assert!(root.take_intents().is_empty());
    };
    ui.apply_output(&quest_flags(&[(1, 0), (41, 1)]), &w)
        .unwrap();
    open(&mut ui, &mut root, &w, AKARA, 20);
    open_confirm(&mut ui, &mut root);
    let at = ui.npc_menu_row_point(1).unwrap();
    click(&mut ui, &mut root, &w, at);
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert_eq!(ui.npc_menu().unwrap().rows.len(), 4);
    open_confirm(&mut ui, &mut root);
    let esc = UiEvent::Action(ActionId(Action::GameMenu.index() as u16));
    send(&mut ui, &mut root, &w, esc);
    ui.npc_menu_poll(&w, &mut root, &Strs::new());
    assert_eq!(ui.npc_menu().unwrap().rows.len(), 4);
    open_confirm(&mut ui, &mut root);
    let at = ui.npc_menu_row_point(0).unwrap();
    click(&mut ui, &mut root, &w, at);
    assert_eq!(
        root.take_intents().iter().map(bytes).collect::<Vec<_>>(),
        [message(0x30, 1, NPC, None), message(0x38, 0, NPC, Some(0))]
    );
}

#[test]
fn the_respec_row_needs_a_reset_to_use() {
    for (bits, difficulty, shown) in [
        (&[(1, 0)][..], 0, false),
        (&[(1, 0), (41, 1)], 0, true),
        (&[(1, 0), (41, 1), (41, 0)], 0, false),
        (&[(1, 0)], 2, true),
        (&[(1, 0), (41, 0)], 2, false),
        (&[(41, 1)], 0, false),
    ] {
        let (mut ui, mut root) = setup();
        let mut w = live_world(AKARA);
        w.difficulty = difficulty;
        ui.apply_output(&quest_flags(bits), &w).unwrap();
        open(&mut ui, &mut root, &w, AKARA, 20);
        let rows = ui.npc_menu().unwrap().rows;
        assert_eq!(
            rows.iter().any(|r| r.kind == Some(OptionKind::Respec)),
            shown,
            "{bits:?} in difficulty {difficulty}"
        );
    }
}

#[test]
fn the_resurrect_row_is_hidden_in_classic_games() {
    for (expansion, shown) in [(0, false), (1, true)] {
        let (mut ui, mut root) = setup();
        let mut w = live_world(KASHYA);
        w.expansion = expansion;
        ui.npcm.borrow_mut().resurrect = Some(500);
        open(&mut ui, &mut root, &w, KASHYA, 20);
        let rows = ui.npc_menu().unwrap().rows;
        assert_eq!(
            rows.iter().any(|r| r.kind == Some(OptionKind::Resurrect)),
            shown,
            "expansion={expansion}"
        );
    }
}
