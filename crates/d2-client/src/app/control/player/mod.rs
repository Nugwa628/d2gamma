//! Player commands: `goto`, `talk`, `attack`, `buy` and the rest, each one
//! thing a player does, run to its end with one reply. A command only moves
//! the pointer, clicks and presses keys ([`Game::input`]) and reads what the
//! client shows; the server is never changed. `autoplay-host` and
//! `play --control` run the same code over their own [`Game`].

pub mod commands;
pub mod live;
pub mod nav;
pub mod parse;
pub mod remote;
#[cfg(test)]
mod tests;

use serde_json::{json, Value};

use crate::bridge::world::UnitKey;
use crate::ui::ui_ids::UiElement;
use crate::ui::{Point, PointerButton};
use nav::{Cell, Nav, Rect};
pub use parse::{parse, Cmd, Line, Spec};

/// One pointer or key event of a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Move(Point),
    Press(PointerButton, Point),
    Release(PointerButton, Point),
    /// A virtual key through the bindings.
    Key(u32),
    /// Ctrl held (or let go) for the clicks that follow.
    Ctrl(bool),
}

/// What a unit is to the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Npc,
    Monster,
    Object,
    Item,
    Exit,
    /// A dead player's body with its worn items.
    Corpse,
    Player,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Npc => "npc",
            Kind::Monster => "monster",
            Kind::Object => "object",
            Kind::Item => "item",
            Kind::Exit => "exit",
            Kind::Corpse => "corpse",
            Kind::Player => "player",
        }
    }
}

/// A unit the client shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub key: UnitKey,
    pub kind: Kind,
    pub class: u32,
    /// The items-table code of an item, else empty.
    pub code: String,
    pub name: String,
    pub cell: Cell,
    pub mode: u32,
    pub dead: bool,
    pub hostile: bool,
    pub door: bool,
    pub life: i32,
    /// How many items a corpse wears.
    pub wears: u32,
    /// The window an object opens by its data.
    pub opens: Option<Opens>,
    /// The level an exit leads to.
    pub leads_to: Option<u32>,
    /// Where to point at it, in frame pixels.
    pub at: (i32, i32),
}

/// A window an object opens when it is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opens {
    /// Its UI state ([`panel`]).
    pub panel: u8,
    /// Only for a character with the item it takes.
    pub needs_item: bool,
}

/// What the item window (orifice, imbue, sockets) holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Empty,
    Filled,
    /// Confirmed; the server has not answered.
    Waiting,
}

/// An item the player holds or a store shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub guid: u32,
    pub code: String,
    pub name: String,
    pub place: Place,
    /// Belt slot or body location.
    pub slot: u16,
    pub count: i32,
    /// How many gems, runes and jewels sit in its sockets.
    pub filled: u32,
    /// Its first cell in a grid, and how many cells it takes.
    pub cell: (i32, i32),
    pub size: (i32, i32),
    /// Its cell in the open panel, in frame pixels.
    pub at: Option<Point>,
    pub price: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Pack,
    Stash,
    Cube,
    Belt,
    Worn,
    Cursor,
    Store,
}

/// The local player.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Me {
    pub cell: Cell,
    pub level: u32,
    pub dead: bool,
    pub life: (i32, i32),
    pub mana: (i32, i32),
    pub clvl: i32,
    pub exp: u32,
    pub gold: i32,
    pub stat_points: i32,
    pub skill_points: i32,
    pub mode: u32,
}

/// What the client shows between two ticks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub me: Me,
    /// Where a click on the character's own cell goes, in frame pixels.
    pub feet: (i32, i32),
    pub level_name: String,
    pub units: Vec<Unit>,
    pub hover: Option<UnitKey>,
    /// UI states that are on ([`panel`]).
    pub open: Vec<u8>,
    /// The NPC menu's or the talk topics' rows, top down.
    pub menu: Vec<String>,
    pub topics: bool,
    pub npc: Option<u32>,
    pub talking: bool,
    pub dialog: bool,
    pub waiting: bool,
    pub shop: bool,
    /// The item window, while it is open.
    pub slot: Option<Slot>,
    /// The pointer waits for an item to identify.
    pub identify: bool,
    pub waypoints: Vec<Waypoint>,
    pub running: bool,
    pub skills: Vec<u16>,
    /// The left and right mouse skills.
    pub hands: [Option<u16>; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waypoint {
    pub level: u32,
    pub name: String,
    pub known: bool,
    pub current: bool,
}

/// UI state numbers of the panels the commands use.
pub mod panel {
    pub const INVENTORY: u8 = 1;
    pub const CHARACTER: u8 = 2;
    pub const SKILL_SELECT: u8 = 3;
    pub const SKILL_TREE: u8 = 4;
    pub const NPC_MENU: u8 = 8;
    pub const GAME_MENU: u8 = 9;
    pub const SHOP: u8 = 0x0C;
    pub const SOCKET: u8 = 0x0E;
    pub const WAYPOINT: u8 = 0x14;
    pub const STASH: u8 = 0x19;
    pub const CUBE: u8 = 0x1A;
    /// States that leave the world clickable: new-point buttons, automap,
    /// Show Items, quest button, hireling icons, mini panel, help button.
    const HARMLESS: [u8; 9] = [0, 6, 7, 0x0A, 0x0D, 0x11, 0x13, 0x15, 0x22];

    /// Whether an open `state` takes world clicks away.
    pub fn covers(state: u8) -> bool {
        !HARMLESS.contains(&state)
    }

    /// Its name, as `ui.open(NAME)` takes it.
    pub fn name(state: u8) -> String {
        let names = crate::app::repro::query::UI_NAMES;
        names
            .iter()
            .find(|(_, s)| *s == state)
            .map_or_else(|| format!("{state:#04x}"), |(n, _)| (*n).to_owned())
    }

    /// The names of the open `states` that cover the world.
    pub fn names(states: &[u8]) -> Vec<String> {
        let covering = states.iter().filter(|s| covers(**s));
        covering.map(|s| name(*s)).collect()
    }
}

/// A connection from one level to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub from: u32,
    pub to: u32,
    /// Through an exit to click, else over the shared border.
    pub exit: bool,
}

/// One room of a level, with collision once it is streamed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    pub level: u32,
    pub rect: Rect,
    pub grid: Option<(Rect, Vec<u8>)>,
    /// Levels its exits lead to.
    pub exits: Vec<u32>,
    /// Units the map places here: unit type, class, cell.
    pub presets: Vec<(u8, u32, Cell)>,
    /// Teleport pads: where one stands and where its partner does.
    pub pads: Vec<(Cell, Cell)>,
}

/// One level of the map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelMap {
    pub id: u32,
    pub rect: Rect,
    pub rooms: Vec<Room>,
}

/// The game as a player command uses it.
pub trait Game {
    /// Server ticks per second.
    fn hz(&self) -> u32;
    fn view(&mut self) -> Result<View, String>;
    /// The player's own and the open store's items.
    fn items(&mut self) -> Result<Vec<Item>, String>;
    fn map(&mut self, levels: &[u32]) -> Result<Vec<LevelMap>, String>;
    fn links(&mut self) -> Result<Vec<Link>, String>;
    fn elements(&mut self) -> Result<Vec<UiElement>, String>;
    fn input(&mut self, input: Input) -> Result<(), String>;
    fn tick(&mut self, n: u32) -> Result<(), String>;
    /// How often each client message was sent.
    fn sent(&mut self, id: u8) -> Result<u32, String>;
    /// How often each server message was received.
    fn received(&mut self, id: u8) -> Result<u32, String>;
    /// The full `state` reply, for `wait until`.
    fn state(&mut self) -> Result<Value, String>;
    fn skill_id(&mut self, name: &str) -> Result<Option<u16>, String>;
    fn level_id(&mut self, name: &str) -> Result<Option<u32>, String>;
    /// The unit types and classes a named target may have on the map.
    fn classes(&mut self, target: &Spec) -> Result<Vec<(u8, u32)>, String>;
    /// Runs one allowed strength help ([`parse::strength_help`]).
    fn help(&mut self, command: &d2_proto::dev::DevCommand) -> Result<String, String>;
}

/// Why a command ended without doing what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub why: Why,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A path exists but the character stopped moving on it.
    Blocked,
    /// The known map holds no way there.
    NoPath,
    Died,
    /// The game does not offer it now (menu row, waypoint, store item, skill).
    NotOffered,
    /// No such unit, item or level.
    NotFound,
    /// The command's own time limit.
    Limit,
    /// It was tried and nothing came of it; the detail says how far it got.
    Refused,
    /// An item or gold left its place and did not arrive.
    Lost,
    /// The game's own fault: a window that should have opened did not.
    NoPanel,
    /// The tool could not read or drive the game.
    Tool,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Blocked => "blocked",
            Why::NoPath => "no_path",
            Why::Died => "died",
            Why::NotOffered => "not_offered",
            Why::NotFound => "not_found",
            Why::Limit => "limit",
            Why::Refused => "refused",
            Why::Lost => "lost",
            Why::NoPanel => "no_panel",
            Why::Tool => "tool",
        }
    }
}

pub fn stop<T>(why: Why, detail: impl Into<String>) -> Result<T, Stop> {
    Err(Stop {
        why,
        detail: detail.into(),
    })
}

impl From<String> for Stop {
    fn from(detail: String) -> Self {
        Stop {
            why: Why::Tool,
            detail,
        }
    }
}

/// What the commands remember between two lines: the rooms seen so far, and
/// the level and cell where the character's body was left last.
#[derive(Default)]
pub struct Player {
    nav: Nav,
    fell: Option<(u32, Cell)>,
}

impl Player {
    /// Runs one command to its end; its one reply.
    pub fn run(&mut self, game: &mut dyn Game, line: &Line) -> Value {
        let before = game.view().and_then(|v| Ok((v, game.items()?)));
        let hz = game.hz().max(1);
        let fell = |me: &Me| me.dead.then_some((me.level, me.cell));
        if let Ok((v, _)) = &before {
            self.fell = fell(&v.me).or(self.fell);
        }
        let mut run = commands::Run::new(game, &mut self.nav, &mut self.fell, line);
        let result = run.command(&line.cmd);
        let settled = run.let_go();
        let ticks = run.ticks;
        let result = result.and_then(|v| settled.map(|()| v));
        let after = game.view().and_then(|v| Ok((v, game.items()?)));
        if let Ok((v, _)) = &after {
            self.fell = fell(&v.me).or(self.fell);
        }
        let mut reply = match result {
            Ok(v) => {
                let mut r = json!({"k": "ok", "cmd": line.cmd.name()});
                if let (Some(r), Value::Object(v)) = (r.as_object_mut(), v) {
                    r.extend(v);
                }
                r
            }
            Err(s) => json!({
                "k": "error", "cmd": line.cmd.name(),
                "error": format!("{}: {}: {}", line.cmd.name(), s.why.name(), s.detail),
                "why": s.why.name(), "detail": s.detail,
            }),
        };
        reply["ticks"] = json!(ticks);
        reply["seconds"] = json!((f64::from(ticks) / f64::from(hz) * 100.0).round() / 100.0);
        if let (Ok(b), Ok(a)) = (before, after) {
            reply["changed"] = changed(&b, &a);
        }
        reply
    }
}

/// The player facts that differ, each as its new value or its difference.
fn changed(b: &(View, Vec<Item>), a: &(View, Vec<Item>)) -> Value {
    let mut out = serde_json::Map::new();
    let (m, n) = (&b.0.me, &a.0.me);
    if m.level != n.level {
        out.insert("level".into(), json!([n.level, a.0.level_name]));
    }
    if m.cell != n.cell {
        out.insert("pos".into(), json!([n.cell.0, n.cell.1]));
    }
    for (name, x, y) in [
        ("life", m.life.0, n.life.0),
        ("mana", m.mana.0, n.mana.0),
        ("gold", m.gold, n.gold),
        ("clvl", m.clvl, n.clvl),
        ("stat_points", m.stat_points, n.stat_points),
        ("skill_points", m.skill_points, n.skill_points),
    ] {
        if x != y {
            out.insert(name.into(), json!(y - x));
        }
    }
    if m.exp != n.exp {
        out.insert("exp".into(), json!(i64::from(n.exp) - i64::from(m.exp)));
    }
    let held = |items: &[Item]| -> std::collections::BTreeMap<u32, String> {
        items
            .iter()
            .filter(|i| i.place != Place::Store)
            .map(|i| (i.guid, i.code.clone()))
            .collect()
    };
    let (x, y) = (held(&b.1), held(&a.1));
    let only = |p: &std::collections::BTreeMap<u32, String>,
                q: &std::collections::BTreeMap<u32, String>| {
        p.iter()
            .filter(|(g, _)| !q.contains_key(g))
            .map(|(_, c)| c.clone())
            .collect::<Vec<_>>()
    };
    for (name, list) in [("items_in", only(&y, &x)), ("items_out", only(&x, &y))] {
        if !list.is_empty() {
            out.insert(name.into(), json!(list));
        }
    }
    Value::Object(out)
}
