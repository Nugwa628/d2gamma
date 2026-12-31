//! The player commands themselves, over any [`Game`].

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::nav::{self, distance, Cell, Goal, Grid, Nav};
use super::parse::{Cmd, Into, Line, Off, Spec, What};
use super::{panel, stop, Game, Input, Item, Kind, LevelMap, Place, Slot, Stop, Unit, View, Why};
use crate::bridge::world::UnitKey;
use crate::ui::{Point, PointerButton};

const LEFT: PointerButton = PointerButton::Left;
const RIGHT: PointerButton = PointerButton::Right;

const KEY_CLEAR: u32 = 0x20;
const KEY_ESC: u32 = 0x1B;
const KEY_INVENTORY: u32 = 0x49;
const KEY_CHARACTER: u32 = 0x43;
const KEY_SKILLS: u32 = 0x54;
const KEY_RUN: u32 = 0x52;

/// Client messages that use an item: from the belt and from a grid.
const USE_MESSAGES: [u8; 2] = [0x26, 0x20];

/// Client messages that take an item on the cursor: from a grid, the body
/// and the belt.
const LIFT_MESSAGES: [u8; 3] = [0x19, 0x1C, 0x24];
const DROP_MESSAGE: u8 = 0x17;
/// Client messages that wear the cursor item.
const WEAR_MESSAGES: [u8; 4] = [0x1A, 0x1B, 0x1D, 0x1E];
/// Client messages that use the left or the right skill.
const SKILL_MESSAGES: [u8; 12] = [
    0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11,
];
const INTERACT_MESSAGE: u8 = 0x13;
const PICKUP_MESSAGE: u8 = 0x16;
const GOLD: &str = "gld";
/// The object class of the portal a scroll opens.
const TOWN_PORTAL: u32 = 59;
/// Server messages that ask the client to open a window.
const OPEN_MESSAGES: [u8; 3] = [0x58, 0x63, 0x77];

/// Seconds a walk goes on without getting anywhere new.
const PATIENCE: u32 = 15;
/// Seconds a command goes on while the character sees no new ground and no
/// foe loses life it had not lost before.
const STANDS: u32 = 30;
/// Seconds until a used item is used up: a book counts down late.
const USES: u32 = 5;
/// Clicks on a closed door before the walk looks for another way.
const DOOR_TRIES: u32 = 3;

/// The clickable box of a body around its feet: half the width, above, below.
const BODY: (i32, i32, i32) = (
    crate::bridge::hover::HIT_HALF_WIDTH,
    crate::bridge::hover::HIT_ABOVE,
    crate::bridge::hover::HIT_BELOW,
);

/// How close the character walks before it clicks a unit.
const REACH: i32 = 5;
/// The farthest a unit is attacked or clicked from.
const SIGHT: i32 = 14;

/// Points tried on a unit, from the one it is drawn at.
const AIM: [(i32, i32); 9] = [
    (0, -8),
    (0, -24),
    (0, -40),
    (-14, -16),
    (14, -16),
    (0, 0),
    (-14, -36),
    (14, -36),
    (0, -60),
];

const NOTHING: &str =
    "clicked, nothing changed: no window, no menu, no mode change, no level change";

/// How far the character moves in one tick at most.
const STEP: i32 = 4;

type Done<T = Value> = Result<T, Stop>;

/// Whether a player in `mode` attacks, casts, throws, kicks or runs a skill's
/// sequence; standing, moving, blocking, being hit and dying are not that.
fn acts(mode: u32) -> bool {
    matches!(mode, 7 | 8 | 10..=16 | 18)
}

fn busy(mode: u32) -> bool {
    matches!(mode, 4 | 7..=19)
}

fn barrier_between(grid: &Grid, a: Cell, b: Cell) -> bool {
    let n = distance(a, b).max(1);
    (1..=n).any(|i| {
        let step = |p: i32, q: i32| p + ((q - p) * i * 2 + (q - p).signum() * n) / (2 * n);
        matches!(
            grid.at((step(a.0, b.0), step(a.1, b.1))),
            nav::WALL | nav::DOOR
        )
    })
}

/// The book that takes in a scroll of `code`, else `code`.
fn stack_of(code: &str) -> &str {
    match code {
        "tsc" => "tbk",
        "isc" => "ibk",
        c => c,
    }
}

/// What the character holds: each item's code and count, and the gold.
struct Held {
    items: BTreeMap<u32, (String, i32)>,
    gold: i32,
}

impl Held {
    /// A stack of `code`, or the book for it, that grew since `before`.
    fn stacked(&self, before: &Held, code: &str) -> bool {
        self.items.iter().any(|(g, (c, n))| {
            (c == code || c == stack_of(code)) && before.items.get(g).is_some_and(|b| *n > b.1)
        })
    }

    fn new_item(&self, before: &Held) -> bool {
        self.gained(before) > 0
    }

    fn gained(&self, before: &Held) -> usize {
        let new = |g: &&u32| !before.items.contains_key(g);
        self.items.keys().filter(new).count()
    }
}

/// How far the use of an object got.
struct Used {
    /// The server asked the client to open a window.
    asked: bool,
    /// The client sent the use.
    sent: bool,
    /// Where the character stands, and whether that is at the object.
    at: Cell,
    there: bool,
}

impl Used {
    /// The use reached the server from the object's side.
    fn proper(&self) -> bool {
        self.sent && self.there
    }

    fn text(&self) -> String {
        let sent = match self.sent {
            true => "the client sent the use",
            false => "the client sent no use of it",
        };
        let there = if self.there { "" } else { " away from it" };
        format!("{sent}; the character is at {:?}{there}", self.at)
    }
}

/// How a fight with one unit ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fight {
    Killed,
    /// The client lost sight of it.
    Gone,
}

/// Where a target was found.
enum Found {
    Unit(Unit),
    /// Only on the map: its room is not streamed in.
    Placed(Cell),
}

/// Whether a walk still gets anywhere: new ground, new rooms, less way left.
struct Progress {
    ground: BTreeSet<Cell>,
    rooms: usize,
    left: usize,
    since: u32,
}

/// What a command has got done, over all its walks and fights.
#[derive(Default)]
struct Deeds {
    ground: BTreeSet<(u32, Cell)>,
    /// The least life seen on each foe.
    lives: BTreeMap<UnitKey, i32>,
    since: u32,
}

/// A closed door that the walk could not open.
struct Jammed {
    door: Unit,
    why: String,
}

/// What a player sees change on screen.
#[derive(PartialEq)]
struct Shown {
    open: Vec<u8>,
    level: u32,
    menu: Vec<String>,
    npc: Option<u32>,
    dialog: bool,
    slot: Option<Slot>,
}

impl Shown {
    fn of(v: &View) -> Shown {
        Shown {
            open: v.open.clone(),
            level: v.me.level,
            menu: v.menu.clone(),
            npc: v.npc,
            dialog: v.dialog,
            slot: v.slot,
        }
    }

    /// The covering panels open in `v` and not here.
    fn opened(&self, v: &View) -> Vec<String> {
        let new = v.open.iter().filter(|p| !self.open.contains(p));
        panel::names(&new.copied().collect::<Vec<_>>())
    }
}

/// One command at work.
pub struct Run<'a> {
    game: &'a mut dyn Game,
    nav: &'a mut Nav,
    fell: &'a mut Option<(u32, Cell)>,
    /// Rooms in sight at some time during this command.
    sighted: BTreeSet<(u32, nav::Rect)>,
    hz: u32,
    limit: u32,
    seconds: u32,
    pub ticks: u32,
    held: Option<(PointerButton, Point)>,
    /// Failed clicks on each closed door.
    door_tries: BTreeMap<UnitKey, u32>,
    jammed: Vec<Jammed>,
    /// Walks to unseen rooms in a row that got stuck.
    held_up: u32,
    deeds: Deeds,
    /// The unit the command clicks next: a walk ends where it covers the way.
    wanted: Option<UnitKey>,
    /// What covers all ground on the way.
    covers: Vec<UnitKey>,
    /// How far off the clicks past a cover went.
    past: BTreeSet<Cell>,
    fighting: Vec<UnitKey>,
    unhit: BTreeMap<UnitKey, (Cell, String)>,
}

fn plural(list: &[String]) -> String {
    if list.is_empty() {
        "none".into()
    } else {
        list.join(", ")
    }
}

/// The text the menus match: lower case, only letters and digits.
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl<'a> Run<'a> {
    pub fn new(
        game: &'a mut dyn Game,
        nav: &'a mut Nav,
        fell: &'a mut Option<(u32, Cell)>,
        line: &Line,
    ) -> Self {
        let hz = game.hz().max(1);
        let seconds = line.max.unwrap_or_else(|| line.cmd.limit());
        Run {
            game,
            nav,
            fell,
            sighted: BTreeSet::new(),
            hz,
            limit: seconds.saturating_mul(hz),
            seconds,
            ticks: 0,
            held: None,
            door_tries: BTreeMap::new(),
            jammed: Vec::new(),
            held_up: 0,
            deeds: Deeds::default(),
            wanted: None,
            covers: Vec::new(),
            past: BTreeSet::new(),
            fighting: Vec::new(),
            unhit: BTreeMap::new(),
        }
    }

    /// Whether nothing has come of the command for [`STANDS`] seconds.
    fn stands(&mut self, v: &View) -> bool {
        let (x, y) = v.me.cell;
        let mut new = self.deeds.ground.insert((v.me.level, (x / 5, y / 5)));
        for u in &v.units {
            if !u.hostile && !self.deeds.lives.contains_key(&u.key) {
                continue;
            }
            let life = if u.dead { 0 } else { u.life };
            let least = self.deeds.lives.entry(u.key).or_insert(life);
            new |= life < *least;
            *least = life.min(*least);
        }
        if new {
            self.deeds.since = self.ticks;
        }
        self.ticks - self.deeds.since > STANDS * self.hz
    }

    pub fn command(&mut self, cmd: &Cmd) -> Done {
        match cmd {
            Cmd::GotoLevel(name) => self.goto_named_level(name),
            Cmd::GotoPoint(x, y) => {
                self.ready()?;
                let goal = Goal::Near((*x, *y), 2);
                self.walk(goal)?;
                let v = self.view()?;
                if !goal.met(v.me.cell) {
                    return stop(
                        Why::Blocked,
                        format!(
                            "the walk to ({x}, {y}) ended in {} at {:?}",
                            v.level_name, v.me.cell
                        ),
                    );
                }
                Ok(json!({}))
            }
            Cmd::GotoUnit(spec) => self.goto_unit(spec),
            Cmd::Talk(spec) => self.talk(spec),
            Cmd::Choose(text) => self.choose(text),
            Cmd::Leave => {
                self.clear_screen()?;
                Ok(json!({}))
            }
            Cmd::Attack { target, skill } => self.attack(target, skill.as_deref()),
            Cmd::Clear { radius, skill } => self.clear(*radius as i32, skill.as_deref()),
            Cmd::Cast { skill, at } => self.cast(skill, at.as_ref()),
            Cmd::Pickup(spec) => self.pickup(spec),
            Cmd::Equip { item, slot } => self.equip(item, *slot),
            Cmd::Use(spec) => self.use_item(spec),
            Cmd::Buy { item, count } => self.buy(item, *count),
            Cmd::Sell(spec) => self.sell(spec),
            Cmd::Waypoint(level) => self.waypoint(level),
            Cmd::Operate(spec) => self.operate(spec),
            Cmd::Learn { skill, count } => self.learn(skill, *count),
            Cmd::Spend { stat, count } => self.spend(*stat, *count),
            Cmd::Wait(s) => {
                self.tick(s.saturating_mul(self.hz))?;
                Ok(json!({}))
            }
            Cmd::WaitUntil(check) => self.wait_until(check),
            Cmd::Look => self.look(),
            Cmd::Put { item, into } => self.put(item, into),
            Cmd::Press(button) => self.press(button),
            Cmd::Corpse => self.corpse(),
            Cmd::Unequip(off) => self.unequip(off),
            Cmd::Drop(spec) => self.drop_item(spec),
            Cmd::Assign { skill, hand } => self.assign(skill, *hand),
            Cmd::Help(c) => {
                let text = self.game.help(c).or_else(|e| stop(Why::Refused, e))?;
                self.tick(self.part(4))?;
                Ok(json!({"text": text}))
            }
        }
    }

    /// Lets go of a held mouse button.
    pub fn let_go(&mut self) -> Done<()> {
        if let Some((button, at)) = self.held.take() {
            self.game.input(Input::Release(button, at))?;
            self.game.tick(1)?;
            self.ticks += 1;
        }
        Ok(())
    }

    /// Ticks of one `n`th of a second.
    fn part(&self, n: u32) -> u32 {
        (self.hz / n).max(1)
    }

    fn tick(&mut self, n: u32) -> Done<()> {
        if self.ticks.saturating_add(n) > self.limit {
            let left = self.limit.saturating_sub(self.ticks);
            self.game.tick(left)?;
            self.ticks += left;
            return stop(
                Why::Limit,
                format!("not done after {} s of game time", self.seconds),
            );
        }
        self.game.tick(n)?;
        self.ticks += n;
        Ok(())
    }

    /// What the client shows; an error once the character is dead.
    fn view(&mut self) -> Done<View> {
        let v = self.game.view()?;
        if v.me.dead {
            return stop(
                Why::Died,
                format!(
                    "the character died at {:?} in {}; near: {}",
                    v.me.cell,
                    v.level_name,
                    near_foes(&v)
                ),
            );
        }
        Ok(v)
    }

    /// Ticks until `done` holds, at most `parts` fourths of a second.
    fn until(&mut self, parts: u32, mut done: impl FnMut(&View) -> bool) -> Done<Option<View>> {
        for _ in 0..(self.hz * parts / 4).max(1) {
            self.tick(1)?;
            let v = self.view()?;
            if done(&v) {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }

    fn click(&mut self, button: PointerButton, at: Point) -> Done<()> {
        self.game.input(Input::Move(at))?;
        self.tick(1)?;
        self.game.input(Input::Press(button, at))?;
        self.game.input(Input::Release(button, at))?;
        self.tick(1)
    }

    fn key(&mut self, vk: u32) -> Done<()> {
        self.game.input(Input::Key(vk))?;
        self.tick(2)
    }

    /// Clicks the UI element `id`, or says it is not on screen.
    fn element(&mut self, button: PointerButton, id: &str) -> Done<()> {
        let els = self.game.elements()?;
        match els.iter().find(|e| e.id == id) {
            Some(e) => self.click(button, e.at),
            None => stop(Why::NotOffered, format!("`{id}` is not on screen")),
        }
    }

    /// Closes every panel and talk, as a player does before walking.
    fn clear_screen(&mut self) -> Done<()> {
        for turn in 0..40 {
            let v = self.view()?;
            let menu = v.npc.is_some() || v.topics || v.dialog;
            if !menu && !v.open.iter().any(|p| panel::covers(*p)) {
                return Ok(());
            }
            let esc = v.open.contains(&panel::GAME_MENU) || (menu && turn % 2 == 1);
            self.key(if esc { KEY_ESC } else { KEY_CLEAR })?;
            self.tick(self.part(10))?;
        }
        let v = self.view()?;
        stop(
            Why::Blocked,
            format!("panels stay open: ui {:?}, npc {:?}", v.open, v.npc),
        )
    }

    /// The screen free for world clicks and the character running.
    fn ready(&mut self) -> Done<()> {
        self.clear_screen()?;
        if !self.view()?.running {
            self.key(KEY_RUN)?;
        }
        Ok(())
    }

    // ---- walking ----

    /// The screen point of `cell`, when a world click can reach it.
    fn ground(v: &View, cell: Cell) -> Option<Point> {
        let (dx, dy) = (cell.0 - v.me.cell.0, cell.1 - v.me.cell.1);
        let at = Point {
            x: v.feet.0 + (dx - dy) * 16,
            y: v.feet.1 + (dx + dy) * 8,
        };
        on_ground(at).then_some(at)
    }

    /// Level `start` and the levels that share a border with it.
    fn around(&mut self, start: u32) -> Done<Vec<u32>> {
        let links = self.game.links()?;
        let mut levels = vec![start];
        levels.extend(
            links
                .iter()
                .filter(|l| l.from == start && !l.exit)
                .map(|l| l.to),
        );
        Ok(levels)
    }

    /// The way to `goal` through `start` and the goal's level, or else through
    /// every level around: some borders are only passable from outside.
    fn way(
        &mut self,
        from: Cell,
        goal: &Goal,
        around: &[u32],
        shut: &[Cell],
    ) -> Done<Option<(Grid, Vec<Cell>)>> {
        let map = self.look_round(around)?;
        let doors: Vec<Cell> = self.jammed.iter().map(|j| j.door.cell).collect();
        let near: Vec<LevelMap> = map
            .iter()
            .filter(|l| {
                l.id == around[0]
                    || match goal {
                        Goal::Near(c, _) => l.rect.contains(*c),
                        Goal::Inside(r) => l.rect.contains(r.centre()),
                    }
            })
            .cloned()
            .collect();
        for levels in [&near, &map] {
            let mut grid = self.nav.grid(levels, shut);
            doors.iter().for_each(|d| grid.bar(*d, 4));
            if let Some(path) = grid.path(from, goal) {
                return Ok(Some((grid, path)));
            }
        }
        Ok(None)
    }

    /// The map of `levels`; what is in sight of it is remembered.
    fn look_round(&mut self, levels: &[u32]) -> Done<Vec<LevelMap>> {
        let map = self.game.map(levels)?;
        self.nav.learn(&map);
        let rooms = map.iter().flat_map(|l| &l.rooms);
        let shown = rooms.filter(|r| r.grid.is_some());
        self.sighted.extend(shown.map(|r| (r.level, r.rect)));
        Ok(map)
    }

    /// Walks until `goal` is met or the character has left the levels around.
    fn walk(&mut self, goal: Goal) -> Done<()> {
        self.walk_until(goal, |_| false)
    }

    fn walk_until(&mut self, goal: Goal, mut enough: impl FnMut(&View) -> bool) -> Done<()> {
        let start = self.view()?.me.level;
        let around = self.around(start)?;
        let mut shut: Vec<Cell> = Vec::new();
        let mut stuck = 0;
        let mut progress = Progress {
            ground: BTreeSet::new(),
            rooms: 0,
            left: usize::MAX,
            since: self.ticks,
        };
        loop {
            let v = self.view()?;
            if goal.met(v.me.cell) || !around.contains(&v.me.level) || enough(&v) {
                return Ok(());
            }
            if self.stands(&v) {
                return self.no_way_on(&v, &goal, &shut);
            }
            let Some((grid, mut path)) = self.way(v.me.cell, &goal, &around, &shut)? else {
                if !shut.is_empty() {
                    if stuck > 12 {
                        return stop(Why::Blocked, self.blocked(&v, &goal, &shut));
                    }
                    stuck += 1;
                    shut.clear();
                    self.tick(self.part(4))?;
                    continue;
                }
                if !self.jammed.is_empty() {
                    return stop(Why::Blocked, self.blocked(&v, &goal, &shut));
                }
                return stop(
                    Why::NoPath,
                    format!(
                        "no way on the known map from {:?} in {} to {goal:?}",
                        v.me.cell, v.level_name
                    ),
                );
            };
            if !self.gets_on(&mut progress, &v, path.len()) {
                return self.no_way_on(&v, &goal, &shut);
            }
            // The way back over known ground; a chase is shorter.
            if progress.since == self.ticks && path.len() > 2 * SIGHT as usize {
                self.deeds.since = self.ticks;
            }
            let pad = grid.pad_on(&path);
            if let Some((i, _)) = pad {
                path.truncate(i + 1);
            }
            if let Some(door) = self.door_ahead(&v, &grid, &path, stuck > 0) {
                progress.since += self.open_door(&door, &v, &grid)?;
                continue;
            }
            let moved = match pad {
                Some((0, at)) => self.use_pad(at)?,
                _ => self.stride(&v, &grid, &path)?,
            };
            if moved {
                stuck = 0;
                continue;
            }
            if self.wanted.is_some_and(|k| self.covers.contains(&k)) {
                return Ok(());
            }
            stuck += 1;
            let v = self.view()?;
            let foe = |u: &Unit| {
                let active = self.fighting.contains(&u.key);
                let tried = self
                    .unhit
                    .get(&u.key)
                    .is_some_and(|(at, _)| *at == v.me.cell);
                u.hostile && distance(u.cell, v.me.cell) <= 4 && !active && !tried
            };
            if let Some(foe) = nearest(&v, foe) {
                let start = self.ticks;
                match self.fight(foe.key, LEFT) {
                    Ok(Fight::Killed) => {
                        stuck = 0;
                        progress.since = self.ticks;
                    }
                    Ok(Fight::Gone) => progress.since += self.ticks - start,
                    // Behind a door or others: the way may still open.
                    Err(s) if s.why == Why::Blocked => {
                        let at = self.view()?.me.cell;
                        let prev = self.unhit.insert(foe.key, (at, s.detail));
                        if prev.is_none_or(|(p, _)| p != at) {
                            progress.since += self.ticks - start;
                            if self.fighting.is_empty() {
                                self.deeds.since = self.ticks;
                            }
                        }
                    }
                    Err(s) => return Err(s),
                }
                self.ready()?;
                continue;
            }
            if stuck > 12 {
                return self.no_way_on(&v, &goal, &shut);
            }
            shut.extend(path.iter().skip(3).take(1).filter(|c| !goal.met(**c)));
        }
    }

    /// The end of a walk that is stuck; `unhit`: foes no hit landed on.
    fn no_way_on(&self, v: &View, goal: &Goal, shut: &[Cell]) -> Done<()> {
        let here = |k: &UnitKey| unit(v, *k).is_some_and(|u| !u.dead);
        let mut why: Vec<String> = self
            .unhit
            .iter()
            .filter(|(k, (at, _))| here(k) && *at == v.me.cell)
            .map(|(_, (_, s))| s.clone())
            .collect();
        why.push(self.blocked(v, goal, shut));
        stop(Why::Blocked, why.join("; "))
    }

    /// Where the walk stops, and what stands in its way.
    fn blocked(&self, v: &View, goal: &Goal, shut: &[Cell]) -> String {
        let close = |u: &Unit, n: i32| distance(u.cell, v.me.cell) <= n;
        let mut ways: Vec<String> = self.jammed_text().into_iter().collect();
        let known = |u: &Unit| self.jammed.iter().any(|j| j.door.key == u.key);
        let doors = near(v, |u| u.door && u.mode == 0 && close(u, 8) && !known(u));
        let foes = near(v, |u| u.kind == Kind::Monster && close(u, 4));
        let covers = near(v, |u| self.covers.contains(&u.key));
        let over = "no free ground to click, covered by: ";
        for (what, list) in [("closed: ", doors), ("monsters: ", foes), (over, covers)] {
            if list != "none" {
                ways.push(format!("{what}{list}"));
            }
        }
        if ways.is_empty() {
            ways.push(format!("nothing seen (no step past {shut:?})"));
        }
        format!(
            "the character stops at {:?} in {} on the way to {goal:?}; in the way: {}; near: {}",
            v.me.cell,
            v.level_name,
            ways.join("; "),
            near_units(v)
        )
    }

    /// The doors that did not open.
    fn jammed_text(&self) -> Option<String> {
        let doors = self.jammed.iter();
        let list: Vec<String> = doors
            .map(|j| {
                let name = one_line(&j.door.name);
                format!("{name} at {:?} that does not open ({})", j.door.cell, j.why)
            })
            .collect();
        (!list.is_empty()).then(|| list.join(", "))
    }

    /// Whether the walk got somewhere within the last [`PATIENCE`] seconds.
    fn gets_on(&self, p: &mut Progress, v: &View, left: usize) -> bool {
        let (x, y) = v.me.cell;
        let rooms = self.nav.rooms();
        if p.ground.insert((x / 5, y / 5)) || rooms > p.rooms || left < p.left {
            p.since = self.ticks;
        }
        p.rooms = p.rooms.max(rooms);
        p.left = p.left.min(left);
        self.ticks - p.since <= PATIENCE * self.hz
    }

    /// Clicks the teleport pad at `at`; whether it took the character away.
    fn use_pad(&mut self, at: Cell) -> Done<bool> {
        let v = self.view()?;
        let pad = |u: &Unit| u.kind == Kind::Object && distance(u.cell, at) <= 1;
        let Some(pad) = nearest_to(&v, at, pad) else {
            self.tick(self.part(4))?;
            return Ok(false);
        };
        match self.click_unit(pad.key, LEFT) {
            Ok(()) => {}
            Err(s) if matches!(s.why, Why::Blocked | Why::NotFound) => return Ok(false),
            Err(s) => return Err(s),
        }
        let mut last = self.view()?.me.cell;
        if distance(last, v.me.cell) > STEP {
            return Ok(true);
        }
        let gone = self.until(12, |v| {
            let far = distance(v.me.cell, last) > STEP;
            last = v.me.cell;
            far
        })?;
        Ok(gone.is_some())
    }

    /// Ground points that lead along `path`, for when things on the ground
    /// cover the way itself: beside it first, then any whose straight walk
    /// passes its end.
    fn beside(v: &View, grid: &Grid, path: &[Cell]) -> Vec<(Cell, Point)> {
        let me = v.me.cell;
        let Some(&end) = path.last() else {
            return Vec::new();
        };
        let far = distance(me, end);
        let passes = |c: Cell| {
            let n = distance(c, me);
            let step = |p: i32, q: i32| p + (q - p) * far / n;
            n >= far && distance((step(me.0, c.0), step(me.1, c.1)), end) <= 1
        };
        let mut found: Vec<((usize, i32), Cell, Point)> = Vec::new();
        for c in (-10..=10).flat_map(|x| (-10..=10).map(move |y| (me.0 + x, me.1 + y))) {
            if distance(c, me) < 2 || path.contains(&c) || !grid.clear(me, c) {
                continue;
            }
            let Some(at) = Self::ground(v, c) else {
                continue;
            };
            let along = path.iter().rposition(|p| distance(*p, c) <= 2).unwrap_or(0);
            if along > 0 || distance(c, end) < far || passes(c) {
                found.push(((path.len() - along, distance(c, end)), c, at));
            }
        }
        found.sort_by_key(|f| (f.0, f.1));
        apart(found.into_iter().map(|(_, c, at)| (c, at)))
    }

    /// Points in the direction of `path` and beyond its end, over any ground,
    /// for when something covers the way: the game walks as near as it can.
    fn past(&mut self, v: &View, path: &[Cell]) -> Vec<(Cell, Point)> {
        let me = v.me.cell;
        let Some(&end) = path.last() else {
            return Vec::new();
        };
        let (ex, ey) = (end.0 - me.0, end.1 - me.1);
        let found = |tried: &BTreeSet<Cell>| {
            let mut found: Vec<(i32, i32, Cell, Point)> = Vec::new();
            for (x, y) in (-20..=20).flat_map(|x| (-20..=20).map(move |y| (x, y))) {
                let (along, aside) = (x * ex + y * ey, (x * ey - y * ex).abs());
                let c = (me.0 + x, me.1 + y);
                let far = distance(c, me);
                if aside > along || far < distance(end, me).max(6) || tried.contains(&(x, y)) {
                    continue;
                }
                if let Some(at) = Self::ground(v, c) {
                    found.push((aside * 8 / along.max(1), far, c, at));
                }
            }
            found.sort_by_key(|f| (f.0, f.1, f.2));
            found
        };
        let mut points = found(&self.past);
        if points.is_empty() {
            self.past.clear();
            points = found(&self.past);
        }
        apart(points.into_iter().map(|(_, _, c, at)| (c, at)))
    }

    /// One click along `path` and the walk it gives; whether the character moved.
    fn stride(&mut self, v: &View, grid: &Grid, path: &[Cell]) -> Done<bool> {
        let me = v.me.cell;
        let buttons = self.game.elements()?;
        let mut picks: Vec<(Cell, Point)> = path
            .iter()
            .skip(1)
            .take(24)
            .filter_map(|&c| Some((c, Self::ground(v, c)?)))
            .collect();
        picks.reverse();
        let (mut open, tight): (Vec<_>, Vec<_>) =
            picks.into_iter().partition(|(c, _)| grid.clear(me, *c));
        open.extend(tight.into_iter().rev().take(4));
        // A body takes the click too, and is no hover.
        let bodies: Vec<(i32, i32)> = v
            .units
            .iter()
            .filter(|u| u.kind == Kind::Corpse)
            .map(|u| u.at)
            .collect();
        let taken = |at: Point| {
            let body = |b: &(i32, i32)| {
                (b.0 - at.x).abs() <= BODY.0 && (-BODY.1..=BODY.2).contains(&(at.y - b.1))
            };
            bodies.iter().any(body) || buttons.iter().any(|e| e.rect.contains(at))
        };
        open.extend(Self::beside(v, grid, path));
        let near = open.len();
        open.extend(self.past(v, path));
        self.covers.clear();
        for (n, (cell, at)) in open.into_iter().enumerate() {
            let past = n >= near;
            let click_it = self.wanted.is_some_and(|k| self.covers.contains(&k));
            if past && (self.covers.is_empty() || click_it) {
                break;
            }
            if taken(at) {
                continue;
            }
            self.game.input(Input::Move(at))?;
            self.tick(1)?;
            if let Some(over) = self.view()?.hover {
                if !self.covers.contains(&over) {
                    self.covers.push(over);
                }
                continue;
            }
            if busy(self.view()?.me.mode) {
                self.until(4, |v| !busy(v.me.mode))?;
                if self.view()?.hover.is_some() {
                    continue;
                }
            }
            if past {
                self.past.insert((cell.0 - me.0, cell.1 - me.1));
            } else {
                self.covers.clear();
            }
            self.game.input(Input::Press(LEFT, at))?;
            self.game.input(Input::Release(LEFT, at))?;
            let (mut last, mut still, mut retried) = (me, 0, false);
            loop {
                self.tick(1)?;
                let now = self.view()?;
                if !retried && now.me.cell == me && busy(now.me.mode) {
                    retried = true;
                    self.until(4, |v| !busy(v.me.mode))?;
                    if self.view()?.hover.is_none() {
                        self.game.input(Input::Press(LEFT, at))?;
                        self.game.input(Input::Release(LEFT, at))?;
                    }
                    still = 0;
                    continue;
                }
                let end = path.last().is_some_and(|e| distance(*e, now.me.cell) <= 1);
                if now.me.cell != me && end {
                    return Ok(true);
                }
                if now.me.level != v.me.level || distance(now.me.cell, cell) <= 3 {
                    if now.me.cell == me {
                        self.tick(self.part(4))?;
                        return Ok(self.view()?.me.cell != me);
                    }
                    return Ok(true);
                }
                if now.me.cell != last {
                    (last, still) = (now.me.cell, 0);
                } else {
                    still += 1;
                }
                if still > self.part(2) {
                    return Ok(last != me);
                }
            }
        }
        Ok(false)
    }

    /// The closed door on `path`; `stuck`: also one beside it that the map
    /// does not show.
    fn door_ahead(&self, v: &View, grid: &Grid, path: &[Cell], stuck: bool) -> Option<Unit> {
        let closed = |u: &Unit| {
            let known = self.jammed.iter().any(|j| j.door.key == u.key);
            u.door && u.mode == 0 && !known
        };
        let beside = |c: Cell| {
            v.units
                .iter()
                .any(|u| closed(u) && distance(u.cell, c) <= 2)
        };
        let at = path
            .iter()
            .take(8)
            .find(|c| {
                if stuck && beside(**c) {
                    return true;
                }
                let near = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
                near.iter()
                    .any(|(x, y)| grid.at((c.0 + x, c.1 + y)) == nav::DOOR)
            })
            .copied()?;
        nearest_to(v, at, |u| closed(u) && distance(u.cell, at) <= 6)
    }

    /// Clicks a closed door, from another place each time. After
    /// [`DOOR_TRIES`] the rest of the command takes it for a wall. Returns
    /// the ticks fought there.
    fn open_door(&mut self, door: &Unit, v: &View, grid: &Grid) -> Done<u32> {
        let key = door.key;
        let foe = nearest(v, |u| {
            let active = self.fighting.contains(&u.key);
            let tried = self
                .unhit
                .get(&u.key)
                .is_some_and(|(at, _)| *at == v.me.cell);
            u.hostile
                && distance(u.cell, v.me.cell).min(distance(u.cell, door.cell)) <= 3
                && !active
                && !tried
                && !barrier_between(grid, v.me.cell, u.cell)
        });
        let mut fought = 0;
        if let Some(foe) = &foe {
            let start = self.ticks;
            let end = self.fight(foe.key, LEFT);
            fought = self.ticks - start;
            match end {
                // The next foe first: a blow breaks off the use of the door.
                Ok(Fight::Killed) => {
                    self.ready()?;
                    return Ok(fought);
                }
                Err(s) if s.why == Why::Blocked => {
                    let at = self.view()?.me.cell;
                    self.unhit.insert(foe.key, (at, s.detail));
                    self.ready()?;
                }
                Err(s) => return Err(s),
                Ok(Fight::Gone) => self.ready()?,
            }
        }
        let tries = self.door_tries.get(&key).copied().unwrap_or(0) + 1;
        self.door_tries.insert(key, tries);
        if foe.is_some() {
            // Stands where the fight ended.
        } else if tries > 1 {
            self.step_aside(door.cell, grid)?;
        }
        let why = match self.click_unit(key, LEFT) {
            Ok(()) => {
                if self.door_opens(key)? {
                    self.door_tries.remove(&key);
                    return Ok(fought);
                }
                "clicked, it stays closed".to_owned()
            }
            Err(s) if s.why == Why::NotFound => return Ok(fought),
            Err(s) if s.why == Why::Blocked => s.detail,
            Err(s) => return Err(s),
        };
        if tries >= DOOR_TRIES && !self.jammed.iter().any(|j| j.door.key == key) {
            let door = door.clone();
            self.jammed.push(Jammed { door, why });
        }
        Ok(fought)
    }

    /// Waits while the character walks to the clicked door and opens it.
    fn door_opens(&mut self, key: UnitKey) -> Done<bool> {
        let (mut at, mut still, quiet) = (self.view()?.me.cell, 0, self.hz);
        let end = self.until(16, |v| {
            still = if v.me.cell == at { still + 1 } else { 0 };
            at = v.me.cell;
            still > quiet || unit(v, key).is_none_or(|u| u.mode != 0)
        })?;
        Ok(end.is_some_and(|v| unit(&v, key).is_none_or(|u| u.mode != 0)))
    }

    /// Walks to a free place a few cells from `from`.
    fn step_aside(&mut self, from: Cell, grid: &Grid) -> Done<()> {
        let v = self.view()?;
        let me = v.me.cell;
        let around = (-6..=6).flat_map(|x| (-6..=6).map(move |y| (from.0 + x, from.1 + y)));
        let spot = around
            .filter(|&c| (4..=6).contains(&distance(c, from)) && grid.clear(me, c))
            .min_by_key(|&c| (distance(c, me) < 3, distance(c, me), c));
        if let Some(c) = spot {
            self.stride(&v, grid, &[me, c])?;
        }
        Ok(())
    }

    // ---- units ----

    /// Points at `key` until the client hovers it; the point, or what covers it.
    fn point_at(&mut self, key: UnitKey) -> Done<Point> {
        let mut covers = Vec::new();
        let buttons = self.game.elements()?;
        let kind = unit(&self.view()?, key).map(|u| u.kind);
        let (wide, low) = (kind == Some(Kind::Object), kind == Some(Kind::Item));
        let far = (0..7).flat_map(|y| (-3..=3).map(move |x| (x * 20, -y * 18)));
        // An item under others shows only at its edges.
        let edge = (-3..=3).flat_map(|y| (-3..=3).map(move |x| (x * 9, y * 9 - 6)));
        let more = far.filter(|_| wide).chain(edge.filter(|_| low));
        for (dx, dy) in AIM.into_iter().chain(more) {
            let v = self.view()?;
            let Some(u) = unit(&v, key) else {
                return stop(Why::NotFound, "the client no longer shows it");
            };
            let at = Point {
                x: u.at.0 + dx,
                y: u.at.1 + dy,
            };
            if !on_ground(at) || buttons.iter().any(|e| e.rect.contains(at)) {
                continue;
            }
            self.game.input(Input::Move(at))?;
            self.tick(1)?;
            let v = self.view()?;
            match v.hover {
                Some(h) if h == key => return Ok(at),
                Some(h) => {
                    let name = unit(&v, h).map_or("a unit", |u| u.name.as_str());
                    if !covers.iter().any(|c| c == name) {
                        covers.push(name.to_owned());
                    }
                }
                None => {}
            }
        }
        stop(
            Why::Blocked,
            if covers.is_empty() {
                "no point on it takes the pointer".to_owned()
            } else {
                format!("covered by {}", covers.join(", "))
            },
        )
    }

    fn click_unit(&mut self, key: UnitKey, button: PointerButton) -> Done<()> {
        let at = self.point_at(key)?;
        self.game.input(Input::Press(button, at))?;
        self.game.input(Input::Release(button, at))?;
        self.tick(1)
    }

    /// Finds `spec` in the client or on the level's map; `empty`: places of
    /// the map where it is not.
    fn find(&mut self, spec: &Spec, empty: &[Cell]) -> Done<Option<Found>> {
        let v = self.view()?;
        let me = v.me.cell;
        if let Some(u) = nearest(&v, |u| spec.takes(u) && !u.dead) {
            return Ok(Some(Found::Unit(u)));
        }
        let classes = self.game.classes(spec)?;
        let map = self.look_round(&[v.me.level])?;
        Ok(map
            .iter()
            .flat_map(|l| &l.rooms)
            .filter(|r| r.grid.is_none())
            .flat_map(|r| &r.presets)
            .filter(|(t, c, at)| classes.contains(&(*t, *c)) && !empty.contains(at))
            .map(|&(_, _, c)| (distance(c, me), c))
            .min()
            .map(|(_, c)| Found::Placed(c)))
    }

    /// Walks to `spec`, looking through the level when it is not in sight.
    fn approach(&mut self, spec: &Spec, reach: i32) -> Done<Unit> {
        self.approach_for(spec, reach, false)
    }

    /// [`Self::approach`]; `click`: the unit is clicked next, so the walk may
    /// end farther off where only the unit itself is left to click.
    fn approach_for(&mut self, spec: &Spec, reach: i32, click: bool) -> Done<Unit> {
        let mut skipped: Vec<nav::Rect> = Vec::new();
        let mut empty: Vec<Cell> = Vec::new();
        // Where it was last in sight: a detour can lead out of sight of it.
        let mut last: Option<Cell> = None;
        loop {
            match self.find(spec, &empty)? {
                Some(Found::Unit(u)) => {
                    let me = self.view()?.me.cell;
                    if distance(me, u.cell) <= reach {
                        return Ok(u);
                    }
                    let key = u.key;
                    let to = u.cell;
                    last = Some(to);
                    let start = self.ticks;
                    self.wanted = click.then_some(key);
                    self.covers.clear();
                    let walked = self.walk_near(to, reach, |v| {
                        unit(v, key).is_none_or(|u| distance(u.cell, to) > 6)
                    });
                    let covered = self.wanted.take().is_some_and(|k| self.covers.contains(&k));
                    walked?;
                    // Already as near as the map lets it.
                    if self.ticks == start || covered {
                        return Ok(u);
                    }
                }
                Some(Found::Placed(c)) => {
                    let key = spec.clone();
                    self.walk_near(c, reach, |v| v.units.iter().any(|u| key.takes(u)))?;
                    let shown = self.view()?.units.iter().any(|u| spec.takes(u));
                    if !shown && distance(self.view()?.me.cell, c) <= reach + 12 {
                        empty.push(c);
                        if self.find(spec, &empty)?.is_some() {
                            continue;
                        }
                        return stop(
                            Why::NotFound,
                            format!(
                                "the map places {} at {c:?}, the client shows none there",
                                spec.text
                            ),
                        );
                    }
                }
                None => {
                    if let Some(c) = last.take() {
                        match self.walk_near(c, reach, |v| {
                            nearest(v, |u| spec.takes(u) && !u.dead).is_some()
                        }) {
                            Err(s) if !matches!(s.why, Why::NoPath) => return Err(s),
                            _ => continue,
                        }
                    }
                    let again = spec.kind == Some(Kind::Corpse);
                    self.explore(&spec.text, &|u| spec.takes(u), &mut skipped, again)?;
                }
            }
        }
    }

    /// Walks near `to`, a little farther off when nothing closer can be reached.
    fn walk_near(&mut self, to: Cell, reach: i32, enough: impl Fn(&View) -> bool) -> Done<()> {
        let mut last = None;
        for reach in [reach, reach + 4, reach + 9] {
            match self.walk_until(Goal::Near(to, reach), &enough) {
                Err(s) if matches!(s.why, Why::NoPath) => last = Some(s),
                r => return r,
            }
        }
        Err(last.unwrap_or(Stop {
            why: Why::NoPath,
            detail: format!("no way to {to:?}"),
        }))
    }

    /// Walks to the nearest room of this level not seen yet; `again`: not seen
    /// during this command, for what can be in a room known from before.
    fn explore(
        &mut self,
        what: &str,
        takes: &dyn Fn(&Unit) -> bool,
        skipped: &mut Vec<nav::Rect>,
        again: bool,
    ) -> Done<()> {
        let v = self.view()?;
        let map = self.game.map(&[v.me.level])?;
        let next = map
            .iter()
            .flat_map(|l| &l.rooms)
            .filter(|r| {
                r.grid.is_none()
                    && match again {
                        true => !self.sighted.contains(&(r.level, r.rect)),
                        false => !self.nav.knows(r.level, r.rect),
                    }
            })
            .filter(|r| !skipped.contains(&r.rect))
            .map(|r| (distance(r.rect.centre(), v.me.cell), r.rect))
            .min();
        let Some((_, room)) = next else {
            let shut = match self.jammed_text() {
                Some(t) => format!("; not past {t}"),
                None => String::new(),
            };
            return stop(
                Why::NotFound,
                format!(
                    "no {what} in {}{shut}; the client shows: {}",
                    v.level_name,
                    near_units(&v)
                ),
            );
        };
        let goal = Goal::Near(room.centre(), 12);
        skipped.push(room);
        match self.walk_until(goal, |v| v.units.iter().any(|u| takes(u) && !u.dead)) {
            Err(s) if s.why == Why::NoPath => Ok(()),
            Err(s) if s.why == Why::Blocked => {
                self.held_up += 1;
                if self.held_up >= 3 {
                    return Err(s);
                }
                Ok(())
            }
            r => {
                self.held_up = 0;
                r
            }
        }
    }

    // ---- goto ----

    fn goto_unit(&mut self, spec: &Spec) -> Done {
        if let (None, What::Name(_)) = (spec.kind, &spec.what) {
            if let Some(level) = self.game.level_id(&spec.text)? {
                return self.goto_level(level);
            }
        }
        self.ready()?;
        let u = self.approach(spec, REACH)?;
        let me = self.view()?.me.cell;
        let far = distance(me, u.cell);
        if far > REACH {
            return stop(
                Why::NoPath,
                format!(
                    "no way next to {} at {:?}; the character is {far} away at {me:?}",
                    one_line(&u.name),
                    u.cell
                ),
            );
        }
        Ok(json!({"unit": unit_json(&u)}))
    }

    fn goto_named_level(&mut self, name: &str) -> Done {
        match self.game.level_id(name)? {
            Some(l) => self.goto_level(l),
            None => stop(Why::NotFound, format!("no level `{name}`")),
        }
    }

    fn goto_level(&mut self, to: u32) -> Done {
        self.ready()?;
        let links = self.game.links()?;
        let mut shut: Vec<(u32, u32)> = Vec::new();
        let mut why: Option<Stop> = None;
        loop {
            let v = self.view()?;
            let here = v.me.level;
            if here == to {
                return Ok(json!({"level": to, "name": v.level_name}));
            }
            let Some(way) = nav::route(&links, here, to, &shut) else {
                return Err(why.unwrap_or(Stop {
                    why: Why::NoPath,
                    detail: format!("no way from level {here} to level {to} on this act's map"),
                }));
            };
            let next = way[1];
            let exit = links
                .iter()
                .any(|l| l.from == here && l.to == next && l.exit);
            let r = if exit {
                self.take_exit(next)
            } else {
                self.cross_border(here, next)
            };
            match r {
                Ok(()) => {}
                Err(s) if matches!(s.why, Why::NoPath | Why::NotFound) => {
                    shut.push((here, next));
                    why = Some(s);
                }
                Err(s) => return Err(s),
            }
        }
    }

    fn cross_border(&mut self, here: u32, next: u32) -> Done<()> {
        let map = self.game.map(&[here, next])?;
        let rect = |id: u32| map.iter().find(|l| l.id == id).map(|l| l.rect);
        let (Some(a), Some(b)) = (rect(here), rect(next)) else {
            return stop(Why::NotFound, format!("level {next} is not on the map"));
        };
        if !a.touches(&b) {
            return stop(
                Why::NoPath,
                format!("levels {here} and {next} share no border: {a:?} {b:?}"),
            );
        }
        self.walk_until(Goal::Inside(b.shrunk(3)), |v| v.me.level == next)?;
        let v = self.view()?;
        if v.me.level == here {
            return stop(
                Why::Blocked,
                format!(
                    "inside level {next}'s bounds at {:?}, still in {}",
                    v.me.cell, v.level_name
                ),
            );
        }
        Ok(())
    }

    /// Walks to the exit to `next` and clicks it until the level changes.
    fn take_exit(&mut self, next: u32) -> Done<()> {
        let here = self.view()?.me.level;
        let leads = |u: &Unit| u.kind == Kind::Exit && u.leads_to == Some(next);
        let mut tries = 0;
        let mut last = String::from("never clicked");
        let mut skipped = Vec::new();
        while tries < 8 {
            let v = self.view()?;
            if v.me.level != here {
                return Ok(());
            }
            let Some(u) = nearest(&v, leads) else {
                let map = self.game.map(&[here])?;
                let room = map
                    .iter()
                    .flat_map(|l| &l.rooms)
                    .filter(|r| r.exits.contains(&next))
                    .map(|r| (distance(r.rect.centre(), v.me.cell), r.rect.centre()))
                    .min();
                match room {
                    Some((_, c)) => {
                        self.walk_near(c, 4, |v| v.units.iter().any(leads))?;
                        let v = self.view()?;
                        if v.me.level == here && !v.units.iter().any(leads) {
                            return stop(
                                Why::NotFound,
                                format!("the map has the exit to level {next} near {c:?}, the client shows none"),
                            );
                        }
                    }
                    None => {
                        let what = format!("exit to level {next}");
                        self.explore(&what, &leads, &mut skipped, false)?;
                    }
                }
                continue;
            };
            let reach = [9, 6, 4, 3][(tries as usize).min(3)];
            if distance(v.me.cell, u.cell) > reach {
                self.walk_near(u.cell, reach, |_| false)?;
                if self.view()?.me.level != here {
                    return Ok(());
                }
            }
            tries += 1;
            if let Err(s) = self.click_unit(u.key, LEFT) {
                if !matches!(s.why, Why::Blocked | Why::NotFound) {
                    return Err(s);
                }
                last = s.detail;
                continue;
            }
            last = "clicked, the level did not change".into();
            let (mut at, mut still, quiet) = (v.me.cell, 0, self.hz * 3 / 2);
            let entered = self.until(32, |v| {
                still = if v.me.cell == at { still + 1 } else { 0 };
                at = v.me.cell;
                v.me.level != here || still > quiet
            })?;
            if entered.is_some_and(|v| v.me.level != here) {
                self.tick(self.part(4))?;
                return Ok(());
            }
        }
        let v = self.view()?;
        stop(
            Why::Blocked,
            format!(
                "exit to level {next}: {last}; at {:?} in {}",
                v.me.cell, v.level_name
            ),
        )
    }

    // ---- people ----

    fn talk(&mut self, spec: &Spec) -> Done {
        self.ready()?;
        let npc = Spec {
            kind: spec.kind.or(Some(Kind::Npc)),
            ..spec.clone()
        };
        let shown = self.view()?.units.iter().any(|u| npc.takes(u));
        let known = shown || !self.game.classes(&npc)?.is_empty();
        let spec = if known { &npc } else { spec };
        let mut last = String::new();
        for _ in 0..6 {
            let u = self.approach_for(spec, REACH, true)?;
            if u.kind != Kind::Npc {
                return stop(
                    Why::NotOffered,
                    format!("{} is a {}, not someone to talk to", u.name, u.kind.name()),
                );
            }
            let sent = self.game.sent(INTERACT_MESSAGE)?;
            if let Err(s) = self.click_unit(u.key, LEFT) {
                if !matches!(s.why, Why::Blocked | Why::NotFound) {
                    return Err(s);
                }
                last = s.detail;
                self.tick(self.part(2))?;
                continue;
            }
            let guid = u.key.guid;
            if self
                .until(16, |v| v.npc == Some(guid) || v.dialog)?
                .is_some()
            {
                let v = self.hear()?;
                return Ok(json!({"npc": u.name, "menu": v.menu}));
            }
            last = match self.game.sent(INTERACT_MESSAGE)? > sent {
                true => "clicked, the client asked to talk, no menu opened".into(),
                false => "clicked, no menu opened: the client did not ask to talk".into(),
            };
        }
        stop(Why::Refused, format!("{}: {last}", spec.text))
    }

    /// Reads speech to its end; the menu that is left.
    fn hear(&mut self) -> Done<View> {
        self.tick(self.part(4))?;
        for _ in 0..80 {
            let v = self.view()?;
            if !v.dialog {
                return Ok(v);
            }
            self.key(KEY_CLEAR)?;
            self.tick(self.part(15))?;
        }
        stop(Why::Blocked, "the speech does not end")
    }

    fn choose(&mut self, text: &str) -> Done {
        let v = self.view()?;
        if v.menu.is_empty() {
            return stop(Why::NotOffered, "no menu is open; talk to someone first");
        }
        let want = fold(text);
        let row = v
            .menu
            .iter()
            .position(|r| fold(r) == want)
            .or_else(|| v.menu.iter().position(|r| fold(r).contains(&want)));
        let Some(row) = row else {
            return stop(
                Why::NotOffered,
                format!("no `{text}`; the menu has: {}", v.menu.join(", ")),
            );
        };
        let id = format!("npc.{}({row})", if v.topics { "topic" } else { "menu" });
        self.element(LEFT, &id)?;
        let screen = Shown::of(&v);
        let before = (v.menu.clone(), v.shop, v.topics);
        let after = self.until(16, |v| {
            !v.waiting && (v.dialog || (v.menu.clone(), v.shop, v.topics) != before)
        })?;
        if after.is_none() {
            return stop(
                Why::Refused,
                format!("`{}` was clicked, nothing changed", v.menu[row]),
            );
        }
        let v = self.hear()?;
        let opened = screen.opened(&v);
        Ok(json!({"chose": text, "menu": v.menu, "shop": v.shop, "opened": opened}))
    }

    // ---- fighting ----

    /// Holds the attack on `key` until it dies or is out of sight.
    fn fight(&mut self, key: UnitKey, button: PointerButton) -> Done<Fight> {
        self.fighting.push(key);
        let res = self.fight_target(key, button);
        self.fighting.pop();
        res
    }

    fn fight_target(&mut self, key: UnitKey, button: PointerButton) -> Done<Fight> {
        let mut idle_rounds = 0;
        let mut last = String::new();
        loop {
            let v = self.view()?;
            let Some(u) = unit(&v, key) else {
                return Ok(Fight::Gone);
            };
            if u.dead {
                return Ok(Fight::Killed);
            }
            if self.stands(&v) && idle_rounds <= 8 {
                return stop(
                    Why::Blocked,
                    format!(
                        "{} at {:?} is no nearer to death after {STANDS} s, seen from {:?}",
                        u.name, u.cell, v.me.cell
                    ),
                );
            }
            if idle_rounds > 8 {
                return stop(
                    Why::Blocked,
                    format!(
                        "no hit lands on {} at {:?} from {:?}: {last}",
                        u.name, u.cell, v.me.cell
                    ),
                );
            }
            let (life, far) = (u.life, distance(u.cell, v.me.cell));
            if far > SIGHT || idle_rounds > 1 && far > 3 {
                let to = u.cell;
                self.walk_near(to, 3, |v| {
                    unit(v, key).is_none_or(|u| distance(u.cell, to) > 4)
                })?;
            }
            let at = match self.point_at(key) {
                Ok(at) => at,
                Err(s) if s.why == Why::NotFound => continue,
                Err(s) if s.why == Why::Blocked => {
                    let v = self.view()?;
                    let other = v
                        .hover
                        .and_then(|h| unit(&v, h))
                        .filter(|u| u.hostile && !u.dead)
                        .map(|u| u.key);
                    last = s.detail;
                    idle_rounds += 1;
                    if let Some(o) = other {
                        self.swing(o, button, None)?;
                    } else {
                        self.tick(self.part(6))?;
                    }
                    continue;
                }
                Err(s) => return Err(s),
            };
            let hurt = self.swing(key, button, Some(at))?;
            let v = self.view()?;
            if hurt || unit(&v, key).is_none_or(|u| u.dead || u.life != life) {
                idle_rounds = 0;
            } else {
                idle_rounds += 1;
                last = "attacked, its life did not change".into();
            }
        }
    }

    /// One held attack of at most two seconds; whether the target lost life.
    fn swing(&mut self, key: UnitKey, button: PointerButton, at: Option<Point>) -> Done<bool> {
        let at = match at {
            Some(at) => at,
            None => match self.point_at(key) {
                Ok(at) => at,
                Err(s) if matches!(s.why, Why::Blocked | Why::NotFound) => return Ok(false),
                Err(s) => return Err(s),
            },
        };
        let life = |v: &View| unit(v, key).map(|u| u.life);
        let start = life(&self.view()?);
        self.game.input(Input::Press(button, at))?;
        self.held = Some((button, at));
        let mut last_hit = start;
        for turn in 0..8 {
            let now = self.until(1, |v| unit(v, key).is_none_or(|u| u.dead))?;
            if now.is_some() {
                self.let_go()?;
                return Ok(true);
            }
            let l = life(&self.view()?);
            if turn >= 4 && l == last_hit {
                break;
            }
            last_hit = l;
        }
        self.let_go()?;
        Ok(life(&self.view()?) != start)
    }

    fn attack(&mut self, spec: &Spec, skill: Option<&str>) -> Done {
        self.ready()?;
        let button = self.pick_skill(skill)?;
        let u = self.approach(spec, SIGHT - 2)?;
        if !u.hostile {
            return stop(Why::NotOffered, format!("{} is not hostile", u.name));
        }
        loop {
            match self.fight(u.key, button)? {
                Fight::Killed => return Ok(json!({"killed": unit_json(&u)})),
                Fight::Gone => {
                    let v = self.view()?;
                    let to = u.cell;
                    if distance(v.me.cell, to) <= 8 {
                        return stop(
                            Why::NotFound,
                            format!("{} left the client's sight alive", u.name),
                        );
                    }
                    let start = self.ticks;
                    self.walk_near(to, 4, |v| unit(v, u.key).is_some())?;
                    if self.ticks == start {
                        return stop(
                            Why::NotFound,
                            format!("{} is out of sight, no way nearer to {to:?}", u.name),
                        );
                    }
                }
            }
        }
    }

    fn clear(&mut self, radius: i32, skill: Option<&str>) -> Done {
        self.ready()?;
        let button = self.pick_skill(skill)?;
        let home = self.view()?.me.cell;
        let mut killed = Vec::new();
        let mut left: BTreeMap<UnitKey, String> = BTreeMap::new();
        let mut gone: BTreeMap<UnitKey, String> = BTreeMap::new();
        loop {
            let v = self.view()?;
            let foe = nearest(&v, |u| {
                u.hostile && distance(u.cell, home) <= radius && !left.contains_key(&u.key)
            });
            let Some(foe) = foe else {
                let alive = |k: &UnitKey| unit(&v, *k).is_some_and(|u| !u.dead);
                left.retain(|k, _| alive(k));
                if left.is_empty() && gone.is_empty() {
                    return Ok(json!({"killed": killed, "left": 0}));
                }
                let mut detail = format!("killed {}", plural(&killed));
                let mut add = |what: &str, names: &BTreeMap<UnitKey, String>| {
                    if !names.is_empty() {
                        let list: Vec<&str> = names.values().map(String::as_str).collect();
                        detail += &format!("; {} {what}: {}", list.len(), list.join("; "));
                    }
                };
                add("still alive", &left);
                add("left the client's sight without dying", &gone);
                let why = match left.is_empty() {
                    true => Why::NotFound,
                    false => Why::Blocked,
                };
                return stop(why, detail);
            };
            gone.remove(&foe.key);
            match self.fight(foe.key, button) {
                Ok(Fight::Killed) => killed.push(foe.name),
                Ok(Fight::Gone) => {
                    gone.insert(foe.key, one_line(&foe.name));
                }
                Err(s) if matches!(s.why, Why::Blocked | Why::NoPath) => {
                    left.insert(foe.key, format!("{}: {}", one_line(&foe.name), s.detail));
                    // The next foe gets its own time.
                    self.deeds.since = self.ticks;
                }
                Err(s) => return Err(s),
            }
        }
    }

    /// Puts `skill` on a mouse button; the button that uses it.
    fn pick_skill(&mut self, skill: Option<&str>) -> Done<PointerButton> {
        let Some(name) = skill else { return Ok(LEFT) };
        let Some(id) = self.game.skill_id(name)? else {
            return stop(Why::NotFound, format!("no skill `{name}`"));
        };
        let v = self.view()?;
        for (hand, button) in [(0, LEFT), (1, RIGHT)] {
            if v.hands[hand] == Some(id) {
                return Ok(button);
            }
        }
        if !v.skills.contains(&id) {
            return stop(
                Why::NotOffered,
                format!("the character does not have `{name}`"),
            );
        }
        for (hand, button) in [(0, LEFT), (1, RIGHT)] {
            if self.set_hand(name, id, hand)? {
                return Ok(button);
            }
        }
        stop(
            Why::NotOffered,
            format!("the skill menus do not list `{name}`"),
        )
    }

    /// Picks the skill from the menu of a mouse button; false when the menu
    /// does not list it.
    fn set_hand(&mut self, name: &str, id: u16, hand: usize) -> Done<bool> {
        let id_on = ["hud.skill_left", "hud.skill_right"][hand];
        self.element(LEFT, id_on)?;
        self.until(4, |v| v.open.contains(&panel::SKILL_SELECT))?;
        let row = format!("skill_select.skill({id})");
        if !self.game.elements()?.iter().any(|e| e.id == row) {
            self.element(LEFT, id_on)?;
            self.clear_screen()?;
            return Ok(false);
        }
        self.element(LEFT, &row)?;
        if self.until(8, |v| v.hands[hand] == Some(id))?.is_some() {
            self.clear_screen()?;
            return Ok(true);
        }
        stop(
            Why::Refused,
            format!("`{name}` was picked, the button kept its skill"),
        )
    }

    fn assign(&mut self, name: &str, hand: usize) -> Done {
        let Some(id) = self.game.skill_id(name)? else {
            return stop(Why::NotFound, format!("no skill `{name}`"));
        };
        self.clear_screen()?;
        let v = self.view()?;
        let side = ["left", "right"][hand];
        let there = v.hands[hand] == Some(id);
        if !there && !v.skills.contains(&id) {
            return stop(
                Why::NotOffered,
                format!("the character does not have `{name}`"),
            );
        }
        if !there && !self.set_hand(name, id, hand)? {
            return stop(
                Why::NotOffered,
                format!("the {side} button's menu does not list `{name}`"),
            );
        }
        Ok(json!({"skill": name, "button": side, "already": there}))
    }

    /// How many messages with one of `ids` the client sent.
    fn sent_of(&mut self, ids: &[u8]) -> Done<u32> {
        let mut n = 0;
        for id in ids {
            n += self.game.sent(*id)?;
        }
        Ok(n)
    }

    fn cast(&mut self, skill: &str, at: Option<&Spec>) -> Done {
        self.ready()?;
        let button = self.pick_skill(Some(skill))?;
        let target = match at {
            Some(spec) => Some(self.approach(spec, SIGHT - 2)?),
            None => None,
        };
        if acts(self.view()?.me.mode) {
            self.until(8, |v| !acts(v.me.mode))?;
        }
        let before = self.view()?;
        let at = match &target {
            Some(u) => self.point_at(u.key)?,
            None => {
                let me = before.me.cell;
                Self::ground(&before, (me.0 + 3, me.1 + 3))
                    .ok_or("the ground point is off screen".to_owned())?
            }
        };
        self.game.input(Input::Move(at))?;
        self.tick(1)?;
        let sent = self.sent_of(&SKILL_MESSAGES)?;
        self.game.input(Input::Press(button, at))?;
        self.held = Some((button, at));
        // A skill on a unit may walk up to it first.
        let parts = if target.is_some() { 16 } else { 6 };
        let mut cast = false;
        for _ in 0..self.hz * parts / 4 {
            self.tick(1)?;
            cast = acts(self.view()?.me.mode) && self.sent_of(&SKILL_MESSAGES)? > sent;
            if cast {
                break;
            }
        }
        self.let_go()?;
        if !cast {
            let me = self.view()?.me;
            let how = match self.sent_of(&SKILL_MESSAGES)? > sent {
                true => "the client sent it, the character did not start it",
                false => "the client did not send it",
            };
            return stop(
                Why::Refused,
                format!("`{skill}`: {how} (mode {}, mana {})", me.mode, me.mana.0),
            );
        }
        self.until(8, |v| matches!(v.me.mode, 1 | 5))?;
        Ok(json!({"skill": skill, "target": target.as_ref().map(unit_json)}))
    }

    // ---- items ----

    fn held_item(&mut self, spec: &Spec, places: &[Place]) -> Done<Item> {
        let items = self.game.items()?;
        for place in places {
            if let Some(i) = items
                .iter()
                .find(|i| i.place == *place && spec.takes_item(i))
            {
                return Ok(i.clone());
            }
        }
        let have: Vec<String> = items
            .iter()
            .filter(|i| places.contains(&i.place))
            .map(item_text)
            .collect();
        stop(
            Why::NotFound,
            format!("no {}; there is: {}", spec.text, plural(&have)),
        )
    }

    fn open_panel(&mut self, state: u8, key: u32) -> Done<()> {
        if self.view()?.open.contains(&state) {
            return Ok(());
        }
        self.clear_screen()?;
        self.key(key)?;
        if self.until(4, |v| v.open.contains(&state))?.is_none() {
            return stop(Why::Refused, format!("panel {state} did not open"));
        }
        Ok(())
    }

    fn pickup(&mut self, spec: &Spec) -> Done {
        self.ready()?;
        let mut took = Vec::new();
        let mut left: Vec<Stop> = Vec::new();
        let mut passed: Vec<UnitKey> = Vec::new();
        loop {
            let v = self.view()?;
            let next = nearest(&v, |u| {
                u.kind == Kind::Item && spec.takes(u) && !passed.contains(&u.key)
            });
            let Some(u) = next else {
                let texts: Vec<String> = left.iter().map(|s| s.detail.clone()).collect();
                return match left.pop() {
                    Some(s) if took.is_empty() && left.is_empty() => Err(s),
                    Some(s) => stop(
                        s.why,
                        format!("took {}; not: {}", plural(&took), texts.join("; ")),
                    ),
                    None if spec.what == What::Any => Ok(json!({"took": took})),
                    None => {
                        let there: Vec<String> = v
                            .units
                            .iter()
                            .filter(|u| u.kind == Kind::Item)
                            .map(|u| u.name.clone())
                            .collect();
                        stop(
                            Why::NotFound,
                            format!(
                                "no {} on the ground; there is: {}",
                                spec.text,
                                plural(&there)
                            ),
                        )
                    }
                };
            };
            match self.take(&u) {
                Ok(()) => took.push(u.name.clone()),
                Err(s) if matches!(s.why, Why::Blocked | Why::Refused | Why::NoPath) => {
                    left.push(s)
                }
                Err(s) => return Err(s),
            }
            passed.push(u.key);
            if spec.what != What::Any && !took.is_empty() {
                return Ok(json!({"took": took}));
            }
        }
    }

    fn holdings(&mut self) -> Done<Held> {
        let gold = self.view()?.me.gold;
        let items = self.game.items()?;
        let own = items.iter().filter(|i| i.place != Place::Store);
        Ok(Held {
            items: own.map(|i| (i.guid, (i.code.clone(), i.count))).collect(),
            gold,
        })
    }

    /// Waits up to two seconds until `got` holds for what the character has.
    fn arrives(&mut self, got: impl Fn(&Held) -> bool) -> Done<bool> {
        for _ in 0..self.hz * 2 {
            if got(&self.holdings()?) {
                return Ok(true);
            }
            self.tick(1)?;
        }
        Ok(got(&self.holdings()?))
    }

    fn take(&mut self, u: &Unit) -> Done<()> {
        let mut last = String::new();
        let before = self.holdings()?;
        let sent = self.game.sent(PICKUP_MESSAGE)?;
        for _ in 0..3 {
            self.walk_near(u.cell, 4, |v| unit(v, u.key).is_none())?;
            match self.click_unit(u.key, LEFT) {
                Ok(()) => {}
                Err(s) if s.why == Why::NotFound => return self.taken(u, &before, sent),
                Err(s) if s.why == Why::Blocked => {
                    last = s.detail;
                    // It may still be falling.
                    self.tick(self.part(2))?;
                    continue;
                }
                Err(s) => return Err(s),
            }
            let key = u.key;
            if self.until(8, |v| unit(v, key).is_none())?.is_some() {
                return self.taken(u, &before, sent);
            }
            last = match self.game.sent(PICKUP_MESSAGE)? > sent {
                true => "clicked, it stays on the ground (is the inventory full?)".into(),
                false => "clicked, it stays on the ground: the client did not ask for it".into(),
            };
        }
        stop(Why::Refused, format!("{}: {last}", u.name))
    }

    /// Whether `u`, gone from the ground, came to the character.
    fn taken(&mut self, u: &Unit, before: &Held, sent: u32) -> Done<()> {
        let guid = u.key.guid;
        let got = |now: &Held| match u.code == GOLD {
            true => now.gold > before.gold,
            false => now.items.contains_key(&guid) || now.stacked(before, &u.code),
        };
        if self.arrives(got)? {
            return Ok(());
        }
        let name = one_line(&u.name);
        if self.game.sent(PICKUP_MESSAGE)? == sent {
            return stop(
                Why::NotFound,
                format!("{name} is gone from the client's sight, the client did not ask for it"),
            );
        }
        stop(
            Why::Lost,
            format!(
                "{name} is gone from the ground after the client asked for it, and is not in the \
                 inventory, the belt, on the cursor or in the gold"
            ),
        )
    }

    fn cursor(&mut self) -> Done<Option<Item>> {
        Ok(self
            .game
            .items()?
            .into_iter()
            .find(|i| i.place == Place::Cursor))
    }

    /// Ticks until the cursor item is no longer `was`; whether it changed.
    fn cursor_changes(&mut self, was: Option<u32>) -> Done<bool> {
        for _ in 0..self.hz {
            self.tick(1)?;
            if self.cursor()?.map(|i| i.guid) != was {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Where a click takes `item`: its cell, body box or belt box.
    fn grip(&mut self, item: &Item) -> Done<Option<Point>> {
        let id = match item.place {
            Place::Worn => format!("inventory.equip({})", item.slot),
            Place::Belt => format!("belt.slot({})", item.slot),
            _ => return self.item_point(item.guid),
        };
        let els = self.game.elements()?;
        Ok(els.iter().find(|e| e.id == id).map(|e| e.at))
    }

    /// Opens the inventory unless the cube or the stash shows it.
    fn show_inventory(&mut self) -> Done<()> {
        let els = self.game.elements()?;
        if els.iter().any(|e| e.id.starts_with("inventory.slot(")) {
            return Ok(());
        }
        self.open_panel(panel::INVENTORY, KEY_INVENTORY)
    }

    fn unequip(&mut self, off: &Off) -> Done {
        let spec = match off {
            Off::Item(spec) => spec.clone(),
            Off::Slot(s) => {
                let items = self.game.items()?;
                let on = |i: &&Item| i.place == Place::Worn && i.slot == u16::from(*s);
                match items.iter().find(on) {
                    Some(i) => Spec::parse(&format!("#{}", i.guid))?,
                    None => return stop(Why::NotFound, "nothing is worn there"),
                }
            }
        };
        let item = self.held_item(&spec, &[Place::Worn])?;
        self.show_inventory()?;
        self.lift(&item)?;
        self.put_in_grid(&item, "inventory", Place::Pack)?;
        self.clear_screen()?;
        Ok(json!({"unequipped": item.name}))
    }

    fn drop_item(&mut self, spec: &Spec) -> Done {
        let places = [Place::Cursor, Place::Pack, Place::Belt, Place::Worn];
        let item = self.held_item(spec, &places)?;
        if item.place != Place::Cursor {
            self.show_inventory()?;
            self.lift(&item)?;
        }
        self.clear_screen()?;
        let sent = self.game.sent(DROP_MESSAGE)?;
        let on_ground = |v: &View| {
            v.units
                .iter()
                .any(|u| u.kind == Kind::Item && u.key.guid == item.guid)
        };
        if self.cursor()?.is_some() {
            let v = self.view()?;
            let buttons = self.game.elements()?;
            let me = v.me.cell;
            let near = [(2, 2), (3, 0), (0, 3), (-2, -2), (4, 4)];
            let spots = near.map(|(x, y)| Self::ground(&v, (me.0 + x, me.1 + y)));
            let free = |p: &Point| !buttons.iter().any(|e| e.rect.contains(*p));
            let Some(at) = spots.into_iter().flatten().find(free) else {
                return stop(Why::Blocked, "no free ground on screen to click");
            };
            self.click(LEFT, at)?;
        }
        if self.until(8, on_ground)?.is_some() {
            return Ok(json!({"dropped": item.name}));
        }
        let asked = self.game.sent(DROP_MESSAGE)? > sent;
        let have = self.game.items()?.into_iter().find(|i| i.guid == item.guid);
        match have {
            None => stop(
                Why::Lost,
                format!("{} left the character and is not on the ground", item.name),
            ),
            Some(i) => stop(
                Why::Refused,
                format!(
                    "{} was not dropped, it is {}: the client {}",
                    item.name,
                    match i.place {
                        Place::Cursor => "on the cursor",
                        _ => "back in its place",
                    },
                    if asked {
                        "asked for it"
                    } else {
                        "did not ask for it"
                    }
                ),
            ),
        }
    }

    /// Takes the items back from the character's body on this level.
    fn corpse(&mut self) -> Done {
        self.ready()?;
        let level = self.view()?.me.level;
        let spec = Spec {
            kind: Some(Kind::Corpse),
            what: What::Any,
            text: "corpse".into(),
        };
        let before = self.holdings()?;
        let sent = self.game.sent(PICKUP_MESSAGE)?;
        let mut last = String::new();
        let fell = self.fell.filter(|f| f.0 == level);
        if let Some((_, at)) = fell {
            match self.walk_near(at, 4, |v| v.units.iter().any(|u| spec.takes(u))) {
                Err(s) if s.why != Why::NoPath => return Err(s),
                _ => {}
            }
        }
        let mut body: Option<Unit> = None;
        let mut clicks = 0;
        while clicks < 3 {
            // A click of the walk, or a late answer, may take it as well.
            if let Some(b) = &body {
                let v = self.view()?;
                if unit(&v, b.key).is_none() {
                    let all = b.wears > 0 && self.holdings()?.gained(&before) >= b.wears as usize;
                    if all || distance(v.me.cell, b.cell) <= 4 {
                        return self.body_taken(&before, b);
                    }
                    let (key, to) = (b.key, b.cell);
                    self.walk_near(to, 4, |v| unit(v, key).is_some())?;
                    if unit(&self.view()?, key).is_none() {
                        return self.body_taken(&before, b);
                    }
                }
            }
            // Any distance will do: it is in sight then.
            let u = match self.approach(&spec, i32::MAX) {
                Ok(u) => u,
                Err(s)
                    if s.why == Why::NotFound
                        && body.is_none()
                        && (self.holdings()?.gained(&before) > 0
                            || self.game.sent(PICKUP_MESSAGE)? > sent) =>
                {
                    *self.fell = None;
                    self.tick(self.part(4))?;
                    let back = self.game.items()?;
                    let new: Vec<&str> = back
                        .iter()
                        .filter(|i| i.place != Place::Store && !before.items.contains_key(&i.guid))
                        .map(|i| i.code.as_str())
                        .collect();
                    return Ok(json!({"back": new, "wore": new.len()}));
                }
                Err(s) => return Err(s),
            };
            body = Some(u.clone());
            self.walk_near(u.cell, 4, |v| unit(v, u.key).is_none())?;
            let v = self.view()?;
            let Some(u) = unit(&v, u.key) else { continue };
            clicks += 1;
            let buttons = self.game.elements()?;
            let at = Point {
                x: u.at.0,
                y: u.at.1 - 8,
            };
            if !on_ground(at) || buttons.iter().any(|e| e.rect.contains(at)) {
                last = "it is not on a free place of the screen".into();
                self.tick(self.part(2))?;
                continue;
            }
            self.click(LEFT, at)?;
            if self.until(12, |v| unit(v, u.key).is_none())?.is_some() {
                return self.body_taken(&before, u);
            }
            last = match self.game.sent(PICKUP_MESSAGE)? > sent {
                true => "clicked, the client asked for it, it stays (is the inventory full?)",
                false => "clicked, it stays: the client did not ask for it",
            }
            .into();
        }
        stop(Why::Refused, format!("corpse: {last}"))
    }

    /// The end of [`Self::corpse`] once the body `u` is gone.
    fn body_taken(&mut self, before: &Held, u: &Unit) -> Done {
        *self.fell = None;
        let whole = self.arrives(|now| now.gained(before) >= u.wears as usize)?;
        self.tick(self.part(4))?;
        let back = self.game.items()?;
        let new = back.iter().filter(|i| i.place != Place::Store);
        let new: Vec<&str> = new
            .filter(|i| !before.items.contains_key(&i.guid))
            .map(|i| i.code.as_str())
            .collect();
        if !whole {
            return stop(
                Why::Lost,
                format!(
                    "the corpse is gone, only {} of its {} items came back: {}",
                    new.len(),
                    u.wears,
                    new.join(", ")
                ),
            );
        }
        Ok(json!({"back": new, "wore": u.wears}))
    }

    /// Takes `item` on the cursor.
    fn lift(&mut self, item: &Item) -> Done<()> {
        if item.place == Place::Cursor {
            return Ok(());
        }
        if let Some(held) = self.cursor()? {
            return stop(
                Why::Refused,
                format!("the cursor holds {}, `put` it away first", item_text(&held)),
            );
        }
        // The cube hides its cells for a moment after it was used.
        let mut at = self.grip(item)?;
        for _ in 0..self.hz * 3 {
            if at.is_some() || !matches!(item.place, Place::Cube) {
                break;
            }
            self.tick(1)?;
            at = self.grip(item)?;
        }
        let Some(at) = at else {
            return stop(
                Why::NotOffered,
                format!("{} is not in an open window", item.name),
            );
        };
        let asked = self.sent_of(&LIFT_MESSAGES)?;
        self.click(LEFT, at)?;
        if !self.cursor_changes(None)? {
            let v = self.view()?;
            let whose = match self.sent_of(&LIFT_MESSAGES)? > asked {
                true => "the client asked for it, the server gave none",
                false => "the client did not ask for it",
            };
            return stop(
                Why::Refused,
                format!(
                    "{} was not lifted: {whose}; open: {}",
                    item.name,
                    plural(&panel::names(&v.open))
                ),
            );
        }
        Ok(())
    }

    fn equip(&mut self, spec: &Spec, slot: Option<u8>) -> Done {
        let item = self.held_item(spec, &[Place::Cursor, Place::Pack])?;
        self.open_panel(panel::INVENTORY, KEY_INVENTORY)?;
        self.lift(&item)?;
        let slots = slot.map_or_else(|| vec![1, 3, 4, 5, 8, 9, 10, 2, 6, 7], |s| vec![s]);
        let mut worn = None;
        let sent = self.sent_of(&WEAR_MESSAGES)?;
        for s in slots {
            let id = format!("inventory.equip({s})");
            if !self.game.elements()?.iter().any(|e| e.id == id) {
                continue;
            }
            self.element(LEFT, &id)?;
            for _ in 0..self.part(2) {
                let on = |i: &Item| i.guid == item.guid && i.place == Place::Worn;
                if self.game.items()?.iter().any(on) {
                    worn = Some(s);
                    break;
                }
                self.tick(1)?;
            }
            if worn.is_some() {
                break;
            }
        }
        self.tick(self.part(4))?;
        let asked = self.sent_of(&WEAR_MESSAGES)? > sent;
        let kept = self.game.items()?.iter().any(|i| i.guid == item.guid);
        let left = self.put_away("inventory", Place::Pack)?;
        self.clear_screen()?;
        if worn.is_none() && !kept {
            return stop(
                Why::Lost,
                format!("{} left the cursor and is not worn", item.name),
            );
        }
        match (worn, left) {
            (Some(s), None) => Ok(json!({"equipped": item.name, "slot": s})),
            (Some(_), Some(old)) => stop(
                Why::Refused,
                format!("{} is worn, {old} stays on the cursor: no room", item.name),
            ),
            (None, left) => stop(
                Why::Refused,
                format!(
                    "no body slot took {}: {}{}",
                    item_text(&item),
                    match asked {
                        true => "the client asked for it, the server did not wear it",
                        false => "the client did not ask for it, check its requirements",
                    },
                    left.map_or("", |_| "; it stays on the cursor: no room")
                ),
            ),
        }
    }

    fn item_point(&mut self, guid: u32) -> Done<Option<Point>> {
        Ok(self
            .game
            .items()?
            .iter()
            .find(|i| i.guid == guid)
            .and_then(|i| i.at))
    }

    /// Puts the cursor item into free cells of the open `window`, whose
    /// items are at `place`; its name when it stays. An item dropped on the
    /// cube goes into the cube, so taken cells are never clicked.
    fn put_away(&mut self, window: &str, place: Place) -> Done<Option<String>> {
        let Some(item) = self.cursor()? else {
            return Ok(None);
        };
        for at in self.free_spots(window, place, item.size)? {
            self.click(LEFT, at)?;
            self.tick(self.part(6))?;
            if self.cursor()?.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(item.name))
    }

    /// Where a click drops an item of `size` into free cells of `window`:
    /// the middle of the cells it takes.
    fn free_spots(&mut self, window: &str, place: Place, size: (i32, i32)) -> Done<Vec<Point>> {
        let prefix = format!("{window}.slot(");
        let cell = |id: &str| {
            let (x, y) = id
                .strip_prefix(&prefix)?
                .strip_suffix(')')?
                .split_once(',')?;
            Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?))
        };
        let els = self.game.elements()?;
        let mut free: BTreeMap<Cell, Point> = els
            .iter()
            .filter_map(|e| Some((cell(&e.id)?, e.at)))
            .collect();
        for i in self.game.items()?.iter().filter(|i| i.place == place) {
            free.retain(|c, _| {
                let (x, y) = (c.0 - i.cell.0, c.1 - i.cell.1);
                !((0..i.size.0.max(1)).contains(&x) && (0..i.size.1.max(1)).contains(&y))
            });
        }
        let (w, h) = (size.0.max(1), size.1.max(1));
        let spot = |(&(x, y), first): (&Cell, &Point)| {
            let mut covered = (0..w).flat_map(|dx| (0..h).map(move |dy| (x + dx, y + dy)));
            let fits = covered.all(|c| free.contains_key(&c));
            let last = free.get(&(x + w - 1, y + h - 1)).filter(|_| fits)?;
            Some(Point {
                x: (first.x + last.x) / 2,
                y: (first.y + last.y) / 2,
            })
        };
        Ok(free.iter().filter_map(spot).collect())
    }

    fn put(&mut self, spec: &Spec, into: &Into) -> Done {
        match into {
            Into::Item(target) => self.put_into_item(spec, target),
            Into::Inventory => {
                let item = self.held_item(spec, &[Place::Cursor, Place::Cube, Place::Stash])?;
                self.show_inventory()?;
                self.lift(&item)?;
                self.put_in_grid(&item, "inventory", Place::Pack)
            }
            Into::Window => {
                let v = self.view()?;
                if v.open.contains(&panel::SOCKET) {
                    return self.put_in_slot(spec, v.slot);
                }
                for (state, window, place) in [
                    (panel::CUBE, "cube", Place::Cube),
                    (panel::STASH, "stash", Place::Stash),
                ] {
                    if v.open.contains(&state) {
                        let item = self.held_item(spec, &[Place::Cursor, Place::Pack])?;
                        self.lift(&item)?;
                        return self.put_in_grid(&item, window, place);
                    }
                }
                stop(
                    Why::NotOffered,
                    format!(
                        "no window that takes an item is open (item window, cube, stash); open: {}",
                        plural(&panel::names(&v.open))
                    ),
                )
            }
        }
    }

    fn put_in_grid(&mut self, item: &Item, window: &str, place: Place) -> Done {
        if self.put_away(window, place)?.is_some() {
            return stop(
                Why::Refused,
                format!("no room in the {window}: {} stays on the cursor", item.name),
            );
        }
        let items = self.game.items()?;
        if !items
            .iter()
            .any(|i| i.guid == item.guid && i.place == place)
        {
            return stop(
                Why::Refused,
                format!(
                    "{} left the cursor, the {window} does not show it",
                    item.name
                ),
            );
        }
        Ok(json!({"put": item.name, "into": window}))
    }

    /// Puts an item into the item window (orifice, imbue, sockets).
    fn put_in_slot(&mut self, spec: &Spec, slot: Option<Slot>) -> Done {
        if slot != Some(Slot::Empty) {
            return stop(
                Why::NotOffered,
                format!("the item window is {}", slot_text(slot)),
            );
        }
        let item = self.held_item(spec, &[Place::Cursor, Place::Pack])?;
        self.lift(&item)?;
        // The window ignores a click within 0.4 s of the last one.
        self.tick(self.part(2))?;
        self.element(LEFT, "socket.item")?;
        if self.until(8, |v| v.slot == Some(Slot::Filled))?.is_some() {
            return Ok(json!({"put": item.name, "into": "socket"}));
        }
        let left = self.put_away("inventory", Place::Pack)?;
        let left = left.map_or("", |_| ", it stays on the cursor");
        stop(
            Why::Refused,
            format!("the item window does not take {}{left}", item.name),
        )
    }

    fn put_into_item(&mut self, spec: &Spec, target: &Spec) -> Done {
        let item = self.held_item(spec, &[Place::Cursor, Place::Pack])?;
        let target = self.held_item(target, &[Place::Pack])?;
        self.open_panel(panel::INVENTORY, KEY_INVENTORY)?;
        let Some(at) = self.item_point(target.guid)? else {
            return stop(
                Why::NotOffered,
                format!("{} is not in the open inventory", target.name),
            );
        };
        self.lift(&item)?;
        self.click(LEFT, at)?;
        self.cursor_changes(Some(item.guid))?;
        let held = self.cursor()?;
        if held.is_none() {
            for _ in 0..self.hz {
                let items = self.game.items()?;
                let find = |g: u32| items.iter().find(|i| i.guid == g);
                let took = find(target.guid)
                    .is_some_and(|t| t.filled > target.filled || t.count > target.count);
                let place = find(item.guid).map(|i| i.place);
                if took || place == Some(Place::Cube) {
                    return Ok(json!({"put": item.name, "into": target.name}));
                }
                self.tick(1)?;
            }
            if self.game.items()?.iter().all(|i| i.guid != item.guid) {
                return stop(
                    Why::Lost,
                    format!("{} is gone, {} did not take it", item.name, target.name),
                );
            }
        }
        if held.is_some_and(|h| h.guid == target.guid) {
            self.click(LEFT, at)?;
            self.cursor_changes(Some(target.guid))?;
        }
        self.put_away("inventory", Place::Pack)?;
        stop(
            Why::Refused,
            format!("{} does not take {}", target.name, item.name),
        )
    }

    /// What the windows hold for button `id`: the items, and what is shown.
    /// The cube hides its cells after each try, so only its items count.
    fn contents(&mut self, id: &str) -> Done<(Vec<Item>, Vec<String>)> {
        let mut items = self.game.items()?;
        if id == "cube.transmute" {
            items.iter_mut().for_each(|i| i.at = None);
            return Ok((items, Vec::new()));
        }
        let shown = self.game.elements()?.into_iter().map(|e| e.id);
        Ok((items, shown.collect()))
    }

    /// Clicks a button of the open windows and waits for what it does.
    fn press(&mut self, name: &str) -> Done {
        let v = self.view()?;
        let windows = panel::names(&v.open);
        if windows.is_empty() {
            return stop(
                Why::NotOffered,
                format!("no window is open, `{name}` cannot be pressed"),
            );
        }
        let wanted = fold(name);
        let socket = v.slot.is_some();
        let alias = match wanted.as_str() {
            "confirm" | "insert" | "imbue" | "addsockets" | "personalize" if socket => "socket.ok",
            "cancel" if socket => "socket.close",
            _ => "",
        };
        let hud = ["hud", "belt", "minipanel"];
        let all = self.game.elements()?;
        let shown: Vec<&str> = all
            .iter()
            .map(|e| e.id.as_str())
            .filter(|id| !hud.contains(&id.split('.').next().unwrap_or_default()))
            .collect();
        let last = |id: &str| fold(id.rsplit('.').next().unwrap_or_default());
        let matches = [
            shown.iter().find(|id| **id == alias),
            shown.iter().find(|id| fold(id) == wanted),
            shown.iter().find(|id| last(id) == wanted),
        ];
        let Some(id) = matches
            .into_iter()
            .flatten()
            .next()
            .map(|id| (*id).to_owned())
        else {
            let buttons: Vec<String> = shown
                .iter()
                .filter(|id| !id.contains(".slot(") && !id.contains(".equip("))
                .map(|id| (*id).to_owned())
                .collect();
            return stop(
                Why::NotOffered,
                format!(
                    "no button `{name}` in {}; there is: {}",
                    windows.join(", "),
                    plural(&buttons)
                ),
            );
        };
        if id == "socket.ok" && v.slot == Some(Slot::Empty) {
            return stop(
                Why::NotOffered,
                "the item window is empty, `put ITEM` first",
            );
        }
        let before = Shown::of(&v);
        let start = self.contents(&id)?;
        if id.starts_with("socket.") {
            self.tick(self.part(2))?;
        }
        self.element(LEFT, &id)?;
        for turn in 0..self.hz * 5 {
            let v = self.view()?;
            let waits = v.slot == Some(Slot::Waiting);
            if !waits && (Shown::of(&v) != before || self.contents(&id)? != start) {
                self.tick(self.part(4))?;
                let v = self.view()?;
                let closed = before.open.iter().filter(|p| !v.open.contains(p));
                let closed = panel::names(&closed.copied().collect::<Vec<_>>());
                return Ok(json!({
                    "pressed": id, "opened": before.opened(&v), "closed": closed,
                }));
            }
            if !waits && turn >= self.hz * 2 {
                break;
            }
            self.tick(1)?;
        }
        let end = match self.view()?.slot {
            Some(Slot::Waiting) => "the item window still waits for the game's answer",
            _ => "nothing visible happened",
        };
        stop(Why::Refused, format!("`{id}` was pressed, {end}"))
    }

    fn use_item(&mut self, spec: &Spec) -> Done {
        let item = self.held_item(spec, &[Place::Belt, Place::Pack])?;
        let before = self.sent_of(&USE_MESSAGES)?;
        let v = self.view()?;
        let mut screen = Shown::of(&v);
        let shown: BTreeSet<UnitKey> = v.units.iter().map(|u| u.key).collect();
        let me = v.me.cell;
        if item.place == Place::Belt {
            self.element(RIGHT, &format!("belt.slot({})", item.slot))?;
        } else {
            self.open_panel(panel::INVENTORY, KEY_INVENTORY)?;
            let Some(at) = self.item_point(item.guid)? else {
                return stop(
                    Why::NotOffered,
                    format!("{} is not in the open inventory", item.name),
                );
            };
            screen = Shown::of(&self.view()?);
            self.click(RIGHT, at)?;
        }
        let mut used = false;
        let mut opened = Vec::new();
        let mut identify = false;
        let mut made = None;
        let portal = |u: &Unit| {
            u.kind == Kind::Object
                && u.class == TOWN_PORTAL
                && !shown.contains(&u.key)
                && distance(u.cell, me) <= SIGHT
        };
        for _ in 0..self.hz * USES {
            self.tick(1)?;
            let v = self.view()?;
            opened = screen.opened(&v);
            identify = v.identify;
            made = nearest(&v, portal);
            if !opened.is_empty() || identify || made.is_some() {
                break;
            }
            let now = self.game.items()?;
            let same = now.iter().find(|i| i.guid == item.guid);
            if same.is_none_or(|i| i.count < item.count) {
                used = true;
                break;
            }
        }
        if item.place == Place::Pack && opened.is_empty() && !identify {
            self.clear_screen()?;
        }
        if let Some(made) = made {
            return Ok(json!({"used": item.name, "portal": unit_json(&made)}));
        }
        let asked = self.sent_of(&USE_MESSAGES)? > before;
        if !asked && !identify {
            return stop(
                Why::Refused,
                format!("{}: the client sent no use of it", item.name),
            );
        }
        if !used && opened.is_empty() && !identify {
            return stop(
                Why::Refused,
                format!(
                    "{}: the client asked to use it, nothing came of it: not consumed, no window",
                    item.name
                ),
            );
        }
        Ok(json!({"used": item.name, "consumed": used, "opened": opened, "identify": identify}))
    }

    fn need_shop(&mut self) -> Done<()> {
        if self.view()?.shop {
            return Ok(());
        }
        stop(
            Why::NotOffered,
            "no shop is open; `talk` to a trader and `choose trade`",
        )
    }

    /// The store item `spec`, on the tab that shows it.
    fn stocked(&mut self, spec: &Spec) -> Done<(Item, Point)> {
        let find = |items: &[Item]| {
            items
                .iter()
                .find(|i| i.place == Place::Store && i.at.is_some() && spec.takes_item(i))
                .and_then(|i| Some((i.clone(), i.at?)))
        };
        if let Some(i) = find(&self.game.items()?) {
            return Ok(i);
        }
        for n in 0..4 {
            let id = format!("shop.tab({n})");
            if !self.game.elements()?.iter().any(|e| e.id == id) {
                continue;
            }
            self.element(LEFT, &id)?;
            self.tick(self.part(10))?;
            if let Some(i) = find(&self.game.items()?) {
                return Ok(i);
            }
        }
        let stock: Vec<String> = self
            .game
            .items()?
            .iter()
            .filter(|i| i.place == Place::Store)
            .map(item_text)
            .collect();
        stop(
            Why::NotOffered,
            format!("no {} for sale; there is: {}", spec.text, plural(&stock)),
        )
    }

    fn buy(&mut self, spec: &Spec, count: u32) -> Done {
        self.need_shop()?;
        let mut paid = Vec::new();
        for n in 0..count {
            let (item, at) = self.stocked(spec)?;
            let before = self.holdings()?;
            let gold = before.gold;
            if item.price.is_some_and(|p| i64::from(p) > i64::from(gold)) {
                return stop(
                    Why::Refused,
                    format!(
                        "bought {n} of {count}: {} costs {}, the character has {gold} gold",
                        item.name,
                        item.price.unwrap_or(0)
                    ),
                );
            }
            self.click(RIGHT, at)?;
            let paid_for = self.until(12, |v| v.me.gold < gold)?.is_some();
            let got = |now: &Held| now.new_item(&before) || now.stacked(&before, &item.code);
            if !paid_for {
                let end = match got(&self.holdings()?) {
                    true => "it arrived, no gold was taken",
                    false => "no gold was taken (is the inventory full?)",
                };
                return stop(
                    Why::Refused,
                    format!("bought {n} of {count}: {} was clicked, {end}", item.name),
                );
            }
            if !self.arrives(got)? {
                return stop(
                    Why::Lost,
                    format!(
                        "bought {n} of {count}: gold was taken for {}, it did not arrive",
                        item.name
                    ),
                );
            }
            // The shop refuses a second quick buy within half a second.
            self.tick(self.part(2) + self.part(10))?;
            paid.push(gold - self.view()?.me.gold);
        }
        Ok(json!({"bought": spec.text, "count": count, "paid": paid}))
    }

    fn sell(&mut self, spec: &Spec) -> Done {
        self.need_shop()?;
        let item = self.held_item(spec, &[Place::Pack])?;
        let Some(at) = item.at else {
            return stop(
                Why::NotOffered,
                format!("{} is not in the open inventory", item.name),
            );
        };
        let gold = self.view()?.me.gold;
        self.game.input(Input::Ctrl(true))?;
        let clicked = self.click(LEFT, at);
        self.game.input(Input::Ctrl(false))?;
        clicked?;
        for _ in 0..self.hz * 3 {
            self.tick(1)?;
            if self
                .game
                .items()?
                .iter()
                .all(|i| i.guid != item.guid || i.place == Place::Store)
            {
                self.tick(self.part(10))?;
                if !self.arrives(|now| now.gold > gold)? {
                    return stop(
                        Why::Lost,
                        format!("{} is gone, no gold came for it", item.name),
                    );
                }
                let got = self.view()?.me.gold - gold;
                return Ok(json!({"sold": item.name, "got": got}));
            }
        }
        stop(
            Why::Refused,
            format!("{} was clicked, it was not sold", item.name),
        )
    }

    // ---- places and objects ----

    fn waypoint(&mut self, name: &str) -> Done {
        let Some(to) = self.game.level_id(name)? else {
            return stop(Why::NotFound, format!("no level `{name}`"));
        };
        // The first use of a waypoint only turns it on.
        for _ in 0..2 {
            if !self.view()?.open.contains(&panel::WAYPOINT) {
                self.operate(&Spec::parse("object:Waypoint")?)?;
            }
        }
        if !self.view()?.open.contains(&panel::WAYPOINT) {
            return stop(Why::Refused, "the waypoint was used, its menu did not open");
        }
        let mut known = Vec::new();
        for tab in 0..5 {
            let id = format!("waypoint.tab({tab})");
            if self.game.elements()?.iter().any(|e| e.id == id) {
                self.element(LEFT, &id)?;
                self.tick(self.part(10))?;
            }
            let v = self.view()?;
            let Some(n) = v.waypoints.iter().position(|w| w.level == to) else {
                known.extend(
                    v.waypoints
                        .iter()
                        .filter(|w| w.known)
                        .map(|w| w.name.clone()),
                );
                continue;
            };
            let row = &v.waypoints[n];
            if row.current {
                self.clear_screen()?;
                return Ok(json!({"level": to, "name": row.name, "already": true}));
            }
            if !row.known {
                return stop(
                    Why::NotOffered,
                    format!("the waypoint of {} is not known yet", row.name),
                );
            }
            self.element(LEFT, &format!("waypoint.row({n})"))?;
            if self.until(40, |v| v.me.level == to)?.is_none() {
                return stop(
                    Why::Refused,
                    format!("{} was chosen, the character stays", row.name),
                );
            }
            self.tick(self.part(4))?;
            return Ok(json!({"level": to, "name": row.name}));
        }
        stop(
            Why::NotOffered,
            format!("no waypoint leads to level {to}; known: {}", plural(&known)),
        )
    }

    /// How often the server asked the client to open a window.
    fn windows_asked(&mut self) -> Done<u32> {
        let mut n = 0;
        for id in OPEN_MESSAGES {
            n += self.game.received(id)?;
        }
        Ok(n)
    }

    fn operate(&mut self, spec: &Spec) -> Done {
        self.ready()?;
        let mut last = String::new();
        let mut fault = None;
        for turn in 0..3 {
            let u = self.approach_for(spec, REACH - turn, true)?;
            if !matches!(u.kind, Kind::Object | Kind::Exit) {
                return stop(
                    Why::NotOffered,
                    format!("{} is a {}, not an object", u.name, u.kind.name()),
                );
            }
            let v = self.view()?;
            let (start, me) = (Shown::of(&v), v.me.cell);
            let asked = self.windows_asked()?;
            let sent = self.game.sent(INTERACT_MESSAGE)?;
            if let Err(s) = self.click_unit(u.key, LEFT) {
                if !matches!(s.why, Why::Blocked | Why::NotFound) {
                    return Err(s);
                }
                last = s.detail;
                continue;
            }
            let mut last_cell = self.view()?.me.cell;
            let mut moved = distance(last_cell, me) > STEP;
            let done = self.until(12, |v| {
                moved |= distance(v.me.cell, last_cell) > STEP;
                last_cell = v.me.cell;
                moved && u.opens.is_none()
                    || unit(v, u.key).is_none_or(|n| n.mode != u.mode)
                    || Shown::of(v) != start
            })?;
            let at = self.view()?.me.cell;
            let used = Used {
                asked: self.windows_asked()? > asked,
                sent: self.game.sent(INTERACT_MESSAGE)? > sent,
                at,
                there: distance(at, u.cell) <= REACH,
            };
            if done.is_some() && !used.sent {
                return stop(
                    Why::Refused,
                    format!("{}: something changed, but {}", spec.text, used.text()),
                );
            }
            if moved && u.opens.is_none() && self.view()?.me.level == start.level {
                self.tick(self.part(4))?;
                let to = self.view()?.me.cell;
                return Ok(json!({"object": unit_json(&u), "moved": [to.0, to.1], "opened": []}));
            }
            if done.is_some() || used.asked {
                return self.operated(&u, &start, &used);
            }
            last = format!("{NOTHING}; {}", used.text());
            if let Some(o) = u.opens {
                let window = panel::name(o.panel);
                if o.needs_item {
                    last +=
                        &format!("; it opens `{window}` for a character with the item it takes");
                } else if used.proper() {
                    fault = Some(format!(
                        "game fault: {} opens `{window}` by its data; {last}",
                        one_line(&u.name)
                    ));
                }
            }
        }
        match fault {
            Some(f) => stop(Why::NoPanel, f),
            None => stop(Why::Refused, format!("{}: {last}", spec.text)),
        }
    }

    /// What came of a used object; an error when the window it should open
    /// stays away. It is the game's fault only when the server asked for the
    /// window, or got a proper use of an object that opens it for everyone.
    fn operated(&mut self, u: &Unit, start: &Shown, used: &Used) -> Done {
        let level = start.level;
        let new = |v: &View| !start.opened(v).is_empty() || v.me.level != level;
        if used.asked || u.opens.is_some() {
            self.until(8, new)?;
        } else {
            self.tick(self.part(4))?;
        }
        let v = self.view()?;
        let mode = [Some(u.mode), unit(&v, u.key).map(|n| n.mode)];
        let opened = start.opened(&v);
        if new(&v) || !(used.asked || u.opens.is_some()) {
            return Ok(json!({"object": unit_json(u), "mode": mode, "opened": opened}));
        }
        let what = match u.opens {
            Some(o) => format!("`{}`", panel::name(o.panel)),
            None => "a window".to_owned(),
        };
        let (fault, server) = match (used.asked, u.opens) {
            (true, o) => (o.is_some(), "the server asked the client to open it"),
            (false, Some(o)) if o.needs_item => (
                false,
                "the server did not ask the client to open it; it opens for a character with the item it takes",
            ),
            (false, _) => (used.proper(), "the server did not ask the client to open it"),
        };
        let detail = format!(
            "{} should open {what}, no window opened within 2 s; {server}; {}; object mode {} -> {}",
            one_line(&u.name),
            used.text(),
            u.mode,
            mode[1].map_or("gone".to_owned(), |m| m.to_string()),
        );
        match fault {
            true => stop(Why::NoPanel, format!("game fault: {detail}")),
            false => stop(Why::Refused, detail),
        }
    }

    // ---- the character ----

    fn learn(&mut self, skill: &str, count: u32) -> Done {
        let Some(id) = self.game.skill_id(skill)? else {
            return stop(Why::NotFound, format!("no skill `{skill}`"));
        };
        self.open_panel(panel::SKILL_TREE, KEY_SKILLS)?;
        let row = format!("skilltree.skill({id})");
        for tab in 1..=3 {
            if self.game.elements()?.iter().any(|e| e.id == row) {
                break;
            }
            let tab = format!("skilltree.tab({tab})");
            if self.game.elements()?.iter().any(|e| e.id == tab) {
                self.element(LEFT, &tab)?;
                self.tick(self.part(10))?;
            }
        }
        for n in 0..count {
            let points = self.view()?.me.skill_points;
            if points == 0 {
                return stop(
                    Why::Refused,
                    format!("learned {n} of {count}: no skill points left"),
                );
            }
            if !self.game.elements()?.iter().any(|e| e.id == row) {
                return stop(
                    Why::NotOffered,
                    format!("learned {n} of {count}: the skill tree does not offer `{skill}` (level or earlier skills missing)"),
                );
            }
            self.element(LEFT, &row)?;
            if self.until(8, |v| v.me.skill_points < points)?.is_none() {
                return stop(
                    Why::Refused,
                    format!("learned {n} of {count}: the point was not taken"),
                );
            }
            // The game drops a repeated request within 200 ms.
            self.tick(self.part(4))?;
        }
        self.clear_screen()?;
        Ok(json!({"learned": skill, "count": count}))
    }

    fn spend(&mut self, stat: u8, count: u32) -> Done {
        self.open_panel(panel::CHARACTER, KEY_CHARACTER)?;
        for n in 0..count {
            let points = self.view()?.me.stat_points;
            if points == 0 {
                return stop(
                    Why::Refused,
                    format!("spent {n} of {count}: no stat points left"),
                );
            }
            self.element(LEFT, &format!("character.stat({stat})"))?;
            if self.until(8, |v| v.me.stat_points < points)?.is_none() {
                return stop(
                    Why::Refused,
                    format!("spent {n} of {count}: the point was not taken"),
                );
            }
        }
        self.clear_screen()?;
        Ok(json!({"spent": count}))
    }

    // ---- reading ----

    fn wait_until(&mut self, text: &str) -> Done {
        let check = crate::app::repro::query::parse_check(text)?;
        let mut last = self.game.state()?;
        loop {
            let (ok, value) = check.eval(&last, None);
            if ok {
                return Ok(json!({"check": text, "value": value}));
            }
            let step = self.part(5);
            if let Err(s) = self.tick(step) {
                return stop(s.why, format!("`{text}` is {value}: {}", s.detail));
            }
            let now = self.game.state()?;
            if check.eval(&now, Some(&last)).0 {
                return Ok(json!({"check": text, "value": check.eval(&now, Some(&last)).1}));
            }
            last = now;
        }
    }

    fn look(&mut self) -> Done {
        let v = self.game.view()?;
        let items = self.game.items()?;
        let m = &v.me;
        let mut text = format!(
            "{} ({}) at {},{}{}. Life {}/{}, mana {}/{}, level {}, exp {}, gold {}.",
            v.level_name,
            m.level,
            m.cell.0,
            m.cell.1,
            if m.dead { ", dead" } else { "" },
            m.life.0,
            m.life.1,
            m.mana.0,
            m.mana.1,
            m.clvl,
            m.exp,
            m.gold
        );
        for (n, what) in [(m.stat_points, "stat"), (m.skill_points, "skill")] {
            if n > 0 {
                text += &format!(" {n} {what} points.");
            }
        }
        let mut open = panel::names(&v.open);
        if v.topics || v.dialog {
            open.push(if v.dialog { "talk" } else { "talk topics" }.to_owned());
        }
        let cursor = items.iter().find(|i| i.place == Place::Cursor);
        text += &format!(" Open: {}.", plural(&open));
        if v.slot.is_some() {
            text += &format!(" The item window is {}.", slot_text(v.slot));
        }
        text += &format!(" Cursor: {}.", cursor.map_or("empty".to_owned(), item_text));
        for (kind, title) in [
            (Kind::Monster, "Monsters"),
            (Kind::Npc, "People"),
            (Kind::Object, "Objects"),
            (Kind::Exit, "Exits"),
            (Kind::Corpse, "Bodies"),
            (Kind::Item, "On the ground"),
        ] {
            let mut near: Vec<(i32, &Unit)> = v
                .units
                .iter()
                .filter(|u| u.kind == kind && !u.dead && !u.name.is_empty())
                .map(|u| (distance(u.cell, m.cell), u))
                .filter(|(d, _)| *d <= 40)
                .collect();
            near.sort_by_key(|(d, u)| (*d, u.key));
            if !near.is_empty() {
                let list: Vec<String> = near
                    .iter()
                    .take(8)
                    .map(|(d, u)| {
                        format!(
                            "{} {d} away at {},{}",
                            one_line(&u.name),
                            u.cell.0,
                            u.cell.1
                        )
                    })
                    .collect();
                let more = near.len().saturating_sub(8);
                let more = if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                };
                text += &format!(" {title}: {}{more}.", list.join("; "));
            }
        }
        if !v.menu.is_empty() {
            text += &format!(" Menu: {}.", v.menu.join(", "));
        }
        for (place, title) in [
            (Place::Worn, "Worn"),
            (Place::Pack, "Inventory"),
            (Place::Belt, "Belt"),
            (Place::Cube, "Cube"),
            (Place::Stash, "Stash"),
            (Place::Store, "For sale"),
        ] {
            let window = match place {
                Place::Cube => Some(panel::CUBE),
                Place::Stash => Some(panel::STASH),
                _ => None,
            };
            if window.is_some_and(|w| !v.open.contains(&w)) {
                continue;
            }
            let list: Vec<String> = items
                .iter()
                .filter(|i| i.place == place)
                .map(item_text)
                .collect();
            if !list.is_empty() {
                text += &format!(" {title}: {}.", list.join(", "));
            }
        }
        let cursor = cursor.map(|i| json!({"code": i.code, "name": i.name}));
        Ok(json!({"text": text, "open": open, "cursor": cursor}))
    }
}

fn slot_text(slot: Option<Slot>) -> &'static str {
    match slot {
        Some(Slot::Empty) => "empty",
        Some(Slot::Filled) => "holding an item",
        Some(Slot::Waiting) => "waiting for the game's answer",
        None => "open without a place for an item",
    }
}

/// `points` without those close to an earlier one: they lie under the same
/// thing.
fn apart(points: impl Iterator<Item = (Cell, Point)>) -> Vec<(Cell, Point)> {
    let mut out: Vec<(Cell, Point)> = Vec::new();
    for (c, at) in points {
        let near = |p: &(Cell, Point)| (p.1.x - at.x).abs() < 24 && (p.1.y - at.y).abs() < 12;
        if !out.iter().any(near) {
            out.push((c, at));
        }
    }
    out.truncate(60);
    out
}

/// Whether a click at `at` reaches the world: inside the frame, above the
/// control panel.
fn on_ground(at: Point) -> bool {
    let size = crate::rules::camera::FrameSize::play();
    (8..size.width - 8).contains(&at.x) && (8..size.height - 60).contains(&at.y)
}

fn unit(v: &View, key: UnitKey) -> Option<&Unit> {
    v.units.iter().find(|u| u.key == key)
}

/// The nearest living unit to `to` that `takes` accepts.
fn nearest_to(v: &View, to: Cell, takes: impl Fn(&Unit) -> bool) -> Option<Unit> {
    v.units
        .iter()
        .filter(|u| !u.dead && takes(u))
        .min_by_key(|u| (distance(u.cell, to), u.key))
        .cloned()
}

fn nearest(v: &View, takes: impl Fn(&Unit) -> bool) -> Option<Unit> {
    nearest_to(v, v.me.cell, takes)
}

fn near_foes(v: &View) -> String {
    near(v, |u| u.hostile)
}

fn near_units(v: &View) -> String {
    near(v, |u| u.kind != Kind::Player)
}

fn near(v: &View, takes: impl Fn(&Unit) -> bool) -> String {
    let mut list: Vec<(i32, String)> = v
        .units
        .iter()
        .filter(|u| !u.dead && !u.name.is_empty() && takes(u))
        .map(|u| {
            (
                distance(u.cell, v.me.cell),
                format!("{} at {:?}", one_line(&u.name), u.cell),
            )
        })
        .collect();
    list.sort();
    plural(&list.into_iter().take(5).map(|(_, s)| s).collect::<Vec<_>>())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn item_text(i: &Item) -> String {
    let price = i.price.map_or(String::new(), |p| format!(" for {p}"));
    format!("{} [{}]{price}", one_line(&i.name), i.code)
}

fn unit_json(u: &Unit) -> Value {
    json!({"name": one_line(&u.name), "kind": u.kind.name(), "class": u.class, "guid": u.key.guid, "pos": [u.cell.0, u.cell.1]})
}
