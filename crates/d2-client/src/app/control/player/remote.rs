//! A [`Game`] on another thread: `play --control` runs a command on a worker
//! and serves its reads and ticks between two frames.

use std::sync::mpsc::{channel, Receiver, Sender};

use serde_json::Value;

use super::{Game, Input, Item, LevelMap, Line, Link, Player, Spec, View};
use crate::ui::ui_ids::UiElement;

/// Work for the thread that owns the game.
pub type Job = Box<dyn FnOnce(&mut dyn Game) + Send>;

pub enum Ask {
    Do(Job),
    /// Run so many server ticks, then answer on the channel.
    Tick(u32, Sender<Result<(), String>>),
    Done(Box<(Player, Value)>),
}

struct Remote {
    asks: Sender<Ask>,
    hz: u32,
}

const GONE: &str = "the game ended the command";

impl Remote {
    fn ask<T: Send + 'static>(
        &mut self,
        f: impl FnOnce(&mut dyn Game) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (tx, rx) = channel();
        let job: Job = Box::new(move |g| {
            let _ = tx.send(f(g));
        });
        self.asks.send(Ask::Do(job)).map_err(|_| GONE)?;
        rx.recv().map_err(|_| GONE)?
    }
}

impl Game for Remote {
    fn hz(&self) -> u32 {
        self.hz
    }
    fn view(&mut self) -> Result<View, String> {
        self.ask(|g| g.view())
    }
    fn items(&mut self) -> Result<Vec<Item>, String> {
        self.ask(|g| g.items())
    }
    fn map(&mut self, levels: &[u32]) -> Result<Vec<LevelMap>, String> {
        let levels = levels.to_vec();
        self.ask(move |g| g.map(&levels))
    }
    fn links(&mut self) -> Result<Vec<Link>, String> {
        self.ask(|g| g.links())
    }
    fn elements(&mut self) -> Result<Vec<UiElement>, String> {
        self.ask(|g| g.elements())
    }
    fn input(&mut self, input: Input) -> Result<(), String> {
        self.ask(move |g| g.input(input))
    }
    fn tick(&mut self, n: u32) -> Result<(), String> {
        if n == 0 {
            return Ok(());
        }
        let (tx, rx) = channel();
        self.asks.send(Ask::Tick(n, tx)).map_err(|_| GONE)?;
        rx.recv().map_err(|_| GONE)?
    }
    fn sent(&mut self, id: u8) -> Result<u32, String> {
        self.ask(move |g| g.sent(id))
    }
    fn received(&mut self, id: u8) -> Result<u32, String> {
        self.ask(move |g| g.received(id))
    }
    fn state(&mut self) -> Result<Value, String> {
        self.ask(|g| g.state())
    }
    fn skill_id(&mut self, name: &str) -> Result<Option<u16>, String> {
        let name = name.to_owned();
        self.ask(move |g| g.skill_id(&name))
    }
    fn level_id(&mut self, name: &str) -> Result<Option<u32>, String> {
        let name = name.to_owned();
        self.ask(move |g| g.level_id(&name))
    }
    fn classes(&mut self, target: &Spec) -> Result<Vec<(u8, u32)>, String> {
        let target = target.clone();
        self.ask(move |g| g.classes(&target))
    }
    fn help(&mut self, command: &d2_proto::dev::DevCommand) -> Result<String, String> {
        let command = command.clone();
        self.ask(move |g| g.help(&command))
    }
}

/// Starts `line` on a worker; what it asks arrives on the channel, the last
/// ask is its reply.
pub fn start(mut player: Player, line: Line, hz: u32) -> std::io::Result<Receiver<Ask>> {
    let (asks, rx) = channel();
    std::thread::Builder::new()
        .name("player-command".into())
        .spawn(move || {
            let mut game = Remote {
                asks: asks.clone(),
                hz,
            };
            let reply = player.run(&mut game, &line);
            let _ = asks.send(Ask::Done(Box::new((player, reply))));
        })?;
    Ok(rx)
}
