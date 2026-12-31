//! The draw order's map-tile feed from the client DRLG: the
//! near-room array of the local player's active room (its adjacency array),
//! per room the tile rectangle, sub-tile origin, the three
//! record arrays of its tile data with each record's DT1 header fields
//! (the entry identity: roof height, height) and coordinate
//! record, and the room's unit list in the
//! client's list order.
//!
//! The draw writes record flags (0x20000, the fade bits) and fade bytes
//! back into the records, where they persist between frames: [`MapState`]
//! keeps them per (room, array, record) while the room stays active, and
//! the units' flag 0x10000000 and flag-ex 0x80 per unit while it lives
//! (the sight test of frame N gates the shadow
//! entry of frame N + 1). The
//! fill's Y sort of each room's unit list
//! persists in the client's list: [`MapState::take_unit_orders`] hands
//! the sorted orders to the bridge.

use std::collections::BTreeMap;

use crate::bridge::drlg::DrlgRoomId;
use crate::bridge::world::{ClientWorld, LevelRow, UnitKey};
use crate::bridge::ClientUnit;
use crate::rules::draw_order::{
    Dt1Facts, Fade, LevelFacts, Logical, NearRooms, Room, RoomUnit, TileArray, TileRecord,
    TileRect, UnitFacts, REC_DRAWN, REC_FADED_OUT, REC_HIDDEN, UNIT_DRAWN, UNIT_EX_VISIBLE,
};

use super::ViewError;

const SPEC: &str = "render/draw-order.md";
const PERSISTENT_DRAW_FLAGS: u32 =
    REC_FADED_OUT | REC_DRAWN | crate::ui::automap::place::REC_AUTOMAP;

/// A record's DT1 entry: the file's path and the tile index in file order
/// (the entry identity), the key of its block data.
pub type Dt1Entry = (Vec<u8>, u32);

/// The draw state of one record that persists between frames: flags
/// (+0x14) and fade bytes (+0x24…+0x2C).
type DrawState = (u32, Fade);

/// The map part of the model feed: the frame's near rooms and the draw
/// state the records keep between frames.
#[derive(Debug, Clone, Default)]
pub struct MapState {
    /// The bridge frame the near rooms were built for.
    stamp: Option<u64>,
    near: Option<NearRooms>,
    /// The DRLG room of each near room, array order.
    rooms: Vec<DrlgRoomId>,
    /// Per near room, per array (wall, floor, shadow), per record: its
    /// DT1 entry.
    entries: Vec<[Vec<Dt1Entry>; 3]>,
    draw: BTreeMap<(DrlgRoomId, u8, usize), DrawState>,
    /// The client DRLG the draw state belongs to: its act and init seed
    /// ([`Self::drlg_key`]). Room slots are reused by a new act's DRLG,
    /// so a change drops the draw state.
    drlg: Option<(u8, u32)>,
    /// The unit bits the order writes and the next frame reads:
    /// flag 0x10000000 and flag-ex 0x80 of
    /// each unit, as the last frame left them.
    unit_draw: BTreeMap<UnitKey, (u32, u32)>,
    /// The DT1 entry of the act's edge floor record,
    /// `None` in acts IV and V.
    edge: Option<Dt1Entry>,
    /// How many of the client DRLG's automap callback rooms
    /// (`Drlg::automap_rooms`) were handed out ([`Self::automap_rooms`]);
    /// reset with the DRLG.
    automap_taken: usize,
    drlg_rooms_built: Option<u32>,
    entries_gen: u64,
}

fn array_slot(a: TileArray) -> u8 {
    match a {
        TileArray::Wall => 0,
        TileArray::Floor => 1,
        TileArray::Shadow => 2,
        TileArray::Edge => 3,
    }
}

fn unresolved(what: &'static str, message: String) -> ViewError {
    ViewError::Unresolved {
        what,
        spec: SPEC,
        message,
    }
}

fn drlg_tile_counts(d: &d2_sim::drlg::Drlg, id: DrlgRoomId) -> [usize; 3] {
    d.room(id).tiles().map_or([0, 0, 0], |t| {
        [t.walls.len(), t.floors.len(), t.shadows.len()]
    })
}

fn room_tile_counts(room: &Room) -> [usize; 3] {
    [room.walls.len(), room.floors.len(), room.shadows.len()]
}

fn room_matches(d: &d2_sim::drlg::Drlg, id: DrlgRoomId, room: &Room) -> bool {
    let Some(a) = d.active_room(id) else {
        return false;
    };
    let r = d.room(id);
    room.level == d.level(r.level).id
        && room.tiles
            == TileRect {
                x: r.rect.x,
                y: r.rect.y,
                w: r.rect.w,
                h: r.rect.h,
            }
        && room.subtile_origin == (a.subtiles.x, a.subtiles.y)
        && drlg_tile_counts(d, id) == room_tile_counts(room)
}

fn sync_hidden(d: &d2_sim::drlg::Drlg, id: DrlgRoomId, room: &mut Room) {
    let Some(t) = d.room(id).tiles() else {
        return;
    };
    for (dst, src) in room.walls.iter_mut().zip(&t.walls) {
        dst.flags = (dst.flags & !REC_HIDDEN) | (src.flags & REC_HIDDEN);
    }
    for (dst, src) in room.floors.iter_mut().zip(&t.floors) {
        dst.flags = (dst.flags & !REC_HIDDEN) | (src.flags & REC_HIDDEN);
    }
    for (dst, src) in room.shadows.iter_mut().zip(&t.shadows) {
        dst.flags = (dst.flags & !REC_HIDDEN) | (src.flags & REC_HIDDEN);
    }
}

fn save_room_tiles_into(
    draw: &mut BTreeMap<(DrlgRoomId, u8, usize), DrawState>,
    id: DrlgRoomId,
    room: &Room,
) {
    for (array, recs) in [
        (TileArray::Wall, &room.walls),
        (TileArray::Floor, &room.floors),
        (TileArray::Shadow, &room.shadows),
    ] {
        let slot = array_slot(array);
        for (i, r) in recs.iter().enumerate() {
            draw.insert((id, slot, i), (r.flags, r.fade));
        }
    }
}

fn populate_room_units(
    unit_draw: &BTreeMap<UnitKey, (u32, u32)>,
    world: &ClientWorld,
    id: DrlgRoomId,
    facts: &impl Fn(&ClientUnit) -> Result<UnitFacts, ViewError>,
    out: &mut Vec<RoomUnit>,
) -> Result<(), ViewError> {
    out.clear();
    for &key in world.room_units.list(id) {
        let unit = world.view_unit(&key).ok_or_else(|| {
            unresolved(
                "room unit list",
                format!("unit {key:?} listed but not in the model"),
            )
        })?;
        let mut f = facts(&unit)?;
        if let Some(&(flags, ex)) = unit_draw.get(&key) {
            f.flags = f.flags & !UNIT_DRAWN | flags;
            f.flag_ex = f.flag_ex & !UNIT_EX_VISIBLE | ex;
        }
        out.push(RoomUnit { key, facts: f });
    }
    Ok(())
}

fn edge_record(t: &crate::bridge::drlg::EdgeTile) -> TileRecord {
    TileRecord {
        tile: (0, 0),
        flags: 0,
        ty: 0,
        dt1: Dt1Facts {
            orientation: t.info.orientation,
            main: t.info.main,
            sub: t.info.sub,
            roof_height: i32::from(t.info.roof_height),
            height: t.info.height,
            material: t.info.material,
            light_direction: t.info.light_direction,
        },
        fade: Fade::OPAQUE,
        logical: None,
    }
}

impl MapState {
    /// The near rooms of the frame `world.frames`, built once per bridge
    /// frame (the order mutates them during the frame). `None`: no client
    /// DRLG or the local player has no room (no map).
    pub fn near_rooms(
        &mut self,
        world: &ClientWorld,
        levels: Option<&[LevelRow]>,
        facts: impl Fn(&ClientUnit) -> Result<UnitFacts, ViewError>,
    ) -> Result<Option<&mut NearRooms>, ViewError> {
        if self.stamp != Some(world.frames) {
            let key = Self::drlg_key(world);
            if key != self.drlg {
                self.reset_drlg(key);
            }
            // The perf report: a rebuild that brings in another set of near
            // rooms (walking into new rooms, a warp) is a `room` event.
            let perf =
                d2_server::perf::enabled().then(|| (std::time::Instant::now(), self.rooms.clone()));
            self.rebuild(world, levels, facts)?;
            if let Some((t0, old)) = perf {
                if old != self.rooms {
                    d2_server::perf::span_since("room", t0);
                }
            }
            self.stamp = Some(world.frames);
        }
        Ok(self.near.as_mut())
    }

    pub fn entries_gen(&self) -> u64 {
        self.entries_gen
    }

    pub fn iter_entries(&self) -> impl Iterator<Item = &Dt1Entry> {
        self.entries
            .iter()
            .flat_map(|arrays| arrays.iter().flat_map(|recs| recs.iter()))
            .chain(self.edge.iter())
    }

    fn reset_drlg(&mut self, key: Option<(u8, u32)>) {
        self.near = None;
        self.rooms.clear();
        self.entries.clear();
        self.edge = None;
        self.draw.clear();
        self.drlg = key;
        self.automap_taken = 0;
        self.drlg_rooms_built = None;
        self.entries_gen = self.entries_gen.wrapping_add(1);
    }

    fn clear_near(&mut self) {
        let had = self.near.is_some() || !self.rooms.is_empty() || self.edge.is_some();
        self.near = None;
        self.rooms.clear();
        self.entries.clear();
        self.edge = None;
        self.drlg_rooms_built = None;
        if had {
            self.entries_gen = self.entries_gen.wrapping_add(1);
        }
    }

    /// The identity of the model's client DRLG: (act, init seed).
    fn drlg_key(world: &ClientWorld) -> Option<(u8, u32)> {
        world.drlg.as_ref().map(|d| (d.drlg.act, d.drlg.init_seed))
    }

    /// The DT1 entry of a record of near room `room`.
    pub fn entry(&self, room: usize, array: TileArray, record: usize) -> Option<&Dt1Entry> {
        if array == TileArray::Edge {
            return self.edge.as_ref();
        }
        self.entries
            .get(room)?
            .get(usize::from(array_slot(array)))?
            .get(record)
    }

    /// The DRLG room of near room `room`.
    pub fn room(&self, room: usize) -> Option<DrlgRoomId> {
        self.rooms.get(room).copied()
    }

    /// The unit lists the frame's fill sorted,
    /// for the client's lists; each is handed over once.
    pub fn take_unit_orders(&mut self) -> Vec<(DrlgRoomId, Vec<UnitKey>)> {
        let Some(near) = self.near.as_mut() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (ri, room) in near.rooms.iter_mut().enumerate() {
            if room.units_sorted {
                room.units_sorted = false;
                out.push((self.rooms[ri], room.units.iter().map(|u| u.key).collect()));
            }
        }
        out
    }

    /// Sets flag 0x10000000 only when
    /// the unit draw returns nonzero. The order set it for
    /// every unit it listed; the units of `keys` (the draw returned 0:
    /// no pose, `Draw` 0, or the COF box pre-test failed) get back the
    /// last frame's bit.
    pub fn units_undrawn(&mut self, keys: &std::collections::BTreeSet<UnitKey>) {
        let Some(near) = self.near.as_mut() else {
            return;
        };
        for u in near.rooms.iter_mut().flat_map(|r| r.units.iter_mut()) {
            if keys.contains(&u.key) {
                let last = self.unit_draw.get(&u.key).map_or(0, |&(f, _)| f);
                u.facts.flags = u.facts.flags & !UNIT_DRAWN | last;
            }
        }
    }

    /// The rooms the client DRLG passed to the automap callback +0x454
    /// since the
    /// last call, in call order, each with its records and their kept
    /// draw state and no units (the base game calls it while generating the level,
    /// before the server sends any unit of it). Hand the records' new
    /// flags back with [`Self::automap_marked`].
    pub fn automap_rooms(
        &mut self,
        world: &ClientWorld,
    ) -> Result<Vec<(DrlgRoomId, Room)>, ViewError> {
        let key = Self::drlg_key(world);
        if key != self.drlg {
            self.reset_drlg(key);
        }
        let Some(cd) = world.drlg.as_ref() else {
            return Ok(Vec::new());
        };
        let d = &cd.drlg;
        let new = d.automap_rooms.get(self.automap_taken..).unwrap_or(&[]);
        let mut out = Vec::with_capacity(new.len());
        for &id in new {
            // A room freed again before this frame read it has no
            // records left to mark.
            if d.active_room(id).is_none() {
                continue;
            }
            if let Some(ri) = self.rooms.iter().position(|&r| r == id) {
                if let Some(near) = &self.near {
                    save_room_tiles_into(&mut self.draw, id, &near.rooms[ri]);
                }
            }
            out.push((id, self.build_room(d, id)?.0));
        }
        self.automap_taken = d.automap_rooms.len();
        Ok(out)
    }

    /// The record flag bits `bits` the automap set on `room`'s records
    /// (0x40000) kept on DRLG room `id`'s records,
    /// also in this frame's near rooms when the room is one of them.
    pub fn automap_marked(&mut self, id: DrlgRoomId, room: &Room, bits: u32) {
        for (array, recs) in [
            (TileArray::Wall, &room.walls),
            (TileArray::Floor, &room.floors),
            (TileArray::Shadow, &room.shadows),
        ] {
            let slot = array_slot(array);
            for (i, r) in recs.iter().enumerate() {
                let set = r.flags & bits;
                if set == 0 {
                    continue;
                }
                self.draw
                    .entry((id, slot, i))
                    .or_insert((r.flags, r.fade))
                    .0 |= set;
            }
        }
        let Some(near) = self.near.as_mut() else {
            return;
        };
        let Some(ri) = self.rooms.iter().position(|&r| r == id) else {
            return;
        };
        let n = &mut near.rooms[ri];
        for (mine, theirs) in [
            (&mut n.walls, &room.walls),
            (&mut n.floors, &room.floors),
            (&mut n.shadows, &room.shadows),
        ] {
            for (m, t) in mine.iter_mut().zip(theirs) {
                m.flags |= t.flags & bits;
            }
        }
    }

    fn save_units(&mut self) {
        let Some(near) = &self.near else {
            return;
        };
        for room in &near.rooms {
            for u in &room.units {
                self.unit_draw.insert(
                    u.key,
                    (
                        u.facts.flags & UNIT_DRAWN,
                        u.facts.flag_ex & UNIT_EX_VISIBLE,
                    ),
                );
            }
        }
    }

    fn save_tiles(&mut self) {
        let Some(near) = &self.near else {
            return;
        };
        for (ri, room) in near.rooms.iter().enumerate() {
            save_room_tiles_into(&mut self.draw, self.rooms[ri], room);
        }
    }

    /// Keeps the last frame's record flags and fades, and the units' draw
    /// bits.
    fn save(&mut self) {
        self.save_units();
        self.save_tiles();
    }

    /// One room's facts from the client DRLG: its
    /// tile rectangle, sub-tile origin and record arrays with the draw
    /// state the records keep; no units. Also each record's DT1 entry.
    fn build_room(
        &self,
        d: &d2_sim::drlg::Drlg,
        id: DrlgRoomId,
    ) -> Result<(Room, [Vec<Dt1Entry>; 3]), ViewError> {
        let a = d
            .active_room(id)
            .ok_or_else(|| unresolved("near rooms", format!("room {id:?} is not active")))?;
        let r = d.room(id);
        let level = d.level(r.level).id;
        let mut room = Room {
            level,
            tiles: TileRect {
                x: r.rect.x,
                y: r.rect.y,
                w: r.rect.w,
                h: r.rect.h,
            },
            subtile_origin: (a.subtiles.x, a.subtiles.y),
            ..Room::default()
        };
        let mut entries: [Vec<Dt1Entry>; 3] = Default::default();
        if let Some(t) = r.tiles() {
            for (array, recs) in [
                (TileArray::Wall, &t.walls),
                (TileArray::Floor, &t.floors),
                (TileArray::Shadow, &t.shadows),
            ] {
                let slot = array_slot(array);
                let mut out = Vec::with_capacity(recs.len());
                for (i, rec) in recs.iter().enumerate() {
                    let info = d.tile_info(rec.tile);
                    let (saved_flags, fade) = self
                        .draw
                        .get(&(id, slot, i))
                        .copied()
                        .unwrap_or((0, Fade::OPAQUE));
                    let flags = (rec.flags & !PERSISTENT_DRAW_FLAGS)
                        | (saved_flags & PERSISTENT_DRAW_FLAGS);
                    // Record +0x10: walls only.
                    let logical = (array == TileArray::Wall)
                        .then(|| d.wall_coord(id, rec.x, rec.y))
                        .flatten()
                        .map(|c| Logical {
                            x0: c.boxr[0],
                            y0: c.boxr[1],
                            index: c.index as i32,
                        });
                    out.push(TileRecord {
                        tile: (rec.x, rec.y),
                        flags,
                        ty: rec.kind,
                        dt1: Dt1Facts {
                            orientation: info.orientation,
                            main: info.main,
                            sub: info.sub,
                            roof_height: i32::from(info.roof_height),
                            height: info.height,
                            material: info.material,
                            light_direction: info.light_direction,
                        },
                        fade,
                        logical,
                    });
                    entries[usize::from(slot)]
                        .push((d.dt1_path(rec.tile).to_vec(), rec.tile.index));
                }
                match array {
                    TileArray::Wall => room.walls = out,
                    TileArray::Floor => room.floors = out,
                    TileArray::Shadow | TileArray::Edge => room.shadows = out,
                }
            }
        }
        Ok((room, entries))
    }

    fn rebuild(
        &mut self,
        world: &ClientWorld,
        levels: Option<&[LevelRow]>,
        facts: impl Fn(&ClientUnit) -> Result<UnitFacts, ViewError>,
    ) -> Result<(), ViewError> {
        let active = world.active_rooms.as_deref().unwrap_or(&[]);
        let (Some(cd), Some(own)) = (world.drlg.as_ref(), world.local_room().copied()) else {
            self.save();
            self.clear_near();
            self.draw
                .retain(|(id, _, _), _| active.iter().any(|a| a.room == *id));
            self.unit_draw.retain(|k, _| world.view_unit(k).is_some());
            return Ok(());
        };
        let d = &cd.drlg;
        let row = match levels
            .ok_or_else(|| unresolved("level facts", "no Levels rows (DrawEdges)".into()))
            .and_then(|rows| {
                rows.get(usize::from(own.level)).ok_or_else(|| {
                    unresolved(
                        "level facts",
                        format!("level {} past the Levels rows", own.level),
                    )
                })
            }) {
            Ok(row) => row,
            Err(e) => {
                self.save();
                self.clear_near();
                return Err(e);
            }
        };
        let edge_tile = match cd.edge_tile() {
            Ok(t) => t,
            Err(m) if row.draw_edges => {
                self.save();
                self.clear_near();
                return Err(unresolved("act edge record", m));
            }
            Err(_) => None,
        };
        let same_edge = edge_tile.as_ref().map(|t| (t.path.as_slice(), t.index))
            == self.edge.as_ref().map(|(p, i)| (p.as_slice(), *i));
        let new_edge_record = edge_tile.as_ref().map(edge_record);
        let (sx, sy) = world.local_cell().unwrap_or((0, 0));
        let (sx, sy) = (i32::from(sx), i32::from(sy));
        let player_logical = match world.cell_lookup(&own, sx, sy) {
            None => 0,
            Some(r) => d.coord_at(r.room, sx, sy).map_or(-1, |c| c.index as i32),
        };
        let level_facts = LevelFacts {
            id: u32::from(own.level),
            draw_edges: row.draw_edges,
            fade_geometric: false,
        };
        let new_rooms: Vec<DrlgRoomId> = cd
            .view_rooms(own.room)
            .into_iter()
            .filter(|&id| d.active_room(id).is_some())
            .collect();

        let drlg_rooms_unchanged = self.drlg_rooms_built == Some(d.rooms_built);
        let steady_state = same_edge
            && drlg_rooms_unchanged
            && self.near.as_ref().is_some_and(|near| {
                new_rooms == self.rooms
                    && new_rooms
                        .iter()
                        .enumerate()
                        .all(|(ri, &id)| room_matches(d, id, &near.rooms[ri]))
            });

        if steady_state {
            self.save_units();
            self.unit_draw.retain(|k, _| world.view_unit(k).is_some());
            if !self.draw.is_empty() {
                self.draw
                    .retain(|(id, _, _), _| active.iter().any(|a| a.room == *id));
            }
            let mut err = None;
            {
                let unit_draw = &self.unit_draw;
                let near = self.near.as_mut().expect("steady_state checked self.near");
                for (ri, &id) in new_rooms.iter().enumerate() {
                    let room = &mut near.rooms[ri];
                    sync_hidden(d, id, room);
                    room.units_sorted = false;
                    if let Err(e) =
                        populate_room_units(unit_draw, world, id, &facts, &mut room.units)
                    {
                        err = Some(e);
                        break;
                    }
                }
                if err.is_none() {
                    near.player_tile = (sx / 5, sy / 5);
                    near.player_subtile = (sx, sy);
                    near.player_logical = player_logical;
                    near.level = level_facts;
                    near.edge = new_edge_record;
                }
            }
            if let Some(e) = err {
                self.save_tiles();
                self.clear_near();
                return Err(e);
            }
            return Ok(());
        }

        if same_edge && drlg_rooms_unchanged && self.near.is_some() {
            self.save_units();
            self.unit_draw.retain(|k, _| world.view_unit(k).is_some());
            let old_near = self.near.take().expect("checked self.near.is_some()");
            let old_rooms = std::mem::take(&mut self.rooms);
            let old_entries = std::mem::take(&mut self.entries);
            self.drlg_rooms_built = None;
            let mut old_slots: Vec<Option<(Room, [Vec<Dt1Entry>; 3])>> = old_near
                .rooms
                .into_iter()
                .zip(old_entries)
                .map(Some)
                .collect();
            for (&old_id, slot) in old_rooms.iter().zip(&old_slots) {
                let room = &slot.as_ref().expect("slot initialized").0;
                if !new_rooms.contains(&old_id) || !room_matches(d, old_id, room) {
                    save_room_tiles_into(&mut self.draw, old_id, room);
                }
            }
            self.draw
                .retain(|(id, _, _), _| active.iter().any(|a| a.room == *id));

            let mut rooms_out = Vec::with_capacity(new_rooms.len());
            let mut ids_out = Vec::with_capacity(new_rooms.len());
            let mut entries_out = Vec::with_capacity(new_rooms.len());
            for &id in &new_rooms {
                let reused = old_rooms
                    .iter()
                    .enumerate()
                    .find_map(|(oi, &old_id)| {
                        (old_id == id
                            && old_slots[oi]
                                .as_ref()
                                .is_some_and(|(r, _)| room_matches(d, id, r)))
                        .then_some(oi)
                    })
                    .and_then(|oi| old_slots[oi].take());
                let (mut room, entries) = match reused {
                    Some((mut r, e)) => {
                        sync_hidden(d, id, &mut r);
                        r.units_sorted = false;
                        (r, e)
                    }
                    None => match self.build_room(d, id) {
                        Ok(built) => built,
                        Err(e) => {
                            for (&oid, slot) in old_rooms.iter().zip(&old_slots) {
                                if let Some((r, _)) = slot {
                                    save_room_tiles_into(&mut self.draw, oid, r);
                                }
                            }
                            for (&nid, r) in ids_out.iter().zip(&rooms_out) {
                                save_room_tiles_into(&mut self.draw, nid, r);
                            }
                            self.entries_gen = self.entries_gen.wrapping_add(1);
                            return Err(e);
                        }
                    },
                };
                if let Err(e) =
                    populate_room_units(&self.unit_draw, world, id, &facts, &mut room.units)
                {
                    save_room_tiles_into(&mut self.draw, id, &room);
                    for (&oid, slot) in old_rooms.iter().zip(&old_slots) {
                        if let Some((r, _)) = slot {
                            save_room_tiles_into(&mut self.draw, oid, r);
                        }
                    }
                    for (&nid, r) in ids_out.iter().zip(&rooms_out) {
                        save_room_tiles_into(&mut self.draw, nid, r);
                    }
                    self.entries_gen = self.entries_gen.wrapping_add(1);
                    return Err(e);
                }
                rooms_out.push(room);
                ids_out.push(id);
                entries_out.push(entries);
            }
            for (&oid, slot) in old_rooms.iter().zip(&old_slots) {
                if let Some((r, _)) = slot {
                    save_room_tiles_into(&mut self.draw, oid, r);
                }
            }
            self.draw
                .retain(|(id, _, _), _| active.iter().any(|a| a.room == *id));
            self.rooms = ids_out;
            self.entries = entries_out;
            self.near = Some(NearRooms {
                rooms: rooms_out,
                player_tile: (sx / 5, sy / 5),
                player_subtile: (sx, sy),
                edge: new_edge_record,
                player_logical,
                level: level_facts,
            });
            self.drlg_rooms_built = Some(d.rooms_built);
            self.entries_gen = self.entries_gen.wrapping_add(1);
            return Ok(());
        }

        self.save();
        self.clear_near();
        self.draw
            .retain(|(id, _, _), _| active.iter().any(|a| a.room == *id));
        self.unit_draw.retain(|k, _| world.view_unit(k).is_some());
        let mut rooms_out = Vec::with_capacity(new_rooms.len());
        let mut ids_out = Vec::with_capacity(new_rooms.len());
        let mut entries_out = Vec::with_capacity(new_rooms.len());
        for id in new_rooms {
            let (mut room, entries) = self.build_room(d, id)?;
            populate_room_units(&self.unit_draw, world, id, &facts, &mut room.units)?;
            rooms_out.push(room);
            ids_out.push(id);
            entries_out.push(entries);
        }
        self.rooms = ids_out;
        self.entries = entries_out;
        self.edge = edge_tile.map(|t| (t.path, t.index));
        self.near = Some(NearRooms {
            rooms: rooms_out,
            player_tile: (sx / 5, sy / 5),
            player_subtile: (sx, sy),
            edge: new_edge_record,
            player_logical,
            level: level_facts,
        });
        self.drlg_rooms_built = Some(d.rooms_built);
        self.entries_gen = self.entries_gen.wrapping_add(1);
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn with_entry_for_test(entry: Dt1Entry) -> Self {
        MapState {
            entries: vec![[vec![entry.clone()], vec![entry.clone()], vec![entry]]],
            ..MapState::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::draw_order::{Room, RoomUnit};

    #[test]
    fn a_draw_that_returned_zero_keeps_the_last_drawn_bit() {
        let (a, b, c) = (UnitKey::new(2, 1), UnitKey::new(2, 2), UnitKey::new(2, 3));
        let unit = |key| RoomUnit {
            key,
            facts: UnitFacts {
                flags: UNIT_DRAWN | 2,
                ..UnitFacts::default()
            },
        };
        let mut m = MapState {
            near: Some(NearRooms {
                rooms: vec![Room {
                    units: vec![unit(a), unit(b), unit(c)],
                    ..Room::default()
                }],
                ..NearRooms::default()
            }),
            ..MapState::default()
        };
        // `b` was drawn last frame; `a` was not; `c` drew this frame.
        m.unit_draw.insert(a, (0, 0));
        m.unit_draw.insert(b, (UNIT_DRAWN, 0));
        m.units_undrawn(&[a, b].into_iter().collect());
        let flags: Vec<u32> = m.near.as_ref().unwrap().rooms[0]
            .units
            .iter()
            .map(|u| u.facts.flags)
            .collect();
        assert_eq!(flags, vec![2, UNIT_DRAWN | 2, UNIT_DRAWN | 2]);
    }

    mod refresh_tests {
        use std::sync::Arc;

        use super::*;
        use crate::bridge::drlg::{ClientDrlg, DrlgSource};
        use crate::bridge::world::{MONSTER, PLAYER};
        use d2_sim::drlg::room::LinkAt;
        use d2_sim::drlg::tiles::{cell, rec_flags, ACT_EDGE_TILE, FIXED_LIBRARY};
        use d2_sim::drlg::{
            CellGrid, Drlg, DrlgData, DrlgError, GridPass, LevelDef, LevelIdx, LevelTypes,
            RoomGrids, RoomKind, TileInfo, TileRect as SimRect,
        };

        const ROOM_POS: [(i32, i32); 3] = [(0, 0), (8, 0), (16, 0)];

        struct RowTypes;

        impl LevelTypes for RowTypes {
            fn generate(
                &mut self,
                drlg: &mut Drlg,
                _: &DrlgData,
                level: LevelIdx,
            ) -> Result<(), DrlgError> {
                if drlg.level(level).id == 2 {
                    for (x, y) in ROOM_POS {
                        let r = drlg.alloc_room(level, RoomKind::Preset, SimRect::new(x, y, 8, 8));
                        drlg.room_mut(r).dt1_mask = 1;
                        drlg.link_room(r, LinkAt::Tail);
                    }
                }
                Ok(())
            }

            fn room_grids(
                &mut self,
                drlg: &mut Drlg,
                _: &DrlgData,
                room: DrlgRoomId,
            ) -> Result<RoomGrids, DrlgError> {
                let r = drlg.room(room).rect;
                let (w, h) = (r.w as usize + 1, r.h as usize + 1);
                let mut g = CellGrid::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        g.set(x, y, cell::FLOOR);
                    }
                }
                Ok(RoomGrids {
                    passes: vec![GridPass {
                        cells: g,
                        orientation: None,
                        fill_blanks: false,
                    }],
                    animate: true,
                    ..RoomGrids::default()
                })
            }
        }

        fn tile_info(o: u32, rarity: u32, material: u16) -> TileInfo {
            TileInfo {
                orientation: o,
                main: 0,
                sub: 0,
                rarity,
                material,
                subtile_flags: [0; 25],
                roof_height: 0,
                height: 0,
                light_direction: 3,
            }
        }

        fn test_world() -> (
            ClientWorld,
            [DrlgRoomId; 3],
            Vec<LevelRow>,
            UnitKey,
            UnitKey,
        ) {
            let mut data = DrlgData {
                levels: vec![LevelDef::default(); 4],
                ..DrlgData::default()
            };
            for l in &mut data.levels {
                l.warp = [-1; 8];
            }
            data.levels[2].drlg_type = 2;
            data.levels[2].level_type = 1;
            data.levels[2].size = [(24, 8); 3];
            let mut files = vec![Vec::new(); 32];
            files[0] = b"floor.dt1".to_vec();
            data.lvltypes = vec![vec![Vec::new(); 32], files];
            let mut t = BTreeMap::new();
            // Two animated floor frames so animate_tiles toggles REC_HIDDEN.
            t.insert(
                b"floor.dt1".to_vec(),
                vec![tile_info(0, 0, 0x100), tile_info(0, 1, 0x100)],
            );
            t.insert(FIXED_LIBRARY[0].to_vec(), vec![]);
            t.insert(FIXED_LIBRARY[1].to_vec(), vec![]);
            t.insert(FIXED_LIBRARY[2].to_vec(), vec![tile_info(10, 0, 0x10)]);
            t.insert(
                ACT_EDGE_TILE[0].unwrap().0.to_vec(),
                vec![tile_info(0, 1, 0x10)],
            );
            let src = DrlgSource {
                data: Arc::new(data),
                tiles: Arc::new(d2_server::world_data::Dt1Files(t)),
                types: Arc::new(|| Box::new(RowTypes)),
            };
            let mut drlg = ClientDrlg::build(&src, 0, 1, 0).unwrap();
            drlg.drlg.view_gap = 0;
            let r0 = drlg.set_in_sight(2, 0, 0, None).unwrap().unwrap();
            let r1 = drlg.set_in_sight(2, 8, 0, None).unwrap().unwrap();
            let r2 = drlg.set_in_sight(2, 16, 0, None).unwrap().unwrap();

            let player_key = UnitKey::new(PLAYER, 1);
            let mut w = ClientWorld {
                active_rooms: Some(drlg.active_rooms()),
                drlg: Some(drlg),
                local_player: Some(player_key),
                ..ClientWorld::default()
            };
            let mut player = ClientUnit::new(player_key);
            player.position = Some((10, 10));
            w.units.insert(player_key, player);
            w.room_units.place(player_key, Some(r0));

            let mob_key = UnitKey::new(MONSTER, 2);
            let mut mob = ClientUnit::new(mob_key);
            mob.position = Some((12, 10));
            w.units.insert(mob_key, mob);
            w.room_units.place(mob_key, Some(r0));

            let levels = vec![LevelRow::default(); 4];
            (w, [r0, r1, r2], levels, player_key, mob_key)
        }

        fn plain_facts(u: &ClientUnit) -> Result<UnitFacts, ViewError> {
            Ok(UnitFacts {
                unit_type: u.key.unit_type,
                mode: u.mode,
                ..UnitFacts::default()
            })
        }

        #[test]
        fn steady_state_preserves_draw_state_syncs_hidden_and_keeps_entries_gen() {
            let (mut w, [r0, _, _], levels, player_key, mob_key) = test_world();
            let mut map = MapState::default();
            w.frames = 1;
            let room_count = map
                .near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap()
                .rooms
                .len();
            let r0_idx = (0..room_count).find(|&i| map.room(i) == Some(r0)).unwrap();
            let gen1 = map.entries_gen();
            assert!(gen1 > 0);
            assert!(map.iter_entries().next().is_some());

            let custom_fade = Fade {
                state: 3,
                alpha: 0x80,
                from: 0xFF,
                to: 0x40,
                end: 1234,
            };
            let automap_room = {
                let near = map.near.as_mut().unwrap();
                near.rooms[r0_idx].floors[0].flags |= REC_DRAWN;
                near.rooms[r0_idx].floors[0].fade = custom_fade;
                for u in &mut near.rooms[r0_idx].units {
                    u.facts.flags |= UNIT_DRAWN;
                    u.facts.flag_ex |= UNIT_EX_VISIBLE;
                }
                let mut marked = near.rooms[r0_idx].clone();
                marked.floors[0].flags |= 0x40000;
                marked
            };
            map.automap_marked(r0, &automap_room, 0x40000);
            map.units_undrawn(&[mob_key].into_iter().collect());

            let before_hidden: Vec<u32> = w
                .drlg
                .as_ref()
                .unwrap()
                .drlg
                .room(r0)
                .tiles()
                .unwrap()
                .floors
                .iter()
                .map(|r| r.flags & REC_HIDDEN)
                .collect();
            for _ in 0..32 {
                w.drlg.as_mut().unwrap().drlg.animate_tiles(r0);
                let now_hidden: Vec<u32> = w
                    .drlg
                    .as_ref()
                    .unwrap()
                    .drlg
                    .room(r0)
                    .tiles()
                    .unwrap()
                    .floors
                    .iter()
                    .map(|r| r.flags & REC_HIDDEN)
                    .collect();
                if now_hidden != before_hidden {
                    break;
                }
            }
            let after_hidden: Vec<u32> = w
                .drlg
                .as_ref()
                .unwrap()
                .drlg
                .room(r0)
                .tiles()
                .unwrap()
                .floors
                .iter()
                .map(|r| r.flags & REC_HIDDEN)
                .collect();
            assert_ne!(before_hidden, after_hidden);

            w.units.get_mut(&player_key).unwrap().position = Some((15, 10));
            w.frames = 2;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            assert_eq!(map.entries_gen(), gen1);
            let near = map.near.as_ref().unwrap();
            assert_eq!(near.player_subtile, (15, 10));
            assert_eq!(near.player_tile, (3, 2));
            let f0 = &near.rooms[r0_idx].floors[0];
            assert_ne!(f0.flags & REC_DRAWN, 0);
            assert_ne!(f0.flags & 0x40000, 0);
            assert_eq!(f0.fade, custom_fade);
            let got_hidden: Vec<u32> = near.rooms[r0_idx]
                .floors
                .iter()
                .map(|r| r.flags & REC_HIDDEN)
                .collect();
            assert_eq!(got_hidden, after_hidden);
            let p_unit = near.rooms[r0_idx]
                .units
                .iter()
                .find(|u| u.key == player_key)
                .unwrap();
            let m_unit = near.rooms[r0_idx]
                .units
                .iter()
                .find(|u| u.key == mob_key)
                .unwrap();
            assert_ne!(p_unit.facts.flags & UNIT_DRAWN, 0);
            assert_ne!(p_unit.facts.flag_ex & UNIT_EX_VISIBLE, 0);
            assert_eq!(m_unit.facts.flags & UNIT_DRAWN, 0);
            assert_ne!(m_unit.facts.flag_ex & UNIT_EX_VISIBLE, 0);
        }

        #[test]
        fn room_transition_moves_surviving_rooms_and_restores_departed_rooms() {
            let (mut w, [r0, r1, r2], levels, player_key, _) = test_world();
            let mut map = MapState::default();
            w.frames = 1;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            let gen1 = map.entries_gen();
            let r0_idx = (0..map.rooms.len())
                .find(|&i| map.room(i) == Some(r0))
                .unwrap();
            let r1_idx = (0..map.rooms.len())
                .find(|&i| map.room(i) == Some(r1))
                .unwrap();
            let fade_r0 = Fade {
                state: 1,
                alpha: 0x60,
                from: 0xFF,
                to: 0x40,
                end: 50,
            };
            let fade_r1 = Fade {
                state: 2,
                alpha: 0x90,
                from: 0x40,
                to: 0xFF,
                end: 75,
            };
            {
                let near = map.near.as_mut().unwrap();
                near.rooms[r0_idx].floors[0].flags |= REC_DRAWN;
                near.rooms[r0_idx].floors[0].fade = fade_r0;
                near.rooms[r1_idx].floors[0].flags |= REC_DRAWN;
                near.rooms[r1_idx].floors[0].fade = fade_r1;
            }

            // Walk to room 2: room 0 departs, room 1 survives, room 2 enters.
            w.units.get_mut(&player_key).unwrap().position = Some((90, 10));
            w.room_units.place(player_key, Some(r2));
            w.frames = 2;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            let gen2 = map.entries_gen();
            assert_ne!(gen2, gen1);
            assert!(map.rooms.contains(&r1));
            assert!(map.rooms.contains(&r2));
            assert!(!map.rooms.contains(&r0));
            let r1_pos = map.rooms.iter().position(|&id| id == r1).unwrap();
            let r1_floor = &map.near.as_ref().unwrap().rooms[r1_pos].floors[0];
            assert_ne!(r1_floor.flags & REC_DRAWN, 0);
            assert_eq!(r1_floor.fade, fade_r1);

            // Walk back to room 0: room 0's saved flags and fade are restored.
            w.units.get_mut(&player_key).unwrap().position = Some((10, 10));
            w.room_units.place(player_key, Some(r0));
            w.frames = 3;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            let gen3 = map.entries_gen();
            assert_ne!(gen3, gen2);
            let r0_pos = map.rooms.iter().position(|&id| id == r0).unwrap();
            let r0_floor = &map.near.as_ref().unwrap().rooms[r0_pos].floors[0];
            assert_ne!(r0_floor.flags & REC_DRAWN, 0);
            assert_eq!(r0_floor.fade, fade_r0);
        }

        struct LinkedRowTypes;

        impl LevelTypes for LinkedRowTypes {
            fn generate(
                &mut self,
                drlg: &mut Drlg,
                _: &DrlgData,
                level: LevelIdx,
            ) -> Result<(), DrlgError> {
                if drlg.level(level).id == 2 {
                    for (x, y) in ROOM_POS {
                        let r = drlg.alloc_room(level, RoomKind::Preset, SimRect::new(x, y, 8, 8));
                        drlg.room_mut(r).dt1_mask = 1;
                        drlg.link_room(r, LinkAt::Tail);
                    }
                }
                Ok(())
            }

            fn room_grids(
                &mut self,
                drlg: &mut Drlg,
                _: &DrlgData,
                room: DrlgRoomId,
            ) -> Result<RoomGrids, DrlgError> {
                let r = drlg.room(room).rect;
                let (w, h) = (r.w as usize + 1, r.h as usize + 1);
                let mut floors = CellGrid::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        floors.set(x, y, cell::FLOOR);
                    }
                }
                let mut walls = CellGrid::new(w, h);
                let mut orient = CellGrid::new(w, h);
                let upgrade = cell::WALL
                    | cell::LINKED
                    | cell::LAYER_ABOVE
                    | cell::UNWALKABLE
                    | cell::FILL_LOS;
                if r.x == 0 {
                    walls.set(8, 4, cell::WALL | cell::LINKED);
                    orient.set(8, 4, 1);
                } else if r.x == 8 {
                    walls.set(0, 4, upgrade);
                    orient.set(0, 4, 2);
                    walls.set(8, 4, cell::WALL | cell::LINKED);
                    orient.set(8, 4, 1);
                } else if r.x == 16 {
                    walls.set(0, 4, upgrade);
                    orient.set(0, 4, 2);
                }
                Ok(RoomGrids {
                    passes: vec![
                        GridPass {
                            cells: floors,
                            orientation: None,
                            fill_blanks: false,
                        },
                        GridPass {
                            cells: walls,
                            orientation: Some(orient),
                            fill_blanks: false,
                        },
                    ],
                    ..RoomGrids::default()
                })
            }
        }

        #[test]
        fn room_activation_rebuilds_surviving_neighbors_and_preserves_draw_state() {
            let mut data = DrlgData {
                levels: vec![LevelDef::default(); 4],
                ..DrlgData::default()
            };
            for l in &mut data.levels {
                l.warp = [-1; 8];
            }
            data.levels[2].drlg_type = 2;
            data.levels[2].level_type = 1;
            data.levels[2].size = [(24, 8); 3];
            let mut files = vec![Vec::new(); 32];
            files[0] = b"floor.dt1".to_vec();
            data.lvltypes = vec![vec![Vec::new(); 32], files];
            let mut t = BTreeMap::new();
            t.insert(
                b"floor.dt1".to_vec(),
                vec![
                    tile_info(0, 0, 0x100),
                    tile_info(0, 1, 0x100),
                    TileInfo {
                        height: 10,
                        ..tile_info(1, 1, 0)
                    },
                    TileInfo {
                        height: 20,
                        ..tile_info(2, 1, 0)
                    },
                ],
            );
            t.insert(FIXED_LIBRARY[0].to_vec(), vec![]);
            t.insert(FIXED_LIBRARY[1].to_vec(), vec![]);
            t.insert(FIXED_LIBRARY[2].to_vec(), vec![tile_info(10, 0, 0x10)]);
            t.insert(
                ACT_EDGE_TILE[0].unwrap().0.to_vec(),
                vec![tile_info(0, 1, 0x10)],
            );
            let src = DrlgSource {
                data: Arc::new(data),
                tiles: Arc::new(d2_server::world_data::Dt1Files(t)),
                types: Arc::new(|| Box::new(LinkedRowTypes)),
            };
            let mut drlg = ClientDrlg::build(&src, 0, 1, 0).unwrap();
            drlg.drlg.view_gap = 0;
            let r0 = drlg.set_in_sight(2, 0, 0, None).unwrap().unwrap();

            let player_key = UnitKey::new(PLAYER, 1);
            let mut w = ClientWorld {
                active_rooms: Some(drlg.active_rooms()),
                drlg: Some(drlg),
                local_player: Some(player_key),
                ..ClientWorld::default()
            };
            let mut player = ClientUnit::new(player_key);
            player.position = Some((10, 10));
            w.units.insert(player_key, player);
            w.room_units.place(player_key, Some(r0));
            let levels = vec![LevelRow::default(); 4];
            let expected_drlg_flags =
                rec_flags::LAYER_ABOVE | rec_flags::UNWALKABLE | rec_flags::FILL_LOS;

            let mut map = MapState::default();
            w.frames = 1;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            let gen1 = map.entries_gen();
            assert_eq!(map.rooms, vec![r0]);
            assert_eq!(
                map.entry(0, TileArray::Wall, 0),
                Some(&(b"floor.dt1".to_vec(), 2))
            );
            let fade_r0 = Fade {
                state: 1,
                alpha: 0x70,
                from: 0xFF,
                to: 0x40,
                end: 90,
            };
            let automap_r0 = {
                let near = map.near.as_mut().unwrap();
                let wall = &mut near.rooms[0].walls[0];
                assert_eq!(wall.ty, 1);
                assert_eq!(wall.dt1.orientation, 1);
                assert_eq!(wall.dt1.height, 10);
                assert_eq!(wall.flags & expected_drlg_flags, 0);
                wall.flags |= REC_DRAWN | REC_FADED_OUT;
                wall.fade = fade_r0;
                let mut marked = near.rooms[0].clone();
                marked.walls[0].flags |= 0x40000;
                marked
            };
            map.automap_marked(r0, &automap_r0, 0x40000);

            // Activating r1 mutates r0's shared wall in-place without changing tile counts.
            let r1 = w
                .drlg
                .as_mut()
                .unwrap()
                .set_in_sight(2, 8, 0, Some(r0))
                .unwrap()
                .unwrap();
            w.active_rooms = Some(w.drlg.as_ref().unwrap().active_rooms());
            w.frames = 2;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            let gen2 = map.entries_gen();
            assert_ne!(gen2, gen1);
            let r0_idx = map.rooms.iter().position(|&id| id == r0).unwrap();
            let r1_idx = map.rooms.iter().position(|&id| id == r1).unwrap();
            assert_eq!(
                map.entry(r0_idx, TileArray::Wall, 0),
                Some(&(b"floor.dt1".to_vec(), 3))
            );
            let r0_wall = &map.near.as_ref().unwrap().rooms[r0_idx].walls[0];
            assert_eq!(r0_wall.ty, 2);
            assert_eq!(r0_wall.dt1.orientation, 2);
            assert_eq!(r0_wall.dt1.height, 20);
            assert_eq!(r0_wall.flags & expected_drlg_flags, expected_drlg_flags);
            assert_ne!(r0_wall.flags & REC_DRAWN, 0);
            assert_ne!(r0_wall.flags & REC_FADED_OUT, 0);
            assert_ne!(r0_wall.flags & 0x40000, 0);
            assert_eq!(r0_wall.fade, fade_r0);

            // Activating r2 keeps new_rooms == [r0, r1] while mutating r1's shared wall.
            let fade_r1 = Fade {
                state: 2,
                alpha: 0x50,
                from: 0x40,
                to: 0xFF,
                end: 140,
            };
            {
                let near = map.near.as_mut().unwrap();
                let wall = &mut near.rooms[r1_idx].walls[0];
                assert_eq!(wall.ty, 1);
                assert_eq!(wall.dt1.orientation, 1);
                assert_eq!(wall.dt1.height, 10);
                assert_eq!(wall.flags & expected_drlg_flags, 0);
                wall.flags |= REC_DRAWN;
                wall.fade = fade_r1;
            }
            w.drlg
                .as_mut()
                .unwrap()
                .set_in_sight(2, 16, 0, Some(r0))
                .unwrap()
                .unwrap();
            w.active_rooms = Some(w.drlg.as_ref().unwrap().active_rooms());
            w.frames = 3;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            let gen3 = map.entries_gen();
            assert_ne!(gen3, gen2);
            let r1_idx = map.rooms.iter().position(|&id| id == r1).unwrap();
            assert_eq!(
                map.entry(r1_idx, TileArray::Wall, 0),
                Some(&(b"floor.dt1".to_vec(), 3))
            );
            let r1_wall = &map.near.as_ref().unwrap().rooms[r1_idx].walls[0];
            assert_eq!(r1_wall.ty, 2);
            assert_eq!(r1_wall.dt1.orientation, 2);
            assert_eq!(r1_wall.dt1.height, 20);
            assert_eq!(r1_wall.flags & expected_drlg_flags, expected_drlg_flags);
            assert_ne!(r1_wall.flags & REC_DRAWN, 0);
            assert_eq!(r1_wall.fade, fade_r1);

            w.frames = 4;
            map.near_rooms(&w, Some(&levels), plain_facts)
                .unwrap()
                .unwrap();
            assert_eq!(map.entries_gen(), gen3);
        }
    }
}
