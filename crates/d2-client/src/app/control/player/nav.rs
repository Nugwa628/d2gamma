//! Path-finding of the player commands: the rooms seen so far as one grid,
//! and the way through it for a player's footprint.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use super::{LevelMap, Link};

pub type Cell = (i32, i32);

/// Cells of a room grid.
pub const WALL: u8 = b'#';
pub const DOOR: u8 = b'D';
/// A unit stands there now.
pub const UNIT: u8 = b'u';
pub const FREE: u8 = b'.';
/// A room that is not streamed in yet.
pub const UNKNOWN: u8 = b'?';

const STRAIGHT: u32 = 10;
const DIAGONAL: u32 = 14;
/// What a teleport pad costs, and how near it the character uses it.
const PAD: u32 = 50;
pub const PAD_REACH: i32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn contains(&self, (x, y): Cell) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    pub fn centre(&self) -> Cell {
        (self.x + self.w / 2, self.y + self.h / 2)
    }

    /// Cells from `c` to the nearest cell inside.
    pub fn distance(&self, (x, y): Cell) -> i32 {
        let gap = |v: i32, lo: i32, n: i32| (lo - v).max(v - (lo + n - 1)).max(0);
        gap(x, self.x, self.w).max(gap(y, self.y, self.h))
    }

    /// The rectangle `n` cells smaller on each side.
    pub fn shrunk(&self, n: i32) -> Rect {
        let n = n.min((self.w - 1) / 2).min((self.h - 1) / 2).max(0);
        Rect {
            x: self.x + n,
            y: self.y + n,
            w: self.w - 2 * n,
            h: self.h - 2 * n,
        }
    }

    /// Whether the two rectangles share a border or overlap.
    pub fn touches(&self, o: &Rect) -> bool {
        let gap = |a: i32, an: i32, b: i32, bn: i32| (b - (a + an)).max(a - (b + bn));
        let (gx, gy) = (gap(self.x, self.w, o.x, o.w), gap(self.y, self.h, o.y, o.h));
        gx <= 0 && gy <= 0 && (gx < 0 || gy < 0)
    }
}

pub fn distance(a: Cell, b: Cell) -> i32 {
    (a.0 - b.0).abs().max((a.1 - b.1).abs())
}

/// Where a walk ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Near(Cell, i32),
    Inside(Rect),
}

impl Goal {
    pub fn met(&self, c: Cell) -> bool {
        self.left(c) == 0
    }

    /// Cells still to go, as the crow flies.
    fn left(&self, c: Cell) -> i32 {
        match self {
            Goal::Near(to, reach) => (distance(c, *to) - reach).max(0),
            Goal::Inside(r) => r.distance(c),
        }
    }
}

/// The collision of a few levels as one grid.
pub struct Grid {
    rect: Rect,
    cells: Vec<u8>,
    /// Teleport pads: where one stands and the cell it leads to.
    pads: Vec<(Cell, Cell)>,
}

impl Grid {
    fn new(rect: Rect) -> Grid {
        Grid {
            rect,
            cells: vec![WALL; (rect.w.max(0) * rect.h.max(0)) as usize],
            pads: Vec::new(),
        }
    }

    fn index(&self, c: Cell) -> Option<usize> {
        self.rect
            .contains(c)
            .then(|| ((c.1 - self.rect.y) * self.rect.w + c.0 - self.rect.x) as usize)
    }

    fn fill(&mut self, r: Rect, cell: impl Fn(usize) -> u8) {
        for y in 0..r.h {
            for x in 0..r.w {
                if let Some(i) = self.index((r.x + x, r.y + y)) {
                    self.cells[i] = cell((y * r.w + x) as usize);
                }
            }
        }
    }

    /// Makes the door cells within `n` of `at` a wall.
    pub fn bar(&mut self, at: Cell, n: i32) {
        for y in at.1 - n..=at.1 + n {
            for x in at.0 - n..=at.0 + n {
                if let Some(i) = self.index((x, y)).filter(|&i| self.cells[i] == DOOR) {
                    self.cells[i] = WALL;
                }
            }
        }
    }

    pub fn at(&self, c: Cell) -> u8 {
        self.index(c).map_or(WALL, |i| self.cells[i])
    }

    /// The player's footprint on `c`: its centre and the four cells beside it.
    fn footprint(&self, c: Cell) -> [u8; 5] {
        let (x, y) = c;
        [c, (x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)].map(|c| self.at(c))
    }

    /// What a step onto `c` costs on top of its length; `None`: a wall.
    fn toll(&self, c: Cell, from: Cell) -> Option<u32> {
        let f = self.footprint(c);
        if distance(c, from) <= 2 {
            return (f[0] != WALL).then_some(0);
        }
        if f.contains(&WALL) {
            return None;
        }
        Some(f.iter().fold(0, |t, &m| {
            t.max(match m {
                DOOR => 60,
                UNIT => 80,
                UNKNOWN => 2,
                _ => 0,
            })
        }))
    }

    /// Adds the pads `(from, to)`; the way goes on from the nearest cell to
    /// `to` that has room for the character.
    fn add_pads(&mut self, pads: &[(Cell, Cell)]) {
        for &(from, to) in pads {
            let around = (-4..=4).flat_map(|y| (-4..=4).map(move |x| (to.0 + x, to.1 + y)));
            let land = around
                .filter(|&c| self.toll(c, from).is_some())
                .min_by_key(|&c| (distance(c, to), c));
            self.pads.extend(land.map(|l| (from, l)));
        }
    }

    /// The first pad on `path`: the step that uses it, and where it stands.
    pub fn pad_on(&self, path: &[Cell]) -> Option<(usize, Cell)> {
        let far = |w: &[Cell]| distance(w[0], w[1]) > 1;
        let i = path.windows(2).position(far)?;
        let uses = |p: &&(Cell, Cell)| p.1 == path[i + 1] && distance(p.0, path[i]) <= PAD_REACH;
        self.pads.iter().find(uses).map(|p| (i, p.0))
    }

    /// The least still to go from each pad's end, over other pads too.
    fn pad_ends(&self, goal: &Goal) -> Vec<i32> {
        let mut left: Vec<i32> = self.pads.iter().map(|p| goal.left(p.1)).collect();
        for _ in 0..self.pads.len() {
            for i in 0..left.len() {
                let on = self.pads.iter().zip(&left);
                let best = on.map(|(q, l)| (distance(self.pads[i].1, q.0) - PAD_REACH).max(0) + l);
                left[i] = best.min().unwrap_or(left[i]).min(left[i]);
            }
        }
        left
    }

    /// The cheapest way from `from` to `goal`, `from` first.
    pub fn path(&self, from: Cell, goal: &Goal) -> Option<Vec<Cell>> {
        let start = self.index(from)?;
        let mut cost = vec![u32::MAX; self.cells.len()];
        let mut back = vec![u32::MAX; self.cells.len()];
        let mut open = BinaryHeap::new();
        let ends = self.pad_ends(goal);
        let estimate = |c: Cell| {
            let pads = self.pads.iter().zip(&ends);
            let over = pads.map(|(p, l)| (distance(c, p.0) - PAD_REACH).max(0) + l);
            over.fold(goal.left(c), i32::min) as u32 * STRAIGHT
        };
        cost[start] = 0;
        open.push(Reverse((estimate(from), start)));
        while let Some(Reverse((f, i))) = open.pop() {
            let c = (
                self.rect.x + i as i32 % self.rect.w,
                self.rect.y + i as i32 / self.rect.w,
            );
            if f > cost[i].saturating_add(estimate(c)) {
                continue;
            }
            if goal.met(c) {
                let mut way = vec![c];
                let mut at = i;
                while at != start {
                    at = back[at] as usize;
                    way.push((
                        self.rect.x + at as i32 % self.rect.w,
                        self.rect.y + at as i32 / self.rect.w,
                    ));
                }
                way.reverse();
                return Some(way);
            }
            for (dx, dy) in NEIGHBOURS {
                let n = (c.0 + dx, c.1 + dy);
                let (Some(j), Some(toll)) = (self.index(n), self.toll(n, from)) else {
                    continue;
                };
                let diagonal = dx != 0 && dy != 0;
                // The two cells beside the step; the character's own room
                // counts only where it stands.
                if diagonal && (self.at((n.0, c.1)) == WALL || self.at((c.0, n.1)) == WALL) {
                    continue;
                }
                let g = cost[i] + toll + if diagonal { DIAGONAL } else { STRAIGHT };
                if g < cost[j] {
                    cost[j] = g;
                    back[j] = i as u32;
                    open.push(Reverse((g + estimate(n), j)));
                }
            }
            for &(_, to) in self.pads.iter().filter(|p| distance(p.0, c) <= PAD_REACH) {
                let Some(j) = self.index(to) else { continue };
                let g = cost[i] + PAD;
                if g < cost[j] {
                    cost[j] = g;
                    back[j] = i as u32;
                    open.push(Reverse((g + estimate(to), j)));
                }
            }
        }
        None
    }

    /// Whether a straight walk from `a` to `b` meets no wall, door or unit.
    pub fn clear(&self, a: Cell, b: Cell) -> bool {
        let n = distance(a, b).max(1);
        (1..=n).all(|i| {
            let step = |p: i32, q: i32| p + ((q - p) * i * 2 + (q - p).signum() * n) / (2 * n);
            let c = (step(a.0, b.0), step(a.1, b.1));
            self.toll(c, a).is_some_and(|t| t <= 2)
        })
    }
}

const NEIGHBOURS: [Cell; 8] = [
    (0, 1),
    (1, 0),
    (0, -1),
    (-1, 0),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
];

type SeenRoom = (Rect, Vec<u8>);

/// The rooms seen so far, by level and room.
#[derive(Default)]
pub struct Nav {
    seen: BTreeMap<(u32, Rect), SeenRoom>,
}

impl Nav {
    /// Keeps the collision of the rooms that are streamed in.
    pub fn learn(&mut self, levels: &[LevelMap]) {
        for r in levels.iter().flat_map(|l| &l.rooms) {
            if let Some(g) = &r.grid {
                self.seen.insert((r.level, r.rect), g.clone());
            }
        }
    }

    /// How many rooms were seen so far.
    pub fn rooms(&self) -> usize {
        self.seen.len()
    }

    pub fn knows(&self, level: u32, room: Rect) -> bool {
        self.seen.contains_key(&(level, room))
    }

    /// The grid of `levels`; `shut`: cells found impassable on the way.
    pub fn grid(&self, levels: &[LevelMap], shut: &[Cell]) -> Grid {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for r in levels.iter().map(|l| l.rect) {
            (x0, y0) = (x0.min(r.x), y0.min(r.y));
            (x1, y1) = (x1.max(r.x + r.w), y1.max(r.y + r.h));
        }
        if x0 > x1 {
            return Grid::new(Rect::default());
        }
        let mut g = Grid::new(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        });
        for l in levels {
            if l.rooms.is_empty() {
                g.fill(l.rect, |_| UNKNOWN);
            }
            for r in &l.rooms {
                match (&r.grid, self.seen.get(&(r.level, r.rect))) {
                    (Some((rect, cells)), _) => g.fill(*rect, |i| cells[i]),
                    (None, Some((rect, cells))) => g.fill(*rect, |i| match cells[i] {
                        UNIT => FREE,
                        c => c,
                    }),
                    (None, None) => g.fill(r.rect, |_| UNKNOWN),
                }
            }
        }
        for &c in shut {
            if let Some(i) = g.index(c) {
                g.cells[i] = WALL;
            }
        }
        for r in levels.iter().flat_map(|l| &l.rooms) {
            g.add_pads(&r.pads);
        }
        g
    }
}

/// The levels from `from` to `to`, both included, over `links` without `shut`.
pub fn route(links: &[Link], from: u32, to: u32, shut: &[(u32, u32)]) -> Option<Vec<u32>> {
    let mut back = BTreeMap::from([(from, from)]);
    let mut open = VecDeque::from([from]);
    while let Some(l) = open.pop_front() {
        if l == to {
            let mut way = vec![to];
            while way[way.len() - 1] != from {
                way.push(back[&way[way.len() - 1]]);
            }
            way.reverse();
            return Some(way);
        }
        for k in links
            .iter()
            .filter(|k| k.from == l && !shut.contains(&(k.from, k.to)))
        {
            back.entry(k.to).or_insert_with(|| {
                open.push_back(k.to);
                l
            });
        }
    }
    None
}
