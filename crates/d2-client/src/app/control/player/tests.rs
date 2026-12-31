//! The player commands on a small made-up game: each one's success and a
//! failure that says what stopped it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::nav::{self, Cell, Goal, Nav, Rect};
use super::*;
use crate::ui::Rect as UiRect;

const HZ: u32 = 25;
const LEFT_BUTTON: PointerButton = PointerButton::Left;
const FEET: (i32, i32) = (400, 284);
const TOWN: u32 = 1;
const MOOR: u32 = 2;
const CAVE: u32 = 8;
const FAR: u32 = 9;

fn key(unit_type: u8, guid: u32) -> UnitKey {
    UnitKey::new(unit_type, guid)
}

/// A game of a few levels side by side: the town 0..40, the moor 40..80 and
/// the cave 200..240, all 40 high.
struct Fake {
    view: View,
    items: Vec<Item>,
    walls: BTreeSet<Cell>,
    doors: BTreeSet<Cell>,
    unknown: Vec<Rect>,
    /// How near a room must be to be in sight, with what is in it.
    sight: Option<i32>,
    /// The walk takes a body this near, before the command clicks it.
    sweeps: Option<i32>,
    presets: Vec<(u8, u32, Cell)>,
    pads: Vec<(Cell, Cell)>,
    /// Half the size of what an item on the ground covers.
    spread: i32,
    /// An object that covers this much around it.
    wide: Option<(u32, i32)>,
    pointer: Point,
    ctrl: bool,
    walk_to: Option<Cell>,
    /// The clicked unit the character walks to, and whether to attack it.
    target: Option<UnitKey>,
    pressed: bool,
    sent: BTreeMap<u8, u32>,
    received: BTreeMap<u8, u32>,
    /// The server asks for windows and the client opens none.
    windowless: bool,
    /// The client sends no message for a click on the world.
    mute: bool,
    /// Items and gold that change hands disappear.
    voids: bool,
    /// The mode something forces on the character.
    forced: Option<u32>,
    /// Where a click on an object throws the character.
    shoved: Option<Cell>,
    /// The first step takes the character to the cave.
    carried: bool,
    /// Doors stay closed.
    jammed: bool,
    /// The map shows no cells of closed doors.
    unmapped: bool,
    ticks: u32,
    /// The character cannot move.
    rooted: bool,
    /// The server ignores uses, picks and interactions.
    deaf: bool,
    immune: bool,
    /// No hit hurts these monsters.
    tough: Vec<u32>,
    /// The character cannot move while this monster lives.
    holder: Option<u32>,
    /// Hit monsters are whole again at once.
    mending: bool,
    /// Ticks until a used item counts down.
    late: u32,
    /// A used scroll opens a portal.
    portal: bool,
    /// A monster no hit hurts from the cell, and no step passes from elsewhere.
    sheltered: Option<(u32, Cell)>,
    foe_hits: i32,
    shop_tab: usize,
    /// The mouse button whose skill menu is open.
    hand: usize,
    tree_tab: usize,
    /// A HUD button over the ground, and how often it was pressed.
    button: Option<UiRect>,
    button_hits: u32,
    body_clicks: u32,
    /// Objects change by themselves.
    restless: bool,
    /// A hit monster vanishes.
    vanishing: bool,
    /// With each pick, gold and a scroll come from elsewhere.
    windfall: bool,
    busy_ticks: u32,
}

const WAYPOINTS: [(u32, &str, bool); 2] = [(MOOR, "Moor", true), (CAVE, "Cave", false)];

impl Fake {
    fn new() -> Fake {
        let me = Me {
            cell: (10, 20),
            level: TOWN,
            life: (50, 50),
            mana: (10, 10),
            clvl: 1,
            gold: 100,
            mode: 1,
            stat_points: 2,
            skill_points: 1,
            ..Me::default()
        };
        Fake {
            view: View {
                me,
                feet: FEET,
                level_name: "Town".into(),
                skills: vec![0, 36, 38],
                hands: [Some(0), Some(0)],
                ..View::default()
            },
            items: Vec::new(),
            walls: BTreeSet::new(),
            doors: BTreeSet::new(),
            unknown: Vec::new(),
            sight: None,
            sweeps: None,
            presets: Vec::new(),
            pads: Vec::new(),
            spread: 10,
            wide: None,
            pointer: Point { x: 0, y: 0 },
            ctrl: false,
            walk_to: None,
            target: None,
            pressed: false,
            sent: BTreeMap::new(),
            received: BTreeMap::new(),
            windowless: false,
            mute: false,
            voids: false,
            forced: None,
            shoved: None,
            carried: false,
            jammed: false,
            unmapped: false,
            ticks: 0,
            rooted: false,
            deaf: false,
            immune: false,
            tough: Vec::new(),
            holder: None,
            mending: false,
            late: 0,
            portal: false,
            sheltered: None,
            foe_hits: 0,
            shop_tab: 0,
            hand: 0,
            tree_tab: 1,
            button: None,
            button_hits: 0,
            body_clicks: 0,
            restless: false,
            vanishing: false,
            windfall: false,
            busy_ticks: 0,
        }
    }

    fn with(mut self, f: impl FnOnce(&mut Fake)) -> Fake {
        f(&mut self);
        self
    }

    fn unit(&mut self, unit_type: u8, guid: u32, kind: Kind, name: &str, cell: Cell) -> &mut Unit {
        self.view.units.push(Unit {
            key: key(unit_type, guid),
            kind,
            class: guid,
            code: match (kind, name) {
                (Kind::Item, "5 Gold") => "gld".into(),
                (Kind::Item, "Scroll") => "tsc".into(),
                (Kind::Item, _) => "hp1".into(),
                _ => String::new(),
            },
            name: name.into(),
            cell,
            mode: if kind == Kind::Object { 0 } else { 1 },
            dead: false,
            hostile: kind == Kind::Monster,
            door: false,
            wears: 0,
            opens: None,
            life: 30,
            leads_to: None,
            at: (0, 0),
        });
        self.view.units.last_mut().expect("just pushed")
    }

    fn item(&mut self, guid: u32, code: &str, place: Place) -> &mut Item {
        self.items.push(Item {
            guid,
            code: code.into(),
            name: format!("Item {code}"),
            place,
            at: Some(Point {
                x: 500 + guid as i32 * 20,
                y: 400,
            }),
            ..Item::default()
        });
        self.items.last_mut().expect("just pushed")
    }

    fn run(&mut self, line: &str) -> Value {
        let line = parse(line).expect("a player command").expect("parses");
        Player::default().run(self, &line)
    }

    fn in_sight(&self, room: &Rect) -> bool {
        self.sight
            .is_none_or(|n| room.distance(self.view.me.cell) <= n)
    }

    fn wall(&mut self, x: i32, ys: std::ops::Range<i32>) {
        self.walls.extend(ys.map(|y| (x, y)));
    }

    fn count(&mut self, id: u8) {
        *self.sent.entry(id).or_default() += 1;
    }

    fn place(&mut self) {
        let me = self.view.me.cell;
        for u in &mut self.view.units {
            let (dx, dy) = (u.cell.0 - me.0, u.cell.1 - me.1);
            u.at = (FEET.0 + (dx - dy) * 16, FEET.1 + 8 + (dx + dy) * 8);
        }
        let at = self.pointer;
        self.view.hover = self
            .view
            .units
            .iter()
            .filter(|u| !u.dead)
            .filter(|u| u.kind != Kind::Corpse)
            .find(|u| {
                let w = if let Some((_, w)) = self.wide.filter(|w| w.0 == u.key.guid) {
                    w
                } else if u.kind == Kind::Item {
                    self.spread
                } else {
                    10
                };
                (u.at.0 - at.x).abs() <= w && (at.y - (u.at.1 - 14)).abs() <= w.max(14)
            })
            .map(|u| u.key);
    }

    fn panel(&self, p: u8) -> bool {
        self.view.open.contains(&p)
    }

    fn toggle(&mut self, p: u8) {
        if self.panel(p) {
            self.view.open.retain(|q| *q != p);
        } else {
            self.view.open.push(p);
        }
    }

    fn close(&mut self) {
        self.view.open.clear();
        self.view.slot = None;
        self.view.menu.clear();
        self.view.npc = None;
        self.view.shop = false;
        self.view.dialog = false;
        self.view.waypoints.clear();
    }

    fn ids(&self) -> Vec<String> {
        let mut out = vec!["hud.skill_left".to_owned(), "hud.skill_right".to_owned()];
        out.extend((0..self.view.menu.len()).map(|n| format!("npc.menu({n})")));
        let belt = self.items.iter().filter(|i| i.place == Place::Belt);
        out.extend(belt.map(|i| format!("belt.slot({})", i.slot)));
        if self.panel(panel::INVENTORY) || self.panel(panel::CUBE) {
            out.extend((1..=10).map(|n| format!("inventory.equip({n})")));
            out.extend((0..3).map(|n| format!("inventory.slot({n},0)")));
        }
        if self.panel(panel::SKILL_SELECT) {
            out.push("skill_select.skill(36)".into());
        }
        if self.panel(panel::SKILL_TREE) {
            out.extend((1..=3).map(|n| format!("skilltree.tab({n})")));
            if self.tree_tab == 2 && self.view.me.skill_points > 0 {
                out.push("skilltree.skill(38)".into());
            }
        }
        if self.panel(panel::CHARACTER) {
            out.extend((0..4).map(|n| format!("character.stat({n})")));
        }
        if self.panel(panel::WAYPOINT) {
            out.push("waypoint.tab(0)".into());
            out.extend((0..WAYPOINTS.len()).map(|n| format!("waypoint.row({n})")));
        }
        if self.panel(panel::CUBE) {
            out.extend((0..2).map(|n| format!("cube.slot({n},0)")));
            out.extend(["cube.close", "cube.transmute"].map(String::from));
        }
        if self.view.slot.is_some() {
            out.extend(["socket.item", "socket.ok", "socket.close"].map(String::from));
        }
        if self.view.shop {
            out.extend((0..2).map(|n| format!("shop.tab({n})")));
        }
        out
    }

    fn els(&self) -> Vec<UiElement> {
        let at =
            |n: usize| UiRect::new(4 + (n as i32 % 30) * 24, 560 + (n as i32 / 30) * 14, 20, 10);
        let ids = self.ids().into_iter().enumerate();
        let button = self.button.map(|r| UiElement::new("minipanel.skills", r));
        ids.map(|(n, id)| UiElement::new(id, at(n)))
            .chain(button)
            .collect()
    }

    fn press_element(&mut self, id: &str) {
        let arg = |id: &str| -> usize {
            let a = id
                .split_once('(')
                .map_or("0", |(_, a)| a.trim_end_matches(')'));
            a.split(',')
                .next()
                .and_then(|a| a.parse().ok())
                .unwrap_or(0)
        };
        let n = arg(id);
        match id.split('(').next().unwrap_or_default() {
            "minipanel.skills" => {
                self.button_hits += 1;
                self.toggle(panel::SKILL_TREE);
            }
            "hud.skill_left" | "hud.skill_right" => {
                self.hand = usize::from(id == "hud.skill_right");
                self.toggle(panel::SKILL_SELECT);
            }
            "skill_select.skill" => {
                if !self.deaf {
                    self.view.hands[self.hand] = Some(n as u16);
                }
                self.toggle(panel::SKILL_SELECT);
            }
            "npc.menu" => match self.view.menu[n].as_str() {
                "Trade" => {
                    self.close();
                    self.view.shop = true;
                    self.view.open.extend([panel::SHOP, panel::INVENTORY]);
                    self.stock();
                }
                "Talk" => self.view.dialog = true,
                "Cancel" => self.close(),
                _ => {}
            },
            "belt.slot" => {
                self.count(0x26);
                self.items
                    .retain(|i| i.place != Place::Belt || usize::from(i.slot) != n);
            }
            "inventory.equip" => {
                if n == 3 && self.voids {
                    self.items.retain(|i| i.place != Place::Cursor);
                } else if n == 3 && !self.deaf {
                    let old = self.items.iter().position(|i| i.place == Place::Worn);
                    let new = self.items.iter().position(|i| i.place == Place::Cursor);
                    if let (None, Some(old)) = (new, old) {
                        self.items[old].place = Place::Cursor;
                        self.count(0x1C);
                    }
                    if let Some(new) = new {
                        self.items[new].place = Place::Worn;
                        if let Some(old) = old {
                            self.items[old].place = Place::Cursor;
                        }
                    }
                }
            }
            "inventory.slot" => {
                let over = |i: &Item| i.code == "box" && n < i.size.0 as usize;
                let cube = self.items.iter().any(over);
                self.drop_cursor(if cube { Place::Cube } else { Place::Pack });
            }
            "cube.slot" => self.drop_cursor(Place::Cube),
            "cube.transmute" => {
                let cube = |i: &Item| i.place == Place::Cube;
                if self.items.iter().filter(|i| cube(i)).count() == 2 {
                    self.items.retain(|i| !cube(i));
                    self.item(70, "hst", Place::Cube);
                } else {
                    let left = self.items.iter_mut().filter(|i| cube(i));
                    left.for_each(|i| i.at = None);
                }
            }
            "cube.close" => self.toggle(panel::CUBE),
            "socket.item" => {
                let staff = |i: &Item| i.place == Place::Cursor && i.code == "hst";
                if self.items.iter().any(staff) {
                    self.view.slot = Some(Slot::Filled);
                }
            }
            "socket.ok" => {
                if !self.deaf {
                    self.items.retain(|i| i.place != Place::Cursor);
                    self.close();
                }
            }
            "socket.close" => self.close(),
            "skilltree.tab" => self.tree_tab = n,
            "skilltree.skill" => self.view.me.skill_points -= 1,
            "character.stat" => {
                if self.view.me.stat_points > 0 {
                    self.view.me.stat_points -= 1;
                }
            }
            "waypoint.row" => {
                if !self.deaf {
                    self.close();
                    self.enter(WAYPOINTS[n].0, (50, 20));
                }
            }
            "shop.tab" => {
                self.shop_tab = n;
                self.stock();
            }
            _ => {}
        }
    }

    fn drop_cursor(&mut self, to: Place) {
        if let Some(i) = self.items.iter_mut().find(|i| i.place == Place::Cursor) {
            i.place = to;
        }
    }

    /// Potions on the first tab, arrows on the second.
    fn stock(&mut self) {
        let tab = self.shop_tab;
        for i in self.items.iter_mut().filter(|i| i.place == Place::Store) {
            let on = usize::from(i.code == "aqv") == tab;
            i.at = on.then_some(Point { x: 120, y: 200 });
        }
    }

    fn enter(&mut self, level: u32, cell: Cell) {
        self.view.me.level = level;
        self.view.me.cell = cell;
        self.view.level_name = format!("Level {level}");
        (self.walk_to, self.target) = (None, None);
    }

    fn press_item(&mut self, button: PointerButton, guid: u32) {
        let Some(n) = self.items.iter().position(|i| i.guid == guid) else {
            return;
        };
        let place = self.items[n].place;
        match (place, button) {
            (Place::Store, PointerButton::Right) if !self.deaf => {
                let price = self.items[n].price.unwrap_or(0) as i32;
                self.view.me.gold -= price;
                let code = self.items[n].code.clone();
                let guid = 90 + self.items.len() as u32;
                if !self.voids {
                    self.item(guid, &code, Place::Pack);
                }
            }
            (Place::Pack, PointerButton::Left) if self.ctrl => {
                if self.view.shop && !self.deaf {
                    self.items.remove(n);
                    self.view.me.gold += if self.voids { 0 } else { 7 };
                }
            }
            (Place::Pack | Place::Cube, PointerButton::Left) => {
                let held = self.items.iter().position(|i| i.place == Place::Cursor);
                match held {
                    None if self.deaf => {}
                    None => self.items[n].place = Place::Cursor,
                    Some(h) if self.items[n].code == "crs" && self.items[h].code == "gem" => {
                        self.items[n].filled += u32::from(!self.voids);
                        self.items.remove(h);
                    }
                    Some(_) => {}
                }
            }
            (Place::Pack, PointerButton::Right) if self.items[n].code == "box" => {
                self.count(0x20);
                self.view.open = vec![panel::CUBE];
            }
            (Place::Pack, PointerButton::Right) if !self.deaf => {
                self.count(0x20);
                if self.items[n].code == "isc" {
                    self.view.identify = true;
                } else if self.portal {
                    let (x, y) = self.view.me.cell;
                    let gate = self.unit(2, 900, Kind::Object, "Town", (x + 2, y));
                    gate.class = 59;
                } else if self.items[n].count > 1 {
                    self.late = 75;
                } else if !self.voids {
                    self.items.remove(n);
                }
            }
            _ => {}
        }
    }

    fn press(&mut self, button: PointerButton, at: Point) {
        self.pressed = true;
        let hit = self.els().into_iter().find(|e| e.rect.contains(at));
        if let Some(e) = hit {
            return self.press_element(&e.id);
        }
        if self.panel(panel::INVENTORY) || self.panel(panel::CUBE) {
            let item = self.items.iter().find(|i| i.at == Some(at));
            if let Some(guid) = item.map(|i| i.guid) {
                self.press_item(button, guid);
            }
            return;
        }
        if !self.view.open.is_empty() {
            return;
        }
        self.place();
        self.target = self.view.hover;
        self.walk_to = None;
        if let Some(n) = self.items.iter().position(|i| i.place == Place::Cursor) {
            let guid = self.items.remove(n).guid;
            self.count(0x17);
            if !self.voids {
                let cell = self.view.me.cell;
                self.unit(4, guid, Kind::Item, "Dropped", cell);
            }
            return;
        }
        let body = |u: &Unit| {
            u.kind == Kind::Corpse && (u.at.0 - at.x).abs() <= 24 && (u.at.1 - at.y).abs() <= 40
        };
        if let Some(n) = self.view.units.iter().position(body) {
            self.body_clicks += 1;
            if !self.mute {
                self.count(0x16);
                if !self.deaf {
                    self.view.units.remove(n);
                    if !self.voids {
                        self.item(60, "cap", Place::Worn);
                    }
                }
            }
            return;
        }
        if let (true, Some(k)) = (self.voids, self.target.filter(|k| k.unit_type == 1)) {
            self.view.units.retain(|u| u.key != k || !u.hostile);
        }
        if self.target.is_none() {
            if self.busy_ticks > 0 {
                return;
            }
            let (a, b) = ((at.x - FEET.0) / 16, (at.y - FEET.1) / 8);
            let me = self.view.me.cell;
            self.walk_to = Some((me.0 + (a + b) / 2, me.1 + (b - a) / 2));
        }
        if self.view.hover.is_none_or(|k| k.unit_type == 1) && !self.mute {
            self.count(if button == LEFT_BUTTON { 0x06 } else { 0x0D });
        }
    }

    fn step_to(&mut self, to: Cell) {
        let me = self.view.me.cell;
        let next = (me.0 + (to.0 - me.0).signum(), me.1 + (to.1 - me.1).signum());
        let wall = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
            .iter()
            .map(|d| (next.0 + d.0, next.1 + d.1))
            .any(|c| self.walls.contains(&c) || self.doors.contains(&c));
        let held = |u: &Unit| {
            let shelter = self.sheltered.filter(|s| s.1 != me).map(|s| s.0);
            !u.dead && [self.holder, shelter].contains(&Some(u.key.guid))
        };
        if self.rooted || wall || self.view.units.iter().any(held) {
            return;
        }
        if self.carried {
            return self.enter(CAVE, (220, 20));
        }
        self.view.me.cell = next;
        let (level, name) = if next.0 < 40 {
            (TOWN, "Town")
        } else {
            (MOOR, "Moor")
        };
        if self.view.me.level != CAVE && self.view.me.level != level {
            self.view.me.level = level;
            self.view.level_name = name.into();
        }
    }

    fn act(&mut self, k: UnitKey) {
        let Some(n) = self.view.units.iter().position(|u| u.key == k) else {
            self.target = None;
            return;
        };
        let u = self.view.units[n].clone();
        if nav::distance(u.cell, self.view.me.cell) > 2 && u.kind != Kind::Object {
            return self.step_to(u.cell);
        }
        if u.kind == Kind::Monster {
            if self.vanishing {
                self.view.units.remove(n);
                self.target = None;
                return;
            }
            if !self.immune
                && !self.tough.contains(&k.guid)
                && self.sheltered != Some((k.guid, self.view.me.cell))
            {
                let life = u.life - 5;
                self.view.units[n].life = life;
                self.view.units[n].dead = life <= 0;
                if self.mending && life <= 50 {
                    self.view.units[n].life = 100;
                }
            }
            self.view.me.mode = 7;
            if !self.pressed {
                self.target = None;
            }
            return;
        }
        self.target = None;
        if !self.mute {
            self.count(if u.kind == Kind::Item { 0x16 } else { 0x13 });
        }
        if let (Kind::Object, Some(to)) = (u.kind, self.shoved) {
            self.view.me.cell = to;
        }
        if self.restless && u.kind == Kind::Object {
            self.view.units[n].mode = 2;
        }
        if self.deaf || self.mute {
            return;
        }
        match u.kind {
            Kind::Npc => {
                self.view.npc = Some(u.key.guid);
                self.view.menu = ["Talk", "Trade", "Cancel"].map(String::from).to_vec();
                self.view.open.push(panel::NPC_MENU);
            }
            Kind::Item => {
                self.view.units.remove(n);
                if self.windfall {
                    self.view.me.gold += 5;
                    self.items[0].count += 1;
                }
                match u.name.as_str() {
                    _ if self.voids => {}
                    "5 Gold" => self.view.me.gold += 5,
                    "Scroll" => self.items[0].count += 1,
                    _ => {
                        self.item(u.key.guid, "hp1", Place::Pack);
                    }
                }
            }
            Kind::Exit => {
                if let Some(l) = u.leads_to {
                    self.enter(l, (220, 20));
                }
            }
            Kind::Object if u.door && self.jammed => {}
            Kind::Object if self.pads.iter().any(|p| p.0 == u.cell) => {
                let to = self.pads.iter().find(|p| p.0 == u.cell).map(|p| p.1);
                self.view.me.cell = to.unwrap_or(u.cell);
            }
            Kind::Object => {
                self.view.units[n].mode = 2;
                if u.opens
                    .is_some_and(|o| !o.needs_item || self.items.iter().any(|i| i.code == "hst"))
                {
                    *self.received.entry(0x58).or_default() += 1;
                    if !self.windowless {
                        self.view.slot = Some(Slot::Empty);
                        self.view.open.extend([panel::SOCKET, panel::INVENTORY]);
                    }
                }
                if u.door {
                    self.doors.clear();
                }
                if u.name == "Waypoint" {
                    self.view.open.push(panel::WAYPOINT);
                    let row = |(level, name, known): (u32, &str, bool)| Waypoint {
                        level,
                        name: name.into(),
                        known,
                        current: false,
                    };
                    self.view.waypoints = WAYPOINTS.map(row).to_vec();
                }
            }
            _ => {}
        }
    }
}

impl Game for Fake {
    fn hz(&self) -> u32 {
        HZ
    }
    fn view(&mut self) -> Result<View, String> {
        let mut v = self.view.clone();
        v.units.retain(|u| {
            let x = u.cell.0 / 20 * 20;
            self.in_sight(&Rect {
                x,
                y: 0,
                w: 20,
                h: 40,
            })
        });
        Ok(v)
    }
    fn items(&mut self) -> Result<Vec<Item>, String> {
        Ok(self.items.clone())
    }
    fn map(&mut self, levels: &[u32]) -> Result<Vec<LevelMap>, String> {
        let all = [(TOWN, 0), (MOOR, 40), (CAVE, 200)];
        let wanted = all.iter().filter(|(id, _)| levels.contains(id));
        Ok(wanted
            .map(|&(id, x)| {
                let rooms = (0..2).map(|n| {
                    let rect = Rect {
                        x: x + n * 20,
                        y: 0,
                        w: 20,
                        h: 40,
                    };
                    let cells = (0..rect.w * rect.h).map(|i| {
                        let c = (rect.x + i % rect.w, i / rect.w);
                        if self.walls.contains(&c) {
                            nav::WALL
                        } else if self.doors.contains(&c) && !self.unmapped {
                            nav::DOOR
                        } else {
                            nav::FREE
                        }
                    });
                    Room {
                        level: id,
                        rect,
                        grid: (!self.unknown.contains(&rect) && self.in_sight(&rect))
                            .then(|| (rect, cells.collect())),
                        exits: Vec::new(),
                        pads: self
                            .pads
                            .iter()
                            .copied()
                            .filter(|p| rect.contains(p.0))
                            .collect(),
                        presets: self
                            .presets
                            .iter()
                            .copied()
                            .filter(|p| rect.contains(p.2))
                            .collect(),
                    }
                });
                LevelMap {
                    id,
                    rect: Rect {
                        x,
                        y: 0,
                        w: 40,
                        h: 40,
                    },
                    rooms: rooms.collect(),
                }
            })
            .collect())
    }
    fn links(&mut self) -> Result<Vec<Link>, String> {
        let link = |from, to, exit| Link { from, to, exit };
        Ok(vec![
            link(TOWN, MOOR, false),
            link(MOOR, TOWN, false),
            link(MOOR, CAVE, true),
        ])
    }
    fn elements(&mut self) -> Result<Vec<UiElement>, String> {
        Ok(self.els())
    }
    fn input(&mut self, input: Input) -> Result<(), String> {
        match input {
            Input::Move(at) => self.pointer = at,
            Input::Press(b, at) => {
                self.pointer = at;
                self.press(b, at);
            }
            Input::Release(..) => self.pressed = false,
            Input::Ctrl(on) => self.ctrl = on,
            Input::Key(0x20) if self.view.dialog => self.view.dialog = false,
            Input::Key(0x20) => self.close(),
            Input::Key(0x49) => self.toggle(panel::INVENTORY),
            Input::Key(0x43) => self.toggle(panel::CHARACTER),
            Input::Key(0x54) => self.toggle(panel::SKILL_TREE),
            Input::Key(0x52) => self.view.running = true,
            Input::Key(_) => {}
        }
        Ok(())
    }
    fn tick(&mut self, n: u32) -> Result<(), String> {
        for _ in 0..n {
            self.ticks += 1;
            if self.busy_ticks > 0 {
                self.busy_ticks -= 1;
            }
            self.view.me.mode = if self.busy_ticks > 0 { 7 } else { 1 };
            if self.late > 0 {
                self.late -= 1;
                self.items[0].count -= i32::from(self.late == 0);
            }
            if let Some(k) = self.target {
                self.act(k);
            } else if let Some(to) = self.walk_to {
                self.step_to(to);
            }
            self.view.me.mode = self.forced.unwrap_or(self.view.me.mode);
            self.view.me.life.0 -= self.foe_hits;
            self.view.me.dead = self.view.me.life.0 <= 0;
            self.place();
            let me = self.view.me.cell;
            let swept = |u: &Unit| {
                let near = self.sweeps.is_some_and(|n| nav::distance(u.cell, me) <= n);
                u.kind == Kind::Corpse && near
            };
            if let Some(n) = self.view.units.iter().position(swept) {
                self.view.units.remove(n);
                self.item(60, "cap", Place::Worn);
            }
        }
        Ok(())
    }
    fn sent(&mut self, id: u8) -> Result<u32, String> {
        Ok(self.sent.get(&id).copied().unwrap_or(0))
    }
    fn received(&mut self, id: u8) -> Result<u32, String> {
        Ok(self.received.get(&id).copied().unwrap_or(0))
    }
    fn state(&mut self) -> Result<Value, String> {
        Ok(json!({"hud": {"gold": self.ticks}}))
    }
    fn skill_id(&mut self, name: &str) -> Result<Option<u16>, String> {
        let all = [("firebolt", 36), ("nova", 38), ("teleport", 54)];
        Ok(all.iter().find(|(n, _)| *n == name).map(|s| s.1))
    }
    fn level_id(&mut self, name: &str) -> Result<Option<u32>, String> {
        let all = [("Town", TOWN), ("Moor", MOOR), ("Cave", CAVE), ("Far", FAR)];
        Ok(all.iter().find(|(n, _)| *n == name).map(|l| l.1))
    }
    fn classes(&mut self, target: &Spec) -> Result<Vec<(u8, u32)>, String> {
        Ok(if target.text == "Hermit" {
            vec![(1, 77)]
        } else {
            Vec::new()
        })
    }
    fn help(&mut self, _: &d2_proto::dev::DevCommand) -> Result<String, String> {
        self.view.me.clvl += 1;
        Ok("done".into())
    }
}

#[track_caller]
fn ok(v: &Value) {
    assert_eq!(v["k"], "ok", "{v}");
}

#[track_caller]
fn fails(v: &Value, why: &str, detail: &str) {
    assert_eq!((&v["k"], &v["why"]), (&json!("error"), &json!(why)), "{v}");
    let text = v["detail"].as_str().unwrap_or_default();
    assert!(text.contains(detail), "{v}");
}

#[test]
fn goto_a_point_walks_round_a_wall() {
    let mut g = Fake::new().with(|g| g.wall(15, 5..40));
    let r = g.run("goto 25 20");
    ok(&r);
    assert!(nav::distance(g.view.me.cell, (25, 20)) <= 2, "{r}");
    assert_eq!(
        r["changed"]["pos"],
        json!([g.view.me.cell.0, g.view.me.cell.1])
    );
    assert_eq!(r["ticks"], g.ticks);
}

#[test]
fn goto_says_no_path_or_blocked() {
    let mut g = Fake::new().with(|g| g.wall(15, 0..40));
    fails(&g.run("goto 25 20"), "no_path", "no way on the known map");
    let mut g = Fake::new().with(|g| g.rooted = true);
    fails(
        &g.run("goto 25 20"),
        "blocked",
        "the character stops at (10, 20)",
    );
}

#[test]
fn goto_passes_through_the_next_level_when_the_own_one_is_walled_off() {
    let mut g = Fake::new().with(|g| {
        g.enter(MOOR, (50, 20));
        g.walls.extend((40..80).map(|x| (x, 28)));
    });
    ok(&g.run("goto 60 35"));
    assert_eq!(g.view.me.level, MOOR);
    assert!(nav::distance(g.view.me.cell, (60, 35)) <= 2);
}

#[test]
fn a_walk_never_presses_a_button_over_the_ground() {
    let mut g = Fake::new().with(|g| g.button = Some(UiRect::new(500, 330, 300, 200)));
    ok(&g.run("goto 32 20"));
    assert_eq!(g.button_hits, 0);
}

#[test]
fn goto_opens_a_door_in_the_way() {
    let mut g = Fake::new().with(|g| {
        g.wall(15, 0..18);
        g.wall(15, 23..40);
        g.doors.extend((18..23).map(|y| (15, y)));
        g.unit(2, 5, Kind::Object, "Door", (15, 20)).door = true;
    });
    ok(&g.run("goto 25 20"));
    assert!(g.doors.is_empty());
}

#[test]
fn goto_opens_a_door_that_the_map_does_not_show() {
    let mut g = jammed_door(false).with(|g| (g.jammed, g.unmapped) = (false, true));
    ok(&g.run("goto 25 20"));
    assert!(g.doors.is_empty());
}

/// A wall with one door at x 15; `gap`: also an opening at its top.
fn jammed_door(gap: bool) -> Fake {
    Fake::new().with(|g| {
        g.wall(15, if gap { 5 } else { 0 }..18);
        g.wall(15, 23..40);
        g.doors.extend((18..23).map(|y| (15, y)));
        g.unit(2, 5, Kind::Object, "Door", (15, 20)).door = true;
        g.jammed = true;
    })
}

#[test]
fn goto_walks_round_a_door_that_stays_closed_or_names_it() {
    ok(&jammed_door(true).run("goto 25 20"));
    let r = jammed_door(false).run("goto 25 20");
    fails(&r, "blocked", "Door at (15, 20) that does not open");
    assert!(r["seconds"].as_f64() < Some(30.0), "{r}");
    let mut g = jammed_door(false);
    let far = Rect {
        x: 20,
        y: 0,
        w: 20,
        h: 40,
    };
    g.unknown.push(far);
    let r = g.run("goto Ghost");
    fails(&r, "not_found", "not past Door at (15, 20)");
}

#[test]
fn goto_names_the_monster_in_the_way() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 4, Kind::Monster, "Golem", (12, 20));
        (g.rooted, g.immune) = (true, true);
    });
    let r = g.run("goto 25 20");
    fails(&r, "blocked", "in the way: monsters: Golem at (12, 20)");
}

#[test]
fn goto_kills_what_guards_a_door_before_it_gives_the_door_up() {
    let mut g = jammed_door(false).with(|g| {
        g.jammed = false;
        for n in 0..5 {
            g.unit(1, 10 + n, Kind::Monster, "Zombie", (13, 18 + n as i32));
        }
    });
    let r = g.run("goto 25 20");
    ok(&r);
    let left = g.view.units.iter().filter(|u| u.hostile && !u.dead);
    assert_eq!(left.count(), 0, "{r}");
}

#[test]
fn goto_fights_the_next_monster_when_one_cannot_be_hit() {
    let mut g = Fake::new().with(|g| {
        for n in 0..3 {
            g.unit(1, 4 + n, Kind::Monster, "Wraith", (11, 19 + n as i32));
        }
        g.unit(1, 9, Kind::Monster, "Zombie", (12, 22));
        (g.tough, g.holder) = (vec![4, 5, 6], Some(9));
    });
    ok(&g.run("goto 20 20"));
}

#[test]
fn goto_tries_a_monster_again_from_another_place() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 4, Kind::Monster, "Wraith", (11, 20));
        g.unit(1, 5, Kind::Monster, "Zombie", (12, 21));
        (g.sheltered, g.holder) = (Some((4, (10, 20))), Some(5));
    });
    ok(&g.run("goto 20 20"));
}

#[test]
fn goto_a_level_crosses_the_border_and_takes_the_exit() {
    let mut g = Fake::new().with(|g| {
        g.unit(5, 6, Kind::Exit, "To the Cave", (70, 20)).leads_to = Some(CAVE);
    });
    let r = g.run("goto level Cave");
    ok(&r);
    assert_eq!(r["changed"]["level"][0], CAVE);
    fails(&g.run("goto level Nowhere"), "not_found", "no level");
    fails(
        &g.run("goto Town"),
        "no_path",
        "no way from level 8 to level 1",
    );
}

#[test]
fn goto_a_level_reports_a_missing_exit() {
    let mut g = Fake::new();
    fails(&g.run("goto level Cave"), "not_found", "no exit to level 8");
}

#[test]
fn goto_a_unit_finds_it_on_the_map_first() {
    let room = Rect {
        x: 20,
        y: 0,
        w: 20,
        h: 40,
    };
    let mut g = Fake::new().with(|g| {
        g.unknown.push(room);
        g.presets.push((1, 77, (30, 20)));
        g.unit(1, 77, Kind::Npc, "Hermit", (30, 20));
        g.unit(2, 9, Kind::Object, "Well", (33, 22));
    });
    let hermit = g.view.units.remove(0);
    fails(
        &g.run("goto Hermit"),
        "not_found",
        "the client shows none there",
    );
    g.view.units.push(hermit);
    ok(&g.run("goto Hermit"));
    fails(&g.run("goto Ghost"), "not_found", "Well at (33, 22)");
}

#[test]
fn goto_tries_the_next_place_the_map_names() {
    let room = |x| Rect {
        x,
        y: 0,
        w: 20,
        h: 40,
    };
    let mut g = Fake::new().with(|g| {
        g.unknown.extend([room(0), room(20)]);
        g.presets.extend([(1, 77, (35, 20)), (1, 77, (5, 5))]);
        g.sight = Some(0);
        g.view.me.cell = (30, 20);
    });
    fails(&g.run("goto Hermit"), "not_found", "Hermit at (5, 5)");
    g.view.me.cell = (30, 20);
    g.unit(1, 77, Kind::Npc, "Hermit", (5, 5));
    ok(&g.run("goto Hermit"));
}

#[test]
fn a_command_stops_at_its_limit_and_when_the_character_dies() {
    let mut g = Fake::new();
    let r = g.run("goto 38 20 max 1");
    fails(&r, "limit", "not done after 1 s");
    assert_eq!(r["ticks"], HZ);
    let mut g = Fake::new().with(|g| g.foe_hits = 9);
    fails(&g.run("goto 38 20"), "died", "the character died at");
}

#[test]
fn talk_choose_and_leave() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 3, Kind::Npc, "Akara", (20, 22));
    });
    let r = g.run("talk Akara");
    ok(&r);
    assert_eq!(r["menu"], json!(["Talk", "Trade", "Cancel"]));
    fails(
        &g.run("choose gamble"),
        "not_offered",
        "the menu has: Talk, Trade, Cancel",
    );
    ok(&g.run("choose talk"));
    ok(&g.run("choose trade"));
    assert!(g.view.shop);
    ok(&g.run("leave"));
    assert!(g.view.open.is_empty());
    fails(&g.run("choose trade"), "not_offered", "no menu is open");
    g.deaf = true;
    fails(&g.run("talk Akara"), "refused", "the client asked to talk");
    g.mute = true;
    fails(&g.run("talk Akara"), "refused", "did not ask to talk");
    g.unit(1, 4, Kind::Monster, "Fallen", (12, 20));
    fails(
        &g.run("talk Fallen"),
        "not_offered",
        "not someone to talk to",
    );
}

#[test]
fn attack_until_dead_or_say_no_hit_lands() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 4, Kind::Monster, "Fallen", (30, 20));
        g.unit(1, 5, Kind::Npc, "Akara", (12, 25));
    });
    let r = g.run("attack Fallen");
    ok(&r);
    assert_eq!(r["killed"]["name"], "Fallen");
    assert!(!g.pressed, "the button is let go");
    fails(&g.run("attack Akara"), "not_offered", "not hostile");
    g.unit(1, 6, Kind::Monster, "Golem", (28, 20));
    g.immune = true;
    fails(&g.run("attack Golem"), "blocked", "its life did not change");
    assert!(!g.pressed);
}

#[test]
fn clear_kills_what_is_near_and_counts_what_is_left() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 4, Kind::Monster, "Fallen", (16, 20));
        g.unit(1, 5, Kind::Monster, "Zombie", (12, 26));
        g.unit(1, 6, Kind::Monster, "Far one", (38, 20));
    });
    let r = g.run("clear 12");
    ok(&r);
    assert_eq!(r["killed"].as_array().map(Vec::len), Some(2));
    g.immune = true;
    let r = g.run("clear 40");
    fails(&r, "blocked", "killed none; 1 still alive: Far one: no hit");
}

#[test]
fn clear_names_monsters_that_vanish_without_dying() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 4, Kind::Monster, "Fallen", (16, 20));
        g.vanishing = true;
    });
    let r = g.run("clear 12");
    let detail = "killed none; 1 left the client's sight without dying: Fallen";
    fails(&r, "not_found", detail);
}

#[test]
fn cast_picks_the_skill_first() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 4, Kind::Monster, "Fallen", (12, 20));
    });
    ok(&g.run("cast firebolt at Fallen"));
    assert_eq!(g.view.hands[0], Some(36));
    fails(
        &g.run("cast teleport"),
        "not_offered",
        "does not have `teleport`",
    );
    fails(&g.run("cast nova"), "not_offered", "do not list `nova`");
    fails(&g.run("cast frisbee"), "not_found", "no skill");
}

#[test]
fn pickup_takes_the_item_or_says_it_stays() {
    let mut g = Fake::new().with(|g| {
        g.unit(4, 7, Kind::Item, "Minor Healing Potion", (14, 22));
        g.unit(4, 8, Kind::Item, "Cap", (18, 18));
    });
    let r = g.run("pickup Minor Healing Potion");
    ok(&r);
    assert_eq!(r["changed"]["items_in"], json!(["hp1"]));
    fails(&g.run("pickup Ring"), "not_found", "there is: Cap");
    g.deaf = true;
    fails(&g.run("pickup Cap"), "refused", "it stays on the ground");
}

#[test]
fn equip_puts_the_old_item_away() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "qui", Place::Worn).at = None;
        g.item(2, "lea", Place::Pack);
    });
    let r = g.run("equip lea");
    ok(&r);
    assert_eq!(r["slot"], 3);
    let place = |g: &Fake, n: usize| g.items[n].place;
    assert_eq!((place(&g, 0), place(&g, 1)), (Place::Pack, Place::Worn));
    fails(&g.run("equip cap"), "not_found", "there is: Item qui [qui]");
    g.items[0].at = Some(Point { x: 500, y: 300 });
    fails(
        &g.run("equip qui on head"),
        "refused",
        "check its requirements",
    );
}

#[test]
fn an_item_that_does_not_arrive_was_not_taken() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "tbk", Place::Pack);
        g.unit(4, 7, Kind::Item, "Cap", (14, 22));
        g.unit(4, 8, Kind::Item, "5 Gold", (18, 18));
        g.unit(4, 9, Kind::Item, "Scroll", (16, 24));
    });
    ok(&g.run("pickup 5 Gold"));
    ok(&g.run("pickup Scroll"));
    g.mute = true;
    let r = g.run("pickup Cap");
    fails(&r, "refused", "the client did not ask for it");
    (g.mute, g.voids) = (false, true);
    fails(&g.run("pickup Cap"), "lost", "Cap is gone from the ground");
}

#[test]
fn other_gold_and_other_stacks_do_not_hide_a_lost_item() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "tbk", Place::Pack);
        g.unit(4, 7, Kind::Item, "Cap", (14, 22));
        (g.voids, g.windfall) = (true, true);
    });
    fails(&g.run("pickup Cap"), "lost", "Cap is gone from the ground");
}

#[test]
fn pickup_all_names_what_it_leaves() {
    let mut g = Fake::new().with(|g| {
        g.unit(4, 7, Kind::Item, "Cap", (12, 22));
        g.unit(4, 8, Kind::Item, "Ring", (18, 18));
        g.deaf = true;
    });
    let r = g.run("pickup *");
    fails(&r, "refused", "took none; not: Cap");
    fails(&r, "refused", "Ring: clicked, it stays");
}

#[test]
fn bought_sold_and_socketed_items_must_arrive() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "gem", Place::Pack);
        g.item(2, "crs", Place::Pack);
        g.unit(1, 3, Kind::Npc, "Akara", (12, 22));
        g.item(20, "hp1", Place::Store).price = Some(30);
        g.voids = true;
    });
    let r = g.run("put gem into crs");
    fails(&r, "lost", "Item gem is gone");
    g.run("talk Akara");
    g.run("choose trade");
    let r = g.run("buy hp1");
    fails(&r, "lost", "gold was taken for Item hp1");
    fails(&g.run("sell crs"), "lost", "no gold came for it");
}

#[test]
fn a_book_that_counts_down_late_or_opens_a_portal_was_used() {
    let book = |g: &mut Fake| {
        g.item(1, "tbk", Place::Pack).count = 20;
    };
    let mut g = Fake::new().with(book);
    let r = g.run("use tbk");
    ok(&r);
    assert_eq!(r["consumed"], true);
    let mut g = Fake::new().with(book).with(|g| g.portal = true);
    let r = g.run("use tbk");
    ok(&r);
    assert_eq!(r["portal"]["class"], 59);
}

#[test]
fn talk_takes_the_person_not_the_object_of_that_name() {
    let mut g = Fake::new().with(|g| {
        g.unit(2, 3, Kind::Object, "Jerhyn", (11, 20));
        g.unit(1, 4, Kind::Npc, "Jerhyn", (24, 22));
    });
    let r = g.run("talk Jerhyn");
    ok(&r);
    assert_eq!(g.view.npc, Some(4));
}

#[test]
fn a_foe_that_never_gets_nearer_to_death_ends_the_command() {
    let foe = |g: &mut Fake| {
        g.mending = true;
        g.unit(1, 4, Kind::Monster, "Dark One", (14, 20)).life = 100;
    };
    for line in ["attack Dark One", "clear"] {
        let mut g = Fake::new().with(foe);
        let r = g.run(line);
        fails(&r, "blocked", "no nearer to death");
        assert!(r["seconds"].as_f64().unwrap() < 90.0, "{r}");
    }
}

#[test]
fn a_used_item_must_do_something() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "tsc", Place::Pack);
        g.item(2, "isc", Place::Pack);
        g.voids = true;
    });
    fails(&g.run("use tsc"), "refused", "nothing came of it");
    let r = g.run("use isc");
    ok(&r);
    assert_eq!(r["identify"], true);
}

#[test]
fn being_hit_or_an_unsent_skill_is_no_cast() {
    let foe = |g: &mut Fake| {
        g.unit(1, 4, Kind::Monster, "Fallen", (12, 20));
    };
    for mode in [0, 4, 9, 17, 19] {
        let mut g = Fake::new().with(foe).with(|g| g.forced = Some(mode));
        let r = g.run("cast firebolt at Fallen");
        fails(&r, "refused", "the character did not start it");
    }
    let mut g = Fake::new().with(foe).with(|g| g.mute = true);
    let r = g.run("cast firebolt at Fallen");
    fails(&r, "refused", "the client did not send it");
}

#[test]
fn a_walk_that_ends_elsewhere_is_no_success() {
    let mut g = Fake::new().with(|g| g.carried = true);
    fails(&g.run("goto 25 20"), "blocked", "ended in Level 8");
}

#[test]
fn attack_ends_when_a_walled_off_target_is_out_of_sight() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 4, Kind::Monster, "Fallen", (20, 20));
        g.wall(12, 0..40);
        g.voids = true;
    });
    let r = g.run("attack Fallen");
    fails(&r, "not_found", "Fallen is out of sight");
}

#[test]
fn an_item_that_vanishes_when_worn_is_lost() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "cap", Place::Pack);
        g.voids = true;
    });
    let r = g.run("equip cap");
    fails(&r, "lost", "left the cursor and is not worn");
}

#[test]
fn choose_names_the_window_that_opened() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 3, Kind::Npc, "Akara", (12, 22));
    });
    g.run("talk Akara");
    let r = g.run("choose trade");
    assert_eq!(r["opened"], json!(["npc_shop", "inventory"]), "{r}");
}

/// Diagonal stairs three cells wide from the west half to the east half.
fn stairs() -> Fake {
    Fake::new().with(|g| {
        for x in 14..30 {
            let y = 34 - x;
            g.walls.extend(
                (0..40)
                    .filter(|c| !(y - 1..=y + 1).contains(c))
                    .map(|c| (x, c)),
            );
        }
    })
}

#[test]
fn goto_climbs_diagonal_stairs() {
    let mut g = stairs();
    ok(&g.run("goto 34 5"));
}

/// The two halves of the town with a wall between and a pair of pads.
fn pads() -> Fake {
    Fake::new().with(|g| {
        g.wall(20, 0..40);
        g.pads = vec![((15, 30), (30, 10)), ((30, 10), (15, 30))];
        g.unit(2, 5, Kind::Object, "Teleport Pad", (15, 30));
        g.unit(2, 6, Kind::Object, "Teleport Pad", (30, 10));
    })
}

#[test]
fn goto_takes_the_teleport_pads() {
    ok(&pads().run("goto 35 35"));
    let mut g = pads().with(|g| g.deaf = true);
    let r = g.run("goto 35 35");
    fails(&r, "blocked", "the character stops at");
}

#[test]
fn operate_a_pad_says_where_it_led() {
    let mut g = pads();
    let r = g.run("operate #5");
    ok(&r);
    assert_eq!(r["moved"], json!([30, 10]));
}

#[test]
fn a_walk_goes_round_what_lies_on_the_ground() {
    let mut g = Fake::new().with(|g| {
        g.unit(4, 7, Kind::Item, "Gold", (13, 20));
        g.unit(0, 8, Kind::Corpse, "corpse", (14, 22));
        g.spread = 40;
    });
    ok(&g.run("goto 15 20"));
    ok(&g.run("goto 20 24"));
    assert_eq!((g.body_clicks, g.sent.get(&0x16)), (0, None));
}

/// A gate at the end of a bridge that covers all of the bridge.
fn bridge_gate() -> Fake {
    Fake::new().with(|g| {
        for y in (0..18).chain(23..40) {
            g.walls.extend((12..32).map(|x| (x, y)));
        }
        g.wall(32, 0..40);
        g.unit(2, 5, Kind::Object, "Gate", (27, 20));
        g.wide = Some((5, 200));
        g.view.me.cell = (16, 20);
    })
}

#[test]
fn operate_clicks_an_object_that_covers_the_way_to_it() {
    let mut g = bridge_gate();
    ok(&g.run("operate #5"));
    assert_eq!(g.view.units[0].mode, 2);
}

#[test]
fn goto_clicks_past_what_covers_the_way() {
    let mut g = bridge_gate();
    g.wide = Some((5, 80));
    ok(&g.run("goto 24 20"));
    assert_eq!((g.view.units[0].mode, g.sent.get(&0x13)), (0, None));
}

#[test]
fn goto_names_what_covers_the_ground() {
    let mut g = bridge_gate();
    let r = g.run("goto 24 20");
    fails(&r, "blocked", "covered by: Gate");
}

#[test]
fn a_way_that_opens_later_is_walked() {
    let mut g = Fake::new().with(|g| g.wall(20, 0..40));
    let mut p = Player::default();
    let mut run = |g: &mut Fake, line: &str| p.run(g, &parse(line).unwrap().unwrap());
    fails(&run(&mut g, "goto 30 20"), "no_path", "no way");
    g.walls.clear();
    ok(&run(&mut g, "goto 30 20"));
}

#[test]
fn corpse_gives_the_items_back() {
    let mut g = Fake::new().with(|g| {
        g.unit(0, 8, Kind::Corpse, "corpse", (30, 20)).wears = 1;
    });
    let r = g.run("corpse");
    ok(&r);
    assert_eq!(r["back"], json!(["cap"]));
    fails(&g.run("corpse"), "not_found", "no corpse");
    let body = |g: &mut Fake| {
        g.unit(0, 8, Kind::Corpse, "corpse", (30, 20)).wears = 1;
    };
    let mut g = Fake::new().with(body).with(|g| g.voids = true);
    fails(&g.run("corpse"), "lost", "only 0 of its 1 items came back");
    let mut g = Fake::new().with(body).with(|g| g.view.units[0].wears = 2);
    fails(
        &g.run("corpse"),
        "lost",
        "only 1 of its 2 items came back: cap",
    );
    let mut g = Fake::new().with(body).with(|g| g.deaf = true);
    fails(&g.run("corpse"), "refused", "the client asked for it");
}

#[test]
fn corpse_looks_again_in_rooms_seen_before() {
    let mut g = Fake::new().with(|g| {
        g.unit(0, 8, Kind::Corpse, "corpse", (35, 30)).wears = 1;
        g.sight = Some(3);
    });
    let mut p = Player::default();
    let mut run = |g: &mut Fake, line: &str| p.run(g, &parse(line).unwrap().unwrap());
    for line in ["goto 30 20", "goto 5 20", "corpse"] {
        ok(&run(&mut g, line));
    }
    g.view.me.cell = (5, 20);
    fails(&run(&mut g, "corpse"), "not_found", "no corpse");
}

#[test]
fn corpse_goes_to_where_the_character_died() {
    let mut g = Fake::new().with(|g| {
        g.view.me.cell = (35, 30);
        g.view.me.dead = true;
        g.sight = Some(3);
    });
    let mut p = Player::default();
    p.run(&mut g, &parse("look").unwrap().unwrap());
    assert_eq!(p.fell, Some((TOWN, (35, 30))));
    (g.view.me.dead, g.view.me.cell) = (false, (5, 20));
    g.unit(0, 8, Kind::Corpse, "corpse", (35, 30)).wears = 1;
    ok(&p.run(&mut g, &parse("corpse").unwrap().unwrap()));
    assert_eq!(p.fell, None);
}

#[test]
fn corpse_is_done_when_the_walk_took_the_body() {
    let mut g = Fake::new().with(|g| {
        g.unit(0, 8, Kind::Corpse, "corpse", (30, 20)).wears = 1;
        g.sweeps = Some(8);
    });
    let r = g.run("corpse");
    ok(&r);
    assert_eq!(r["back"], json!(["cap"]));
    assert_eq!(g.body_clicks, 0);
}

#[test]
fn a_detour_out_of_sight_does_not_lose_the_target() {
    let mut g = Fake::new().with(|g| {
        g.view.me.cell = (18, 20);
        g.unit(2, 9, Kind::Object, "Well", (30, 20));
        g.wall(20, 14..40);
        for x in 12..20 {
            g.wall(x, 14..15);
        }
        g.sight = Some(3);
    });
    ok(&g.run("goto object:Well"));
}

#[test]
fn unequip_and_drop() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "cap", Place::Worn).slot = 3;
        g.item(2, "axe", Place::Pack);
    });
    ok(&g.run("unequip torso"));
    assert_eq!(g.items[0].place, Place::Pack);
    fails(&g.run("unequip torso"), "not_found", "nothing is worn");
    fails(&g.run("unequip cap"), "not_found", "no cap");
    ok(&g.run("drop axe"));
    assert_eq!(g.items.len(), 1);
    g.voids = true;
    fails(&g.run("drop cap"), "lost", "is not on the ground");
}

#[test]
fn assign_a_skill_to_a_button() {
    let mut g = Fake::new();
    ok(&g.run("assign firebolt to right"));
    assert_eq!(g.view.hands, [Some(0), Some(36)]);
    assert_eq!(g.run("assign firebolt to right")["already"], true);
    fails(
        &g.run("assign nova to left"),
        "not_offered",
        "menu does not list",
    );
    fails(
        &g.run("assign teleport to left"),
        "not_offered",
        "does not have",
    );
    g.deaf = true;
    fails(
        &g.run("assign firebolt to left"),
        "refused",
        "kept its skill",
    );
}

#[test]
fn goto_a_walled_in_unit_ends_and_is_no_success() {
    let mut g = Fake::new().with(|g| {
        g.unit(2, 9, Kind::Object, "Well", (30, 20));
        g.wall(23, 0..40);
        g.wall(37, 0..40);
    });
    let r = g.run("goto Well");
    fails(&r, "no_path", "no way next to Well at (30, 20)");
}

#[test]
fn use_from_the_belt_and_the_inventory() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "hp1", Place::Belt).slot = 2;
        g.item(2, "tsc", Place::Pack);
    });
    let r = g.run("use hp1");
    ok(&r);
    assert_eq!(r["consumed"], true);
    fails(&g.run("use hp1"), "not_found", "there is: Item tsc [tsc]");
    g.deaf = true;
    fails(&g.run("use tsc"), "refused", "the client sent no use");
}

#[test]
fn buy_and_sell_at_an_open_shop() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 3, Kind::Npc, "Akara", (12, 22));
        g.item(20, "hp1", Place::Store).price = Some(30);
        g.item(21, "aqv", Place::Store).price = Some(80);
    });
    fails(&g.run("buy hp1"), "not_offered", "no shop is open");
    fails(&g.run("sell hp1"), "not_offered", "no shop is open");
    g.run("talk Akara");
    g.run("choose trade");
    let r = g.run("buy hp1 2");
    ok(&r);
    assert_eq!(
        (&r["paid"], &r["changed"]["gold"]),
        (&json!([30, 30]), &json!(-60))
    );
    fails(
        &g.run("buy aqv"),
        "refused",
        "costs 80, the character has 40 gold",
    );
    fails(&g.run("buy tbk"), "not_offered", "Item hp1 [hp1] for 30");
    let r = g.run("sell hp1");
    ok(&r);
    assert_eq!(r["got"], 7);
    fails(&g.run("sell cap"), "not_found", "no cap");
    g.deaf = true;
    fails(&g.run("buy hp1"), "refused", "no gold was taken");
}

#[test]
fn waypoint_travels_only_where_it_is_known() {
    let mut g = Fake::new().with(|g| {
        g.unit(2, 9, Kind::Object, "Waypoint", (20, 20));
    });
    fails(
        &g.run("waypoint Cave"),
        "not_offered",
        "the waypoint of Cave is not known",
    );
    fails(&g.run("waypoint Far"), "not_offered", "known: Moor");
    let r = g.run("waypoint Moor");
    ok(&r);
    assert_eq!(g.view.me.level, MOOR);
}

#[test]
fn operate_an_object_or_say_nothing_changed() {
    let mut g = Fake::new().with(|g| {
        g.unit(2, 9, Kind::Object, "Chest", (20, 20));
        g.unit(1, 3, Kind::Npc, "Akara", (14, 24));
    });
    let r = g.run("operate Chest");
    ok(&r);
    assert_eq!(r["mode"], json!([0, 2]));
    fails(&g.run("operate Akara"), "not_offered", "not an object");
    g.deaf = true;
    fails(
        &g.run("operate Chest"),
        "refused",
        "no window, no menu, no mode change, no level change",
    );
}

fn orifice(needs_item: bool) -> Fake {
    Fake::new().with(|g| {
        let panel = panel::SOCKET;
        g.unit(2, 9, Kind::Object, "Orifice", (14, 20)).opens = Some(Opens { panel, needs_item });
        g.item(1, "hst", Place::Pack);
        g.item(2, "cap", Place::Pack);
    })
}

#[test]
fn operate_names_the_window_or_blames_the_game() {
    let mut g = orifice(true);
    let r = g.run("operate Orifice");
    ok(&r);
    assert_eq!(r["opened"], json!(["socket", "inventory"]));
    let mut g = orifice(true).with(|g| g.windowless = true);
    let r = g.run("operate Orifice");
    fails(&r, "no_panel", "the server asked the client to open it");
    fails(&r, "no_panel", "object mode 0 -> 2");
    let mut g = orifice(true).with(|g| g.deaf = true);
    let r = g.run("operate Orifice");
    fails(&r, "refused", "for a character with the item it takes");
    let mut g = orifice(false).with(|g| g.deaf = true);
    let r = g.run("operate Orifice");
    fails(&r, "no_panel", "game fault: Orifice opens `socket`");
    assert_eq!(g.sent[&0x13], 3, "tried like any object");
}

#[test]
fn operate_does_not_blame_the_game_for_an_unsent_or_cut_off_use() {
    let mut g = orifice(false).with(|g| g.mute = true);
    let r = g.run("operate Orifice");
    fails(&r, "refused", "the client sent no use of it");
    let mut g = orifice(false).with(|g| (g.deaf, g.shoved) = (true, Some((30, 30))));
    let r = g.run("operate Orifice");
    fails(&r, "refused", "away from it");
}

#[test]
fn operate_needs_a_sent_use() {
    let mut g = Fake::new().with(|g| {
        g.unit(2, 9, Kind::Object, "Chest", (14, 20));
        (g.mute, g.restless) = (true, true);
    });
    let r = g.run("operate Chest");
    fails(&r, "refused", "changed, but the client sent no use of it");
}

#[test]
fn an_object_that_moves_without_its_item_is_no_game_fault() {
    let mut g = orifice(true).with(|g| g.items.clear());
    let r = g.run("operate Orifice");
    fails(&r, "refused", "for a character with the item it takes");
    fails(&r, "refused", "object mode 0 -> 2");
}

#[test]
fn put_and_press_in_the_item_window() {
    let mut g = orifice(true);
    fails(&g.run("put hst"), "not_offered", "no window that takes");
    fails(&g.run("press confirm"), "not_offered", "no window is open");
    ok(&g.run("operate Orifice"));
    fails(&g.run("press insert"), "not_offered", "`put ITEM` first");
    fails(&g.run("put cap"), "refused", "does not take Item cap");
    assert_eq!(g.items[1].place, Place::Pack);
    let r = g.run("put hst");
    ok(&r);
    assert_eq!(r["into"], "socket");
    fails(&g.run("put cap"), "not_offered", "holding an item");
    fails(
        &g.run("press dance"),
        "not_offered",
        "socket.ok, socket.close",
    );
    g.deaf = true;
    fails(
        &g.run("press insert"),
        "refused",
        "nothing visible happened",
    );
    g.deaf = false;
    let r = g.run("press insert");
    ok(&r);
    assert_eq!(r["changed"]["items_out"], json!(["hst"]));
    assert_eq!(r["closed"], json!(["socket", "inventory"]));
}

#[test]
fn the_cube_takes_items_and_gives_the_result() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "box", Place::Pack).size = (2, 1);
        g.item(2, "msf", Place::Pack);
        g.item(3, "vip", Place::Pack);
    });
    let r = g.run("use box");
    ok(&r);
    assert_eq!(r["opened"], json!(["cube"]));
    ok(&g.run("put msf"));
    fails(&g.run("press transmute"), "refused", "nothing visible");
    assert_eq!(g.run("put vip")["into"], "cube");
    ok(&g.run("press transmute"));
    let r = g.run("put hst into inventory");
    ok(&r);
    assert_eq!(r["into"], "inventory");
    let r = g.run("press close");
    assert_eq!(r["closed"], json!(["cube"]), "{r}");
}

#[test]
fn put_a_gem_into_an_item() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "gem", Place::Pack);
        g.item(2, "crs", Place::Pack);
        g.item(3, "cap", Place::Pack);
    });
    fails(
        &g.run("put gem into cap"),
        "refused",
        "does not take Item gem",
    );
    assert_eq!(g.items[0].place, Place::Pack);
    ok(&g.run("put gem into crs"));
    assert_eq!(g.items.len(), 2);
}

#[test]
fn an_item_that_is_not_lifted_names_the_open_windows() {
    let mut g = Fake::new().with(|g| {
        g.item(1, "cap", Place::Pack);
        g.deaf = true;
    });
    fails(
        &g.run("equip cap"),
        "refused",
        "did not ask for it; open: inventory",
    );
}

#[test]
fn learn_and_spend_until_the_points_run_out() {
    let mut g = Fake::new();
    ok(&g.run("learn nova"));
    fails(&g.run("learn nova"), "refused", "no skill points left");
    g.view.me.skill_points = 1;
    fails(&g.run("learn teleport"), "not_offered", "does not offer");
    ok(&g.run("spend strength 2"));
    fails(&g.run("spend strength"), "refused", "no stat points left");
}

#[test]
fn wait_for_a_time_or_a_check() {
    let mut g = Fake::new();
    let r = g.run("wait 2");
    ok(&r);
    assert_eq!(r["ticks"], 2 * HZ);
    ok(&g.run("wait until hud.gold >= 70"));
    fails(
        &g.run("wait until hud.gold < 0 max 1"),
        "limit",
        "`hud.gold < 0` is",
    );
}

#[test]
fn look_says_what_is_there() {
    let mut g = Fake::new().with(|g| {
        g.unit(1, 3, Kind::Npc, "Akara", (14, 24));
        g.item(1, "hp1", Place::Belt);
    });
    let r = g.run("look");
    let text = r["text"].as_str().unwrap_or_default();
    assert!(text.starts_with("Town (1) at 10,20. Life 50/50"), "{text}");
    assert!(text.contains("People: Akara 4 away at 14,24."), "{text}");
    assert!(text.contains("Belt: Item hp1 [hp1]."), "{text}");
    assert!(text.contains("Open: none. Cursor: empty."), "{text}");
    assert_eq!(r["cursor"], Value::Null);
    g.view.open.extend([panel::SOCKET, 0x0A]);
    g.view.slot = Some(Slot::Empty);
    g.item(2, "hst", Place::Cursor);
    let r = g.run("look");
    let text = r["text"].as_str().unwrap_or_default();
    let want = "Open: socket. The item window is empty. Cursor: Item hst [hst].";
    assert!(text.contains(want), "{text}");
    assert_eq!(
        (&r["open"], &r["cursor"]["code"]),
        (&json!(["socket"]), &json!("hst"))
    );
}

#[test]
fn experience_over_the_signed_range_is_counted_right() {
    let mut a = (Fake::new().view, Vec::new());
    let mut b = a.clone();
    (a.0.me.exp, b.0.me.exp) = (0, 3_520_485_254);
    assert_eq!(changed(&a, &b)["exp"], 3_520_485_254_i64);
}

#[test]
fn dev_help_is_only_for_strength() {
    let mut g = Fake::new();
    let r = g.run("dev level 30");
    ok(&r);
    assert_eq!(r["changed"]["clvl"], 1);
    for bad in [
        "warp 5",
        "waypoints",
        "kill all",
        "god",
        "town 2",
        "speed 100",
    ] {
        let r = parse(&format!("dev {bad}")).expect("a player command");
        assert!(r.is_err(), "{bad}");
    }
}

#[test]
fn lines_parse_or_say_what_is_missing() {
    let cmd = |l: &str| parse(l).expect("a player command").expect("parses");
    assert_eq!(cmd("goto 10 20").cmd, Cmd::GotoPoint(10, 20));
    assert_eq!(
        cmd("goto level Cold Plains").cmd,
        Cmd::GotoLevel("Cold Plains".into())
    );
    assert_eq!(cmd("wait 3 max 9").max, Some(9));
    for word in ["corpse", "clear", "look", "leave"] {
        assert_eq!(cmd(&format!("{word} max 30")).max, Some(30), "{word}");
    }
    let Cmd::Attack { target, skill } = cmd("attack monster:156 with Double Swing").cmd else {
        panic!("attack");
    };
    assert_eq!(
        (target.kind, target.what),
        (Some(Kind::Monster), parse::What::Class(156))
    );
    assert_eq!(skill.as_deref(), Some("Double Swing"));
    for bad in [
        "goto",
        "talk",
        "choose",
        "leave now",
        "attack",
        "attack x with",
        "cast",
        "cast x at",
        "pickup",
        "equip cap on nose",
        "use",
        "buy",
        "sell",
        "waypoint",
        "operate",
        "learn",
        "spend luck 3",
        "wait",
        "wait soon",
        "wait until",
        "look up",
        "put",
        "put gem into",
        "press",
        "corpse now",
        "unequip",
        "drop",
        "assign firebolt",
        "assign firebolt to foot",
        "dev",
        "goto a max b",
        "corpse max",
        "attack fish:3",
        "attack #x",
    ] {
        assert!(parse(bad).expect("a player command").is_err(), "{bad}");
    }
    assert!(parse("state").is_none());
    assert!(parse("press L 10 20").is_none());
}

#[test]
fn a_unit_in_a_doorway_does_not_close_it_for_good() {
    let room = Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 10,
    };
    let mut cells = vec![nav::FREE; 300];
    for y in 0..10 {
        if !(3..=6).contains(&y) {
            cells[y * 30 + 15] = nav::WALL;
        }
    }
    cells[4 * 30 + 15] = nav::UNIT;
    let level = |grid| {
        vec![LevelMap {
            id: 1,
            rect: room,
            rooms: vec![Room {
                level: 1,
                rect: room,
                grid,
                exits: Vec::new(),
                presets: Vec::new(),
                pads: Vec::new(),
            }],
        }]
    };
    let mut nav = Nav::default();
    let seen = level(Some((room, cells)));
    nav.learn(&seen);
    let goal = Goal::Near((25, 5), 0);
    let path = |l: &[LevelMap]| nav.grid(l, &[]).path((5, 5), &goal);
    assert!(path(&seen).is_some());
    let later = nav.grid(&level(None), &[]);
    assert_eq!(later.at((15, 4)), nav::FREE);
    assert_eq!(later.at((15, 0)), nav::WALL);
}

#[test]
fn a_worker_runs_the_command_and_hands_back_its_memory() {
    use super::remote::{start, Ask};
    let mut g = Fake::new();
    let line = parse("goto 20 20")
        .expect("a player command")
        .expect("parses");
    let asks = start(Player::default(), line, HZ).expect("a thread");
    let reply = loop {
        match asks.recv().expect("the worker lives") {
            Ask::Do(job) => job(&mut g),
            Ask::Tick(n, done) => done.send(g.tick(n)).expect("the worker waits"),
            Ask::Done(end) => break end.1,
        }
    };
    ok(&reply);
    assert_eq!(reply["ticks"], g.ticks);
}

#[test]
fn clear_skips_unreachable_foe_at_distance_four_without_recursing() {
    let mut g = Fake::new().with(|g| {
        g.view.me.cell = (12, 12);
        for x in 0..40 {
            g.walls.insert((x, 10));
        }
        g.unit(1, 218, Kind::Monster, "Storm Caster", (14, 8));
        g.tough.push(218);
        g.unit(1, 243, Kind::Monster, "Lord De Seis", (12, 18));
    });
    let r = g.run("clear 40 max 60");
    fails(&r, "blocked", "Lord De Seis");
    assert!(
        g.view.units.iter().any(|u| u.key.guid == 243 && u.dead),
        "reachable boss must be killed: {r}"
    );
}

#[test]
fn goto_waits_past_busy_mode_instead_of_stalling_on_nearby_foe() {
    let mut g = Fake::new().with(|g| {
        g.view.me.cell = (12, 12);
        g.view.me.mode = 7;
        g.busy_ticks = 6;
        for x in 0..40 {
            g.walls.insert((x, 10));
        }
        g.unit(1, 218, Kind::Monster, "Storm Caster", (14, 8));
        g.tough.push(218);
    });
    let r = g.run("goto 12 20 max 30");
    ok(&r);
    assert!(nav::distance(g.view.me.cell, (12, 20)) <= 2, "{r}");
}

#[test]
fn goto_opens_a_door_without_fighting_foes_behind_it() {
    let mut g = jammed_door(false).with(|g| {
        g.jammed = false;
        for n in 0..3 {
            g.unit(
                1,
                20 + n,
                Kind::Monster,
                "Black Locusts",
                (17, 19 + n as i32),
            );
            g.tough.push(20 + n);
        }
    });
    let r = g.run("goto 25 20 max 30");
    ok(&r);
    assert!(g.doors.is_empty(), "{r}");
}
