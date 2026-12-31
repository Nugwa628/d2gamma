use super::*;
use crate::bridge::output::Output;
use crate::bridge::world::UnitKey;
use crate::ui::states::id;

fn type_and_submit(u: &mut Ui, world: &ClientWorld, s: &str) {
    u.send(
        world,
        UiEvent::Action(ActionId(Action::OpenChat.index() as u16)),
    );
    // Same-frame Enter char from the OpenChat keypress must not close the prompt.
    u.send(world, UiEvent::Char(0x0D));
    assert!(u.ui.is_open(id::CHAT));
    assert!(u.ui.chat_typing());
    for c in s.encode_utf16() {
        u.send(world, UiEvent::Char(c));
    }
    u.send(world, UiEvent::Char(0x0D));
    assert!(!u.ui.is_open(id::CHAT));
    assert!(!u.ui.chat_typing());
}

#[test]
fn single_player_chat_prompt_draws_and_sends_players_overhead_and_whisper() {
    let mut u = ui(Some(areas()), true);
    let world = ClientWorld::default();
    u.send(
        &world,
        UiEvent::Action(ActionId(Action::OpenChat.index() as u16)),
    );
    u.send(&world, UiEvent::Char(0x0D));
    assert!(u.ui.is_open(id::CHAT));
    for c in "/players 8".encode_utf16() {
        u.send(&world, UiEvent::Char(c));
    }
    let ctx = UiCtx {
        world: &world,
        strings: &NoStrings,
        tick: 1,
    };
    let mut draws = Vec::new();
    u.root.draw(&ctx, &mut draws);
    assert!(draws.iter().any(|d| matches!(d, UiDraw::Rect(_))));
    assert!(draws.iter().any(|d| matches!(
        d,
        UiDraw::Text(t) if String::from_utf16_lossy(&t.text).contains("/players 8")
    )));
    u.send(&world, UiEvent::Char(0x0D));
    let intents: Vec<Vec<u8>> = u.root.take_intents().into_iter().map(|i| i.0).collect();
    assert_eq!(intents, vec![b"\x15\x01\x00/players 8\0\0\0".to_vec()]);

    type_and_submit(&mut u, &world, "!watch out");
    let intents: Vec<Vec<u8>> = u.root.take_intents().into_iter().map(|i| i.0).collect();
    assert_eq!(intents, vec![b"\x14\x00\x00watch out\0\0\0".to_vec()]);

    type_and_submit(&mut u, &world, "/w Deckard hello");
    let intents: Vec<Vec<u8>> = u.root.take_intents().into_iter().map(|i| i.0).collect();
    assert_eq!(intents, vec![b"\x15\x02\x00hello\0Deckard\0\0".to_vec()]);
}

#[test]
fn single_player_chat_commands_toggle_fps_nopickup_and_filter_chat() {
    let mut u = ui(Some(areas()), true);
    let world = ClientWorld::default();
    assert!(!u.ui.nopickup());
    assert!(!u.ui.take_fps_toggle());

    type_and_submit(&mut u, &world, "/fps");
    assert!(u.ui.take_fps_toggle());
    assert!(!u.ui.take_fps_toggle());

    type_and_submit(&mut u, &world, "/framerate");
    assert!(u.ui.take_fps_toggle());

    type_and_submit(&mut u, &world, "/nopickup");
    assert!(u.ui.nopickup());
    type_and_submit(&mut u, &world, "/nopickup");
    assert!(!u.ui.nopickup());

    type_and_submit(&mut u, &world, "/ignore Spammer");
    let msg = Output::ChatLine {
        kind: 1,
        lang: 0,
        unit: UnitKey {
            unit_type: 2,
            guid: 0,
        },
        b8: 0,
        b9: 1,
        name: b"Spammer".to_vec(),
        text: b"free gold".to_vec(),
        player_name: None,
        present: true,
    };
    assert!(u.ui.chat_line(&msg, false).is_none());

    type_and_submit(&mut u, &world, "/unignore Spammer");
    assert!(u.ui.chat_line(&msg, false).is_some());

    type_and_submit(&mut u, &world, "/filtermsg free gold");
    assert!(u.ui.chat_line(&msg, false).is_none());
    type_and_submit(&mut u, &world, "/unfiltermsg free gold");
    assert!(u.ui.chat_line(&msg, false).is_some());
}
