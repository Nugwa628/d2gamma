//! `save FILE` of `autoplay-host`: the file holds the running character and
//! the game does not notice.
use d2_client::app::autoplay_host::{Command, Host, HostArgs};
use d2_client::app::control::protocol::parse_command;
use d2_client::bridge::state::StateSource;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn host(dir: &Path) -> Host {
    Host::start(&HostArgs {
        game_dir: Some(dir.to_owned()),
        new: Some(("amazon".into(), "Keeper".into())),
        seed: Some(7),
        ..Default::default()
    })
    .unwrap()
}

fn run(host: &mut Host, line: &str) -> Value {
    host.run(parse_command(line).unwrap()).unwrap().unwrap()
}

fn snapshot(host: &Host) -> String {
    let server = host.server();
    let mut server = server.lock().unwrap();
    server.state_snapshot().unwrap().to_json_line()
}

/// The states of a short game, each tick's; `save`: written in the middle.
fn play(dir: &Path, save: Option<&Path>) -> (Vec<String>, Host) {
    let mut host = host(dir);
    for line in ["dev level 12", "dev statpts 7", "dev gold 777"] {
        let r = run(&mut host, line);
        assert_eq!(r["k"], "ok", "{r}");
    }
    let mut states = Vec::new();
    for tick in 0..40 {
        if tick == 20 {
            if let Some(file) = save {
                let passes = host.passes();
                let r = run(&mut host, &format!("save {}", file.display()));
                assert_eq!(r, serde_json::json!({"k": "ok", "cmd": "save"}));
                assert_eq!(host.passes(), passes, "a save takes no time");
            }
        }
        host.step(1);
        states.push(snapshot(&host));
    }
    (states, host)
}

/// What makes the character: its base stats on the server and its items as
/// a player sees them.
fn owned(host: &mut Host) -> (Vec<Value>, Vec<String>) {
    let state = host.run(Command::State).unwrap().unwrap();
    let units = state["snap"]["units"].as_array().unwrap();
    let me = units
        .iter()
        .find(|u| u["ut"] == 0 && u["g"] == state["local"])
        .unwrap();
    let mut stats = me["fs"].as_array().unwrap().clone();
    // The test tables give life, mana and stamina too few bits in a save.
    stats.retain(|s| !(6..=11).contains(&s[0].as_u64().unwrap()));
    let look = run(host, "look")["text"].as_str().unwrap().to_owned();
    let items = ["Worn: ", "Inventory: ", "Belt: "].iter().map(|t| {
        let rest = look.split_once(t).map_or("", |(_, r)| r);
        format!("{t}{}", rest.split(". ").next().unwrap_or_default())
    });
    (stats, items.collect())
}

#[test]
fn a_save_changes_nothing_and_loads_as_the_same_character() {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let root: PathBuf = tmp.join(format!("host-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("game");
    let mut data = test_fixtures::play::playable();
    crate::app_support::add_play_art(&mut data.stored);
    test_fixtures::cache::copy_install(tmp, &dir, &data).unwrap();

    let file = root.join("saved here.d2s");
    let (plain, _) = play(&dir, None);
    let (saved, mut host) = play(&dir, Some(&file));
    assert!(plain == saved, "the save changed the game");

    let before = owned(&mut host);
    for (stat, value) in [(12, 12), (14, 777)] {
        assert!(before.0.contains(&serde_json::json!([stat, 0, value])));
    }
    let r = run(&mut host, &format!("load {} normal", file.display()));
    assert_eq!(r["k"], "ok", "{r}");
    host.step(5);
    assert_eq!(owned(&mut host), before);

    let none = host.run(parse_command(&format!("save {}", dir.join("x/\0").display())).unwrap());
    assert!(none.is_err(), "a file that cannot be written is an error");
    let _ = std::fs::remove_dir_all(&root);
}
