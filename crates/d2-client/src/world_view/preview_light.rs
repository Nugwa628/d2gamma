//! The play preview's lighting (replaces the preview
//! full-bright fill of [`super::preview`] unless `D2GAMMA_FULLBRIGHT=1`).
//!
//! Per drawn frame ([`PreviewLight::refresh`]): the 48 × 48 light map
//! around the local player, the ambient fill from the act
//! environment the bridge steps per client update, then
//! over the client's kept light list (`ClientWorld::lights`:
//! records the model's unit code created), contributing by kind;
//! then the cel light value of a unit and of a tile
//! ([`tile_chain`]) is read from it, and shaded through the act's PL2
//! tables.
//!
//! `D2Gamma's own, unverified`:
//! - a tile's whole-tile shade is one flat value (the cell at its centre
//!   sub-tile); its blocks take the gradients of [`super::preview_blocks`];
//! - the ambient of a room is the scripted override (client quest
//!   byte 1 from the last S→C 0x5E), else the level's `Levels.txt`
//!   ambient when it has a colour, else the environment's; the near rooms
//!   fill their rectangles;
//! - the blocks-light flags and the kind-2 caches come
//!   from the client DRLG collision (`collision_at`, mask 0x22);
//! - the other units' lights sit at their sub-tile `<< 16` (the model
//!   holds no precise position); the local player's at its predicted
//!   16.16 position;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::bridge::world::ClientWorld;
use crate::bridge::{ClientUnit, UnitKey};
use crate::composite::ComponentRequest;
use crate::rules::draw_order::{Dt1Facts, TileKind};
use crate::rules::lighting::contribute;
use crate::rules::lighting::draws::MATERIAL_UNLIT;
use crate::rules::lighting::environment::{Ambient as EnvAmbient, Environment, PeriodTables};
use crate::rules::lighting::map::{Ambient, AmbientScene, LightMap, NearRoom};
use crate::rules::lighting::records::{
    LightKind, LightList, LightRooms, LightWorld, Owner, RoomId,
};
use crate::rules::lighting::view::{ComponentLook, FrameLight, LookFeed};
use crate::rules::shading::ShadeTables;
use crate::rules::UnitPosition;
use crate::scene::ShadeChain;

/// Stat 89 `item_lightradius` and 90 `item_lightcolor` (player row).
pub const STAT_LIGHT_RADIUS: u16 = 89;
pub const STAT_LIGHT_COLOR: u16 = 90;

/// Light quality `q` of a frame without a recorded one (the high
/// option at a draw rate of 16 or more): not 0, so no radius caps.
const QUALITY: u8 = 2;

/// The collision mask of the blocks-light test (bits 0x02 and 0x20).
pub const BLOCKS_LIGHT_MASK: u16 = 0x22;

/// The blocks-light flag of a sub-tile from its collision mask:
/// mask 0x22 non-zero; a sub-tile in no loaded room (`None`) blocks light
/// (the point test returns 0x27 unmasked).
pub fn blocks_light(collision: Option<u16>) -> bool {
    collision.is_none_or(|m| m & BLOCKS_LIGHT_MASK != 0)
}

/// Environment variable that turns the lighting off (full bright, the preview fill).
pub const FULLBRIGHT_VAR: &str = "D2GAMMA_FULLBRIGHT";

/// Whether the debug switch asks for full bright.
pub fn fullbright_requested() -> bool {
    crate::launch::env(FULLBRIGHT_VAR).is_some_and(|v| !v.is_empty() && v != "0")
}

/// The sub-tile of a 16.16 position.
pub fn subtile_of(x16: u32, y16: u32) -> (i32, i32) {
    ((x16 >> 16) as i32, (y16 >> 16) as i32)
}

const ITEM_FLAG_ETHEREAL: u32 = 0x400000;
const STAT_FADE: u16 = 181;

#[derive(Debug, Clone)]
pub(super) struct WornLook {
    items: [Option<crate::rules::unit_composite::ItemLook>; 16],
    colors: [Option<(u8, u8)>; 16],
    ethereal: [bool; 16],
    item_trans: [Option<(u8, u8)>; 16],
    item_maps: bool,
}

/// The `LookFeed` of the preview: unit light, state tint, monster shifts,
/// worn item colormaps, ghostly flag, and ethereal translucency overrides.
#[derive(Debug, Clone, Default)]
pub struct PreviewLook {
    pub local: Option<(UnitKey, (i32, i32))>,
    /// The act tables of the frame, for the tint's remap map.
    pub tables: Option<ShadeTables>,
    /// The unit under the cursor (drawn highlighted).
    pub hover: Option<UnitKey>,
    /// The monsters' palette shifts; none: no
    /// monster is shifted.
    pub shifts: Option<super::palshift::PalShifts>,
    /// Base `MapId` of the pushed item-palette maps (`ViewAssets::item_palettes`).
    pub item_palettes: Option<crate::scene::MapId>,
    pub(super) worn: BTreeMap<UnitKey, WornLook>,
    pub(super) monster_ethereal: BTreeSet<UnitKey>,
}

impl PreviewLook {
    /// Whether `unit` is the hover target (drawn highlighted).
    pub fn is_hovered(&self, unit: &ClientUnit) -> bool {
        self.hover == Some(unit.key)
    }

    fn unit_map_remap(
        &self,
        map: crate::rules::unit_composite::UnitMap,
    ) -> Option<crate::scene::MapId> {
        match map {
            crate::rules::unit_composite::UnitMap::ShiftRow(idx) => {
                super::state_tint::remap(idx, self.tables.as_ref())
            }
            _ => None,
        }
    }
}

impl LookFeed for PreviewLook {
    fn light_subtile(&self, unit: &ClientUnit) -> Result<(i32, i32), String> {
        if let Some((key, at)) = self.local {
            if key == unit.key {
                return Ok(at);
            }
        }
        let (x, y) = unit.position.unwrap_or((0, 0));
        Ok((i32::from(x), i32::from(y)))
    }

    fn look(&self, unit: &ClientUnit, req: &ComponentRequest<'_>) -> Result<ComponentLook, String> {
        use crate::bridge::world::{KindData, MONSTER, PLAYER};
        use crate::rules::blend::{OverrideInput, UnitKind};
        use crate::rules::unit_composite::{
            colormap_source, unit_map, ColormapInputs, ColormapSource, CompositeKind,
        };
        let index = unit.palette_index;
        let component = req.slot.component;
        let ghostly = matches!(&unit.kind, KindData::Monster(m) if m.flags & 0x40 != 0);
        let fade = unit.stats.get(&STAT_FADE).copied().unwrap_or(0);
        let ci = usize::from(component);
        let mut override_input = None;
        let (remap, pal) = if unit.key.unit_type == PLAYER {
            let worn = self.worn.get(&unit.key);
            override_input = Some(OverrideInput {
                kind: UnitKind::Player,
                fade,
                monster_has_ethereal: false,
                item_trans: worn.and_then(|w| w.item_trans.get(ci).copied().flatten()),
                component,
                item_ethereal: worn.is_some_and(|w| w.ethereal.get(ci).copied().unwrap_or(false)),
            });
            let um = unit_map(index, CompositeKind::Player);
            if let Some(worn) = worn {
                let src = colormap_source(
                    component,
                    &ColormapInputs {
                        kind: CompositeKind::Player,
                        unit: um,
                        palette_index: index,
                        item_maps: worn.item_maps,
                        items: &worn.items,
                        local_blood: false,
                    },
                );
                match src {
                    ColormapSource::None => (None, Some(crate::scene::CelPal::Null)),
                    ColormapSource::Item {
                        component: src_comp,
                        fallback,
                    } => {
                        let mapped = worn.colors[usize::from(src_comp)]
                            .zip(self.item_palettes)
                            .and_then(|((t, c), base)| {
                                super::unit_assets::item_palette_map(base, t, c)
                            });
                        match mapped {
                            Some(m) => (Some(m), Some(crate::scene::CelPal::Other)),
                            None => (self.unit_map_remap(fallback), None),
                        }
                    }
                    ColormapSource::Unit(u) => (self.unit_map_remap(u), None),
                    ColormapSource::Blood => (None, None),
                }
            } else {
                (self.unit_map_remap(um), None)
            }
        } else {
            if unit.key.unit_type == MONSTER {
                override_input = Some(OverrideInput {
                    kind: UnitKind::Monster,
                    fade,
                    monster_has_ethereal: self.monster_ethereal.contains(&unit.key),
                    item_trans: None,
                    component,
                    item_ethereal: false,
                });
            }
            let shift = self
                .shifts
                .as_ref()
                .and_then(|s| s.look(unit, component, index));
            match shift {
                Some(s) => (s.remap, Some(s.pal)),
                None => (super::state_tint::remap(index, self.tables.as_ref()), None),
            }
        };
        Ok(ComponentLook {
            ghostly,
            override_input,
            hovered: self.is_hovered(unit),
            remap,
            pal,
        })
    }

    fn hovered(&self, unit: &ClientUnit) -> bool {
        self.is_hovered(unit)
    }
}

/// The frame's light state of the preview.
#[derive(Debug, Clone, Default)]
pub struct PreviewLight {
    /// `D2GAMMA_FULLBRIGHT=1`: no light is built, the preview fill stays.
    pub fullbright: bool,
    periods: Option<PeriodTables>,
    /// The act environment's ambient of the frame (roof tiles).
    env_cell: crate::rules::lighting::map::LightCell,
    frame: Option<FrameLight>,
    look: PreviewLook,
    color_tables: Option<Option<Arc<super::unit_assets::ItemColorTables>>>,
    /// The monster / missile light columns ([`super::light_sources`]);
    /// objects from the `objects` rows. `None`: only the player's light.
    pub sources: Option<std::sync::Arc<super::light_sources::LightRows>>,
    /// The last refresh's failure ([`Self::error`]).
    error: Option<String>,
    /// The frame's light quality `q` when a check run replays the
    /// recorded one (`q` follows the host's wall clock and draw rate);
    /// `None`: [`QUALITY`].
    quality: Option<u8>,
}

/// The ambient of a level: its `Levels.txt` `Intensity`, `Red`,
/// `Green`, `Blue` when any colour byte is non-zero, else `None` (the act
/// environment applies).
pub fn level_ambient(rows: &[(u8, u8, u8, u8)], level: u32) -> Option<Ambient> {
    let &(i, r, g, b) = rows.get(level as usize)?;
    (r != 0 || g != 0 || b != 0).then_some(Ambient { i, r, g, b })
}

/// A light: sub-tile, radius, rgb.
pub type PointLight = ((i32, i32), i32, (u8, u8, u8));

/// A light record of the frame: position in 1/8 sub-tile,
/// radius in sub-tiles, colour, the light kind and the owner's sub-tile
/// (the centre of a kind-2 cache).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLight {
    pub at: (i32, i32),
    pub radius: i32,
    pub rgb: (u8, u8, u8),
    pub kind: LightKind,
    pub owner: (i32, i32),
}

impl SourceLight {
    /// A light of a unit standing on sub-tile `s`: `(P >> 13) + 4` =
    /// `8·s + 4`.
    pub fn at_subtile(s: (i32, i32), radius: i32, rgb: (u8, u8, u8), kind: LightKind) -> Self {
        SourceLight {
            at: (8 * s.0 + 4, 8 * s.1 + 4),
            radius,
            rgb,
            kind,
            owner: s,
        }
    }
}

/// The light map of a frame: ambient fill, then each `(sub-tile, radius,
/// rgb)` light plain.
pub fn build_map(player: (i32, i32), ambient: Ambient, lights: &[PointLight]) -> LightMap {
    let scene = AmbientScene {
        player_ambient: ambient,
        near: Vec::new(),
    };
    build_map_blocked(player, &scene, |_, _| false, lights, false)
}

/// The light map of a frame with the ambient scene (near-room
/// fills) and the blocks-light flags (`blocks` = the collision point
/// test with mask 0x22 at a sub-tile). With `shadow_first` the first light
/// (the local player's, kind 0) takes the shadowed contribution
/// (quality 2); the others draw plain.
pub fn build_map_blocked(
    player: (i32, i32),
    scene: &AmbientScene,
    blocks: impl Fn(i32, i32) -> bool,
    lights: &[PointLight],
    shadow_first: bool,
) -> LightMap {
    let lights: Vec<SourceLight> = lights
        .iter()
        .enumerate()
        .map(|(n, &(s, r, rgb))| {
            let kind = if shadow_first && n == 0 {
                LightKind::Shadowed
            } else {
                LightKind::Plain
            };
            SourceLight::at_subtile(s, r, rgb, kind)
        })
        .collect();
    build_map_eighths(player, scene, blocks, &lights)
}

/// The light position of a unit at 16.16 position `(x16, y16)`:
/// `(P >> 13) + 4` on each axis, in 1/8 sub-tile.
pub fn light_pos_of(x16: u32, y16: u32) -> (i32, i32) {
    (
        crate::rules::lighting::records::unit_light_pos(x16 as i32),
        crate::rules::lighting::records::unit_light_pos(y16 as i32),
    )
}

/// The light map of a frame from its records: ambient fill, the
/// blocks-light flags, then each record by its kind: kind 0
/// shadowed at `q` = 2, kind 2 cached (the cache built from
/// `blocks` around the owner's sub-tile), kind 1 plain.
pub fn build_map_eighths(
    player: (i32, i32),
    scene: &AmbientScene,
    blocks: impl Fn(i32, i32) -> bool,
    lights: &[SourceLight],
) -> LightMap {
    let mut map = LightMap::new(player);
    map.fill_ambient(Some(scene));
    map.fill_blocks(&blocks);
    let mut list = LightList::new();
    let mut owners = Vec::with_capacity(lights.len());
    for l in lights {
        let (red, green, blue) = l.rgb;
        if let Some(id) = list.create(None, l.at, l.kind, l.radius, 255, red, green, blue) {
            owners.push((id, l.owner));
        }
    }
    let colored = list.colored;
    for (id, rec) in list.iter() {
        match rec.kind {
            LightKind::Shadowed if QUALITY > 1 => contribute::shadowed(&mut map, rec, colored),
            LightKind::Cached => {
                let owner = owners
                    .iter()
                    .find_map(|&(i, o)| (i == id).then_some(o))
                    .expect("every record has its source");
                let mut rec = rec.clone();
                rec.cache = contribute::build_cache(&rec, owner, &blocks);
                rec.cache_valid = true;
                contribute::cached_contribution(&mut map, &rec, colored);
            }
            _ => contribute::plain(&mut map, rec, QUALITY, false, colored),
        }
    }
    map
}

/// The light byte of a tile (as the preview reads them): the
/// cell at its centre sub-tile; an unlit floor (material 0x100) is 0xFF; a
/// roof with height ≠ 0 takes the environment intensity.
pub fn tile_light_byte(
    map: &LightMap,
    ambient_i: u8,
    kind: TileKind,
    dt1: &Dt1Facts,
    cell: (i32, i32),
) -> u8 {
    match kind {
        TileKind::Floor { .. } if u32::from(dt1.material) & MATERIAL_UNLIT != 0 => 0xFF,
        TileKind::Roof { .. } if dt1.roof_height != 0 => ambient_i,
        _ => {
            let (sx, sy) = (5 * cell.0 + 2, 5 * cell.1 + 2);
            map.read(8 * sx, 8 * sy).i
        }
    }
}

/// The shade chain of a flat light byte.
pub fn chain_of(tables: &ShadeTables, v: u8) -> ShadeChain {
    match tables.cel_light(v) {
        Some(m) => ShadeChain::new(&[m]).expect("one map"),
        None => ShadeChain::EMPTY,
    }
}

/// The client world as a drawn frame's pass reads it: owners through
/// the model's lookups (`ClientWorld` [`LightRooms`]), the local player at
/// its predicted 16.16 position, the blocks-light test over the client
/// DRLG collision (mask 0x22).
///
/// Other moving units are at the model's 16.16 position
/// ([`super::model_feed::unit_position`]: the walk track, else the cell
/// centre), static units at their sub-tile `<< 16`.
struct FrameOwners<'a> {
    world: &'a ClientWorld,
    local: Option<(UnitKey, (u32, u32))>,
    drlg: Option<&'a d2_sim::drlg::Drlg>,
}

impl FrameOwners<'_> {
    /// The blocks-light flag of sub-tile `(x, y)`; with no client DRLG
    /// (or no player room) nothing blocks.
    fn blocks(&self, x: i32, y: i32) -> bool {
        self.drlg
            .is_some_and(|d| blocks_light(d.collision_at(x, y)))
    }
}

impl LightRooms for FrameOwners<'_> {
    fn owner_position(&self, owner: &Owner) -> Option<(i32, i32)> {
        if let Some((x, y)) = self.world.client_missile_pos(owner) {
            return Some((x as i32, y as i32));
        }
        let u = self.world.light_owner(owner)?;
        if let Some((key, (x, y))) = self.local {
            if key == u.key && !owner.client_only {
                return Some((x as i32, y as i32));
            }
        }
        // A dynamic path's precise 16.16 position, the static path's
        // sub-tile `<< 16`.
        match super::model_feed::unit_position(u) {
            Ok(UnitPosition::Moving { x16, y16 }) => Some((x16 as i32, y16 as i32)),
            _ => {
                let (x, y) = u.cell();
                Some((i32::from(x) << 16, i32::from(y) << 16))
            }
        }
    }

    fn owner_subtile(&self, owner: &Owner) -> Option<(i32, i32)> {
        self.world.owner_subtile(owner)
    }

    fn owner_room(&self, owner: &Owner) -> Option<RoomId> {
        self.world.owner_room(owner)
    }

    fn cell_room(&self, room: RoomId, x: i32, y: i32) -> Option<RoomId> {
        self.world.cell_room(room, x, y)
    }
}

impl LightWorld for FrameOwners<'_> {
    fn is_local_player(&self, owner: &Owner) -> bool {
        !owner.client_only
            && self
                .world
                .local_player
                .is_some_and(|k| u32::from(k.unit_type) == owner.unit_type && k.guid == owner.guid)
    }

    fn owner_blocks(&self, _: &Owner, x: i32, y: i32) -> bool {
        self.blocks(x, y)
    }
}

impl PreviewLight {
    /// The ambient of a room of `level`: the scripted override
    /// when it has a colour, else the level's own, else the act's
    /// `env`.
    fn room_ambient(
        &self,
        world: &ClientWorld,
        level: u32,
        env: Ambient,
    ) -> Result<Ambient, String> {
        // Client quest byte 1, read only in level 8 while the Den
        // flag is 0; no 0x5E yet there is fatal 0x60 in the base game.
        let quest = if level == crate::rules::lighting::overrides::LEVEL_DEN_OF_EVIL
            && !world.overrides.den_flag
        {
            world
                .client_quest_byte(1)
                .ok_or("fatal 0x60: client quest byte 1 read before any S→C 0x5E")?
        } else {
            0
        };
        let o = world.overrides.ambient(level, quest);
        if o.r != 0 || o.g != 0 || o.b != 0 {
            return Ok(Ambient {
                i: o.i,
                r: o.r,
                g: o.g,
                b: o.b,
            });
        }
        Ok(self
            .sources
            .as_ref()
            .and_then(|s| level_ambient(&s.levels, level))
            .unwrap_or(env))
    }

    /// The ambient input: the player room's ambient and the near
    /// list (its adjacency array), each with its own level
    /// ambient and sub-tile rectangle.
    fn scene(&self, world: &ClientWorld, env: Ambient, level: u32) -> Result<AmbientScene, String> {
        let mut near = Vec::new();
        if let (Some(own), Some(drlg), Some(active)) = (
            world.local_room(),
            world.drlg.as_ref(),
            world.active_rooms.as_ref(),
        ) {
            for id in drlg.adjacency(own.room) {
                let Some(r) = active.iter().find(|a| a.room == id) else {
                    continue;
                };
                near.push(NearRoom {
                    rect: (r.x0, r.y0, r.w, r.h),
                    ambient: self.room_ambient(world, u32::from(r.level), env)?,
                    is_player_room: id == own.room,
                });
            }
        }
        Ok(AmbientScene {
            player_ambient: self.room_ambient(world, level, env)?,
            near,
        })
    }

    pub fn new() -> Self {
        PreviewLight {
            fullbright: fullbright_requested(),
            ..PreviewLight::default()
        }
    }

    /// The frame's light, `None` in full bright or before the first
    /// refresh.
    pub fn frame(&self) -> Option<&FrameLight> {
        if self.fullbright {
            return None;
        }
        self.frame.as_ref()
    }

    /// The light quality `q` of the next refreshes, `None` for
    /// [`QUALITY`].
    pub fn set_quality(&mut self, q: Option<u8>) {
        self.quality = q;
    }

    /// The unit under the cursor this frame.
    pub fn set_hover(&mut self, unit: Option<UnitKey>) {
        self.look.hover = unit;
    }

    /// The monsters' palette shifts (`palshift`).
    pub fn set_shifts(&mut self, shifts: Option<super::palshift::PalShifts>) {
        self.look.shifts = shifts;
    }

    /// Reads and pushes the palette shift maps of the monsters in view
    /// (once per frame, before the build).
    pub fn ensure_shifts(&mut self, world: &ClientWorld, maps: &mut crate::scene::MapTable) {
        if let Some(s) = self.look.shifts.as_mut() {
            let units = world.view_units();
            let refs: Vec<&ClientUnit> = units.iter().map(|u| u.as_ref()).collect();
            s.ensure(&refs, &world.palshift_classes, world.difficulty, maps);
        }
    }

    /// Updates monster palette shifts, worn item colormaps, and ethereal flags for the frame.
    pub fn ensure_looks(
        &mut self,
        world: &ClientWorld,
        source: Option<&dyn crate::assets::path::FileSource>,
        assets: &mut super::ViewAssets,
    ) {
        use crate::bridge::items::{self, mode};
        use crate::bridge::world::{KindData, MONSTER, PLAYER};
        use crate::rules::unit_composite::ItemLook;

        self.ensure_shifts(world, &mut assets.maps);
        if self.color_tables.is_none() {
            if let Some(src) = source {
                self.color_tables =
                    Some(super::unit_assets::ItemColorTables::live(src).map(Arc::new));
            }
        }
        self.look.worn.clear();
        self.look.monster_ethereal.clear();

        let tables = self.color_tables.as_ref().and_then(|t| t.as_ref()).cloned();
        let mut by_player: BTreeMap<UnitKey, Vec<(items::ItemView, u32)>> = BTreeMap::new();
        for item in items::items(world) {
            let Some(owner) = item.owner else { continue };
            let model_flags = match world.units.get(&item.key).map(|u| &u.kind) {
                Some(KindData::Item(d)) => d.flags,
                _ => 0,
            };
            let flags = item.flags | model_flags;
            if owner.unit_type == MONSTER && flags & ITEM_FLAG_ETHEREAL != 0 {
                self.look.monster_ethereal.insert(owner);
            }
            if owner.unit_type == PLAYER
                && item.mode == mode::BODY
                && !item.store
                && (1..=11).contains(&item.body)
            {
                by_player.entry(owner).or_default().push((item, flags));
            }
        }

        let mut need_palettes = false;
        if let Some(tables) = tables.as_ref() {
            for (owner, mut list) in by_player {
                list.sort_by_key(|(it, _)| it.body);
                let owner_unit = world.units.get(&owner);
                let mut rows = Vec::with_capacity(list.len());
                for (it, flags) in list {
                    let Some(code) = it.code else { continue };
                    let key = super::unit_assets::code4(code);
                    let Some(row) = tables.items.get(&key).copied() else {
                        continue;
                    };
                    rows.push((it, flags, row));
                }
                let in_use = rows.iter().position(|(it, flags, row)| {
                    matches!(it.body, 4 | 5) && row.weapon && flags & (0x100 | 0x4000) == 0
                });
                let mut items_arr = [None; 16];
                let mut colors = [None; 16];
                let mut ethereal = [false; 16];
                let mut item_trans = [None; 16];
                for c in 0u8..16 {
                    let ci = usize::from(c);
                    for (idx, (it, flags, row)) in rows.iter().enumerate() {
                        let matched = if matches!(row.type_class, 2 | 3 | 12) {
                            match c {
                                6 => in_use != Some(idx),
                                5 => in_use == Some(idx),
                                _ => false,
                            }
                        } else {
                            row.component == c
                        };
                        if matched {
                            items_arr[ci] = Some(ItemLook {
                                flags: *flags,
                                gfx: row.gfx,
                            });
                            ethereal[ci] = flags & ITEM_FLAG_ETHEREAL != 0;
                            item_trans[ci] = Some(row.trans);
                            let col = tables.world_color(world, owner_unit, it);
                            if col.is_some() {
                                need_palettes = true;
                            }
                            colors[ci] = col;
                            break;
                        }
                    }
                }
                let item_maps = !owner_unit
                    .is_some_and(|u| u.states.iter().any(|s| tables.green_states.contains(s)));
                self.look.worn.insert(
                    owner,
                    WornLook {
                        items: items_arr,
                        colors,
                        ethereal,
                        item_trans,
                        item_maps,
                    },
                );
            }
        }
        if need_palettes && assets.item_palettes.is_none() {
            if let Some(src) = source {
                super::unit_assets::ensure_item_palettes(src, assets);
            }
        }
        self.look.item_palettes = assets.item_palettes;
    }

    pub fn look(&self) -> &PreviewLook {
        &self.look
    }

    /// The frame's light (once per drawn frame, before the build):
    /// the ambient fill, the blocks-light flags,
    /// then over the client's kept list `lights`: each
    /// record's position from its owner, its radius walk, dying
    /// records removed, the contribution by kind, kind-2 caches
    /// built once and kept until a radius change or a new room drops them
    /// (last paragraph). `local_at` is the predicted 16.16
    /// position of the local player.
    pub fn refresh(
        &mut self,
        world: &ClientWorld,
        lights: &mut LightList,
        local_at: Option<(UnitKey, (u32, u32))>,
        tables: Option<&ShadeTables>,
    ) {
        self.frame = None;
        self.look.local = None;
        self.look.tables = tables.copied();
        let (Some(tables), false) = (tables, self.fullbright) else {
            return;
        };
        let Some(player) = world.local() else {
            return;
        };
        let local_at = local_at.filter(|(key, _)| *key == player.key);
        let at = match local_at {
            Some((_, (x, y))) => subtile_of(x, y),
            None => player
                .position
                .map_or((0, 0), |(x, y)| (i32::from(x), i32::from(y))),
        };
        self.look.local = Some((player.key, at));
        let level = world.player_level().map_or(0, u32::from);
        if self.periods.is_none() {
            self.periods = PeriodTables::builtin().ok();
        }
        let Some(periods) = self.periods else {
            return;
        };
        // The model's record, stepped once per client update by the
        // bridge and set by S→C 0x53 / 0x5D; the map
        // build only reads it. Before the act's record exists: a fresh
        // one (creation values).
        let env = world
            .environment
            .unwrap_or_else(|| Environment::new(&periods, 0));
        let a: EnvAmbient = env.ambient();
        let ambient = Ambient {
            i: a.i,
            r: a.r,
            g: a.g,
            b: a.b,
        };
        self.env_cell = crate::rules::lighting::map::LightCell {
            blocks: 0,
            i: a.i,
            r: a.r,
            g: a.g,
            b: a.b,
        };
        let scene = match self.scene(world, ambient, level) {
            Ok(scene) => scene,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let drlg = world.drlg.as_ref().filter(|_| world.local_room().is_some());
        let owners = FrameOwners {
            world,
            local: local_at,
            drlg: drlg.map(|d| &d.drlg),
        };
        let mut map = LightMap::new(at);
        map.fill_ambient(Some(&scene));
        map.fill_blocks(&|x, y| owners.blocks(x, y));
        // A fatal case of the base game stops the list walk; the map
        // keeps what the records before it gave.
        self.error = lights
            .frame(&mut map, self.quality.unwrap_or(QUALITY), &owners)
            .err()
            .map(|e| e.to_string());
        self.frame = Some(FrameLight {
            tables: *tables,
            map,
        });
    }

    /// The last refresh's failure (a base-game fatal case), if any.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The per-block shades of a tile; empty
    /// in full bright or when the tile keeps its flat shade. `fade`: the
    /// record's alpha byte and fade state.
    #[allow(clippy::too_many_arguments)]
    pub fn block_shades(
        &self,
        kind: TileKind,
        dt1: &Dt1Facts,
        cell: (i32, i32),
        fade: (u8, u8),
        blend: crate::scene::BlendOp,
        blocks: &[crate::rules::BlockRect],
        grids: &[(u8, u8)],
    ) -> Vec<crate::rules::BlockShade> {
        let Some(f) = self.frame() else {
            return Vec::new();
        };
        super::preview_blocks::block_shades(
            f,
            self.env_cell,
            kind,
            dt1,
            cell,
            fade,
            blend,
            blocks,
            grids,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn block_shades_arc(
        &self,
        kind: TileKind,
        dt1: &Dt1Facts,
        cell: (i32, i32),
        fade: (u8, u8),
        blend: crate::scene::BlendOp,
        blocks: &[crate::rules::BlockRect],
        grids: &[(u8, u8)],
    ) -> Arc<[crate::rules::BlockShade]> {
        let Some(f) = self.frame() else {
            return Arc::default();
        };
        super::preview_blocks::block_shades_arc(
            f,
            self.env_cell,
            kind,
            dt1,
            cell,
            fade,
            blend,
            blocks,
            grids,
        )
    }

    /// The tile `light` digest of the rendering facts
    /// ([`super::preview_blocks::tile_light_bytes`]: SHA-256, first 16 hex
    /// digits); `None` in full bright or for a shadow tile.
    pub fn tile_light_digest(
        &self,
        kind: TileKind,
        dt1: &Dt1Facts,
        cell: (i32, i32),
        fade_state: u8,
    ) -> Option<String> {
        let f = self.frame()?;
        let bytes =
            super::preview_blocks::tile_light_bytes(f, self.env_cell, kind, dt1, cell, fade_state)?;
        Some(crate::facts::sha256_hex(&bytes)[..16].to_owned())
    }

    /// The flat shade of a tile, `None` in full bright.
    pub fn tile_chain(
        &self,
        kind: TileKind,
        dt1: &Dt1Facts,
        cell: (i32, i32),
    ) -> Option<ShadeChain> {
        let f = self.frame()?;
        let v = tile_light_byte(&f.map, self.env_cell.i, kind, dt1, cell);
        Some(chain_of(&f.tables, v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::world::PLAYER;
    use crate::scene::MapTable;

    fn tables() -> ShadeTables {
        let pl2 =
            d2_formats::palette::Pl2::parse(&super::super::tile_assets::tests::pl2()).unwrap();
        ShadeTables::push(&mut MapTable::new(), &pl2)
    }

    /// A drawn frame's light pass over the model's kept list, as
    /// `present.rs` runs it (`Bridge::light_frame`).
    fn refresh(
        l: &mut PreviewLight,
        w: &mut ClientWorld,
        at: Option<(UnitKey, (u32, u32))>,
        t: &ShadeTables,
    ) {
        let mut lights = std::mem::take(&mut w.lights);
        l.refresh(w, &mut lights, at, Some(t));
        w.lights = lights;
    }

    /// The local player as 0x59 leaves it: its light record (player
    /// row) in the model's list.
    fn local_player(w: &mut ClientWorld, key: UnitKey, at: (u16, u16)) {
        let mut u = ClientUnit::new(key);
        u.position = Some(at);
        w.units.insert(key, u);
        w.local_player = Some(key);
        crate::bridge::msg::lighting::player_light(w, key);
    }

    fn dark() -> Ambient {
        Ambient {
            i: 32,
            r: 32,
            g: 32,
            b: 32,
        }
    }

    #[test]
    fn tile_light_follows_the_radius_and_drops_outside_it() {
        let player = (100, 100);
        let map = build_map(player, dark(), &[(player, 6, (255, 255, 255))]);
        let dt1 = Dt1Facts::default();
        let floor = TileKind::Floor { layer: 1 };
        // Tile (20, 20): centre sub-tile 102, two from the player.
        let near = tile_light_byte(&map, 32, floor, &dt1, (20, 20));
        let far = tile_light_byte(&map, 32, floor, &dt1, (20 + 4, 20));
        assert!(near > 32 + 40, "near the light: {near}");
        assert_eq!(far, 32, "outside the radius: ambient");
        let t = tables();
        assert_ne!(chain_of(&t, near), chain_of(&t, far));
        assert_eq!(chain_of(&t, 0xFF), ShadeChain::EMPTY);
    }

    #[test]
    fn only_the_hover_target_is_highlighted() {
        let (a, b) = (UnitKey::new(PLAYER, 1), UnitKey::new(PLAYER, 2));
        let mut light = PreviewLight::default();
        light.set_hover(Some(b));
        assert!(!light.look().is_hovered(&ClientUnit::new(a)));
        assert!(light.look().is_hovered(&ClientUnit::new(b)));
        light.set_hover(None);
        assert!(!light.look().is_hovered(&ClientUnit::new(b)));
    }

    #[test]
    fn unlit_floor_and_high_roof_are_special() {
        let map = build_map((50, 50), dark(), &[]);
        let unlit = Dt1Facts {
            material: 0x100,
            ..Dt1Facts::default()
        };
        assert_eq!(
            tile_light_byte(&map, 77, TileKind::Floor { layer: 1 }, &unlit, (10, 10)),
            0xFF
        );
        let roof = Dt1Facts {
            roof_height: 3,
            ..Dt1Facts::default()
        };
        assert_eq!(
            tile_light_byte(&map, 77, TileKind::Roof { pass: 1 }, &roof, (10, 10)),
            77
        );
    }

    #[test]
    fn refresh_lights_the_player_and_darkens_far_cells() {
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (4000, 4000));
        let t = tables();
        let mut light = PreviewLight::default();
        refresh(&mut light, &mut w, None, &t);
        let f = light.frame().expect("frame light");
        let at = f.map.read(8 * 4000, 8 * 4000).i;
        let far = f.map.read(8 * (4000 + 20), 8 * 4000).i;
        assert!(at > far, "lit {at} > outside the radius {far}");
        // The unit's light is the cell at its sub-tile.
        let unit = w.units.get(&key).unwrap();
        assert_eq!(light.look().light_subtile(unit).unwrap(), (4000, 4000));
        // Stat 89 widens the radius.
        let mut w2 = w.clone();
        // The stat write runs the player list's callback,
        // as S→C 0x20 does in the model.
        w2.units.get_mut(&key).unwrap().stats.insert(89, 4);
        crate::bridge::msg::lighting::player_light_stat(&mut w2, key, 89, 0, 4);
        let mut wide = PreviewLight::default();
        refresh(&mut wide, &mut w2, None, &t);
        let edge = (4000 + 16, 4000);
        assert!(
            wide.frame().unwrap().map.read(8 * edge.0, 8 * edge.1).i
                > f.map.read(8 * edge.0, 8 * edge.1).i
        );
    }

    #[test]
    fn a_cell_in_no_room_blocks_light() {
        assert!(blocks_light(None));
        assert!(blocks_light(Some(0x02)));
        assert!(blocks_light(Some(0x20)));
        assert!(!blocks_light(Some(0x01 | 0x04 | 0x10 | 0x40)));
        assert!(!blocks_light(Some(0)));
    }

    // (position `(P >> 13) + 4`; test vector: sub-tile 100, fraction 0 → 804)
    #[test]
    fn the_player_light_sits_at_its_precise_position() {
        assert_eq!(light_pos_of(100 << 16, 100 << 16), (804, 804));
        // Three quarters into sub-tile 100: 800 + 6 + 4.
        assert_eq!(light_pos_of((100 << 16) + 0xC000, 100 << 16), (810, 804));
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (100, 100));
        let t = tables();
        let mut map = |x16: u32| {
            let mut l = PreviewLight::default();
            refresh(&mut l, &mut w, Some((key, (x16, 100 << 16))), &t);
            l.frame().unwrap().map.clone()
        };
        let whole = map(100 << 16);
        let frac = map((100 << 16) + 0xC000);
        // Cell 110's corner 880 is 76 (whole) or 70 (frac) away,
        // cell 90's corner 720 is 84 or 90: the light moved right.
        let i = |m: &LightMap, sx: i32| m.read(8 * sx, 8 * 100).i;
        assert!(i(&frac, 110) > i(&whole, 110));
        assert!(i(&frac, 90) < i(&whole, 90));
    }

    // (the 0x53 setter's record is what the ambient reads)
    #[test]
    fn a_new_environment_record_reaches_the_ambient() {
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (4000, 4000));
        let t = tables();
        let far = (8 * 4000 + 8 * 40, 8 * 4000);
        let mut light = PreviewLight::default();
        refresh(&mut light, &mut w, None, &t);
        assert_eq!(light.frame().unwrap().map.read(far.0, far.1).i, 128);
        // Noon (90 degrees, index 2): gives 255.
        let periods = PeriodTables::builtin().unwrap();
        let mut env = Environment::new(&periods, 0);
        env.ticks = 90 * 128;
        // As the bridge's client update leaves it: the map
        // build reads the record, it no longer steps it.
        env.update(&periods, 0);
        w.environment = Some(env);
        refresh(&mut light, &mut w, None, &t);
        assert_eq!(light.frame().unwrap().map.read(far.0, far.1).i, 255);
    }

    #[test]
    fn each_light_contributes_by_its_kind() {
        let scene = AmbientScene {
            player_ambient: dark(),
            near: Vec::new(),
        };
        // A wall column at sub-tile x = 103 between the light (100, 100)
        // and the cell (106, 100).
        let wall = |x: i32, _: i32| x == 103;
        let at = |kind, blocks: &dyn Fn(i32, i32) -> bool| {
            let l = SourceLight::at_subtile((100, 100), 8, (255, 255, 255), kind);
            build_map_eighths((100, 100), &scene, blocks, &[l]).read(8 * 106, 8 * 100)
        };
        for kind in [LightKind::Shadowed, LightKind::Cached] {
            let (open, shut) = (at(kind, &|_, _| false), at(kind, &wall));
            assert!(shut.i < open.i, "{kind:?}: {} < {}", shut.i, open.i);
        }
        // Kind 1 (missiles, other players) shines through.
        assert_eq!(
            at(LightKind::Plain, &wall),
            at(LightKind::Plain, &|_, _| false)
        );
        // Without walls every kind lights alike (with S = 0).
        let open = at(LightKind::Plain, &|_, _| false);
        assert_eq!(at(LightKind::Shadowed, &|_, _| false).i, open.i);
        assert_eq!(at(LightKind::Cached, &|_, _| false).i, open.i);
    }

    #[test]
    fn drawn_frames_do_not_step_the_environment() {
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (4000, 4000));
        let t = tables();
        let far = (8 * 4000 + 8 * 40, 8 * 4000);
        let periods = PeriodTables::builtin().unwrap();
        // Mid-morning: the intensity changes with every update.
        let mut env = Environment::new(&periods, 0);
        env.ticks = 45 * 128;
        env.update(&periods, 0);
        w.environment = Some(env);
        let mut light = PreviewLight::default();
        // More drawn frames than one degree's ticks (speed 128): per-frame
        // stepping would move the intensity.
        let mut stepped = env;
        for _ in 0..200 {
            stepped.update(&periods, 0);
        }
        assert_ne!(stepped.ambient().i, env.ambient().i);
        for _ in 0..200 {
            refresh(&mut light, &mut w, None, &t);
            assert_eq!(
                light.frame().unwrap().map.read(far.0, far.1).i,
                env.ambient().i
            );
        }
    }

    #[test]
    fn the_levels_ambient_replaces_the_environments_when_it_has_a_colour() {
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (4000, 4000));
        let t = tables();
        let far = (8 * 4000 + 8 * 40, 8 * 4000);
        let mut plain = PreviewLight::default();
        refresh(&mut plain, &mut w, None, &t);
        // Level 0 (no room): the row's own ambient needs a colour.
        let rows = super::super::light_sources::LightRows {
            levels: vec![(99, 255, 255, 255)],
        };
        let mut lit = PreviewLight {
            sources: Some(std::sync::Arc::new(rows)),
            ..PreviewLight::default()
        };
        refresh(&mut lit, &mut w, None, &t);
        assert_eq!(lit.frame().unwrap().map.read(far.0, far.1).i, 99);
        assert_ne!(plain.frame().unwrap().map.read(far.0, far.1).i, 99);
    }

    #[test]
    fn a_monster_light_lights_its_surroundings() {
        use crate::bridge::world::{MonsterClass, MONSTER};
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (4000, 4000));
        let mk = UnitKey::new(MONSTER, 9);
        let mut m = ClientUnit::new(mk);
        m.class = 0;
        m.mode = 1;
        m.position = Some((4000, 4018));
        w.units.insert(mk, m);
        let t = tables();
        let probe = (8 * 4000, 8 * 4018);
        let mut plain = PreviewLight::default();
        refresh(&mut plain, &mut w, None, &t);
        let dark = plain.frame().unwrap().map.read(probe.0, probe.1).i;
        // The monster init's light (0xAC, `monstats2` `Light` 6).
        let class = MonsterClass {
            light: 6,
            light_rgb: (255, 255, 255),
            ..MonsterClass::default()
        };
        crate::bridge::msg::lighting::monster_light(&mut w, mk, &class);
        let mut lit = PreviewLight::default();
        refresh(&mut lit, &mut w, None, &t);
        assert!(lit.frame().unwrap().map.read(probe.0, probe.1).i > dark);
    }

    #[test]
    fn a_resting_monsters_light_sits_at_its_cell_centre() {
        use crate::bridge::world::{MONSTER, OBJECT};
        let mut w = ClientWorld::default();
        let mk = UnitKey::new(MONSTER, 9);
        let mut m = ClientUnit::new(mk);
        m.position = Some((4000, 4018));
        w.units.insert(mk, m);
        let ok = UnitKey::new(OBJECT, 3);
        let mut o = ClientUnit::new(ok);
        o.position = Some((4002, 4019));
        w.units.insert(ok, o);
        let owners = FrameOwners {
            world: &w,
            local: None,
            drlg: None,
        };
        let owner = |t: u8, guid| Owner {
            unit_type: u32::from(t),
            guid,
            client_only: false,
        };
        // A dynamic path: the 16.16 position, the cell centre at rest.
        assert_eq!(
            owners.owner_position(&owner(MONSTER, 9)),
            Some(((4000 << 16) | 0x8000, (4018 << 16) | 0x8000))
        );
        // A static path: the sub-tile `<< 16`.
        assert_eq!(
            owners.owner_position(&owner(OBJECT, 3)),
            Some((4002 << 16, 4019 << 16))
        );
    }

    #[test]
    fn the_kept_list_walks_radii_keeps_caches_and_drops_the_dead() {
        use crate::bridge::drlg::DrlgRoomId;
        use crate::bridge::world::OBJECT;
        use crate::rules::lighting::records::LightKind;
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (4000, 4000));
        // A torch (kind 2) in room 1, `Lit` 12: radius 6.
        let ok = UnitKey::new(OBJECT, 5);
        let mut o = ClientUnit::new(ok);
        o.position = Some((4004, 4000));
        w.units.insert(ok, o);
        w.room_units.place(ok, Some(DrlgRoomId(1)));
        crate::bridge::msg::lighting::object_light(&mut w, ok, 12, (255, 255, 255));
        let torch = crate::bridge::msg::lighting::unit_light(&w, ok).unwrap();
        let t = tables();
        let mut light = PreviewLight::default();
        refresh(&mut light, &mut w, None, &t);
        assert_eq!(light.error(), None);
        let rec = w.lights.get(torch).unwrap();
        assert!(rec.cache_valid && rec.radius == 48);
        // Built once and kept; a mark in the cache survives the
        // next frame (no rebuild).
        w.lights.get_mut(torch).unwrap().cache[0] = 12_345;
        refresh(&mut light, &mut w, None, &t);
        assert_eq!(w.lights.get(torch).unwrap().cache[0], 12_345);
        // A mode with `Lit` 16 sets the target 8 (object row): the
        // radius walks there by 8 per drawn frame and each step
        // drops the cache (rebuilt for the frame).
        crate::bridge::msg::lighting::object_light(&mut w, ok, 16, (255, 255, 255));
        refresh(&mut light, &mut w, None, &t);
        let rec = w.lights.get(torch).unwrap();
        assert_eq!((rec.radius, rec.target), (56, 64));
        assert!(rec.cache_valid && rec.cache[0] != 12_345);
        refresh(&mut light, &mut w, None, &t);
        refresh(&mut light, &mut w, None, &t);
        assert_eq!(w.lights.get(torch).unwrap().radius, 64);
        // A dying light shrinks by 8 per frame and is removed
        // once below 1.
        let dying = w
            .lights
            .create(
                None,
                (8 * 4002 + 4, 8 * 4000 + 4),
                LightKind::Plain,
                2,
                255,
                1,
                2,
                3,
            )
            .unwrap();
        w.lights.die(dying).unwrap();
        refresh(&mut light, &mut w, None, &t);
        assert_eq!(w.lights.get(dying).map(|r| r.radius), Some(8));
        refresh(&mut light, &mut w, None, &t);
        assert!(w.lights.get(dying).is_none());
    }

    #[test]
    fn the_den_glow_reads_the_clients_quest_byte() {
        use crate::bridge::drlg::DrlgRoomId;
        use crate::bridge::world::ActiveRoom;
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (4000, 4000));
        // The local player in a room of level 8, Den flag 0, counter −1.
        w.active_rooms = Some(vec![ActiveRoom {
            x0: 3900,
            y0: 3900,
            w: 200,
            h: 200,
            level: 8,
            room: DrlgRoomId(1),
        }]);
        w.room_units.place(key, Some(DrlgRoomId(1)));
        let t = tables();
        let far = (8 * 4000 + 8 * 40, 8 * 4000);
        let mut light = PreviewLight::default();
        // No 0x5E yet: the base game is fatal 0x60; no light map.
        refresh(&mut light, &mut w, None, &t);
        assert!(light.frame().is_none());
        assert!(light.error().unwrap().contains("0x60"));
        // Quest byte 1 = 0: no glow, the act ambient.
        let mut a = [0u8; 37];
        w.quest_availability = Some(a);
        refresh(&mut light, &mut w, None, &t);
        let plain = light.frame().unwrap().map.read(far.0, far.1);
        assert_ne!((plain.r, plain.g, plain.b), (255, 64, 48));
        // Set: the red glow, I = 80 while the Den counter is −1.
        a[1] = 1;
        w.quest_availability = Some(a);
        refresh(&mut light, &mut w, None, &t);
        let glow = light.frame().unwrap().map.read(far.0, far.1);
        assert_eq!((glow.i, glow.r, glow.g, glow.b), (80, 255, 64, 48));
    }

    #[test]
    fn fullbright_gives_no_frame_light() {
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        w.units.insert(key, ClientUnit::new(key));
        w.local_player = Some(key);
        let t = tables();
        let mut light = PreviewLight {
            fullbright: true,
            ..PreviewLight::default()
        };
        refresh(&mut light, &mut w, None, &t);
        assert!(light.frame().is_none());
        assert!(light
            .tile_chain(TileKind::Wall, &Dt1Facts::default(), (1, 1))
            .is_none());
    }

    #[test]
    fn the_model_feed_states_the_light_unless_fullbright() {
        use crate::world_view::feed::{NoFeed, ViewFeed};
        use crate::world_view::model_feed::ModelFeed;
        use crate::world_view::preview::Preview;
        let mut w = ClientWorld::default();
        let key = UnitKey::new(PLAYER, 1);
        local_player(&mut w, key, (900, 900));
        let t = tables();
        let mut feed = ModelFeed::<NoFeed>::default().with_preview(Preview::default());
        assert!(feed.light(&w).unwrap().is_none(), "before the first frame");
        refresh(&mut feed.preview.as_mut().unwrap().light, &mut w, None, &t);
        let l = feed.light(&w).unwrap().expect("lit");
        assert!(l.light.map.read(8 * 900, 8 * 900).i > l.light.map.read(8 * 940, 8 * 900).i);
        feed.preview.as_mut().unwrap().light.fullbright = true;
        refresh(&mut feed.preview.as_mut().unwrap().light, &mut w, None, &t);
        assert!(feed.light(&w).unwrap().is_none());
    }

    fn test_bin_table(rec_size: usize, rows: &[Vec<u8>]) -> Vec<u8> {
        let mut out = (rows.len() as u32).to_le_bytes().to_vec();
        for r in rows {
            assert_eq!(r.len(), rec_size);
            out.extend_from_slice(r);
        }
        out
    }

    fn test_body_stream(
        flags: u32,
        body: u8,
        code: &[u8; 4],
        quality: u8,
        extra: &[(u32, u32)],
    ) -> Vec<u8> {
        let mut bits: Vec<(u32, u32)> = vec![
            (flags, 32),
            (0x65, 10),
            (1, 3), // BODY
            (u32::from(body), 4),
            (0, 4),
            (0, 4),
            (0, 3),
            (u32::from_le_bytes(*code), 32),
            (0, 3), // filled
            (1, 7), // ilvl
            (u32::from(quality), 4),
            (0, 1), // no gfx
            (0, 1), // no auto_affix
        ];
        bits.extend_from_slice(extra);
        let (mut out, mut acc, mut n) = (Vec::new(), 0u64, 0);
        for (v, w) in bits {
            acc |= u64::from(v) << n;
            n += w;
            while n >= 8 {
                out.push(acc as u8);
                acc >>= 8;
                n -= 8;
            }
        }
        if n > 0 {
            out.push(acc as u8);
        }
        out
    }

    fn dummy_req(component: u8) -> ComponentRequest<'static> {
        use crate::composite::Slot;
        use d2_formats::cof::{Cof, CofLayer};
        let layer = CofLayer {
            component,
            shadow: 0,
            selectable: 0,
            override_translucency: 0,
            new_translucency: 0,
            weapon_class: *b"hth\0",
        };
        let cof = Box::leak(Box::new(Cof {
            layers_count: 1,
            frames: 1,
            directions: 1,
            version: 0,
            unknown: [0; 4],
            x_min: 0,
            x_max: 0,
            y_min: 0,
            y_max: 0,
            animation_rate: 256,
            layers: vec![layer],
            events: vec![0],
            event_padding: Vec::new(),
            draw_order: vec![component],
        }));
        ComponentRequest {
            cof,
            dir: 0,
            frame: 0,
            slot: Slot {
                slot: 0,
                component,
                layer: 0,
            },
            layer: &cof.layers[0],
        }
    }

    #[test]
    fn worn_item_color_and_ethereal_and_ghostly_reach_preview_look() {
        use crate::assets::path::MemorySource;
        use crate::bridge::items::ITEM;
        use crate::bridge::world::{ItemData, ItemRecord, KindData, MonsterData, MONSTER};
        use crate::rules::blend::unit_override;
        use crate::rules::lighting::view::layer_mode;
        use crate::rules::shading::{ITEM_PALETTE_FILES, ITEM_PALETTE_MAPS, MAP_BYTES};
        use crate::rules::unit_composite::component::{LA, RH, TR};
        use crate::world_view::preview::Preview;
        use crate::world_view::tile_assets::TileAssets;
        use crate::world_view::ViewAssets;
        use d2_data::tables::{Armor, Itemtypes, Record, Uniqueitems, Weapons};
        use d2_formats::palette::{Palette, Rgb};

        let mut src = MemorySource::default();
        for (ti, name) in ITEM_PALETTE_FILES.iter().enumerate() {
            let mut bytes = Vec::with_capacity(usize::from(ITEM_PALETTE_MAPS) * MAP_BYTES);
            for c in 0..ITEM_PALETTE_MAPS {
                bytes.extend_from_slice(&[((ti as u8 + 1) << 4) | c; MAP_BYTES]);
            }
            src.insert(
                &crate::world_view::panel_art::item_palette_name(name),
                bytes,
            );
        }
        let mut types = vec![vec![0u8; Itemtypes::SIZE]; 46];
        types[45][0..4].copy_from_slice(b"weap");
        src.insert(
            &d2_data::bin::excel_path("itemtypes.bin"),
            test_bin_table(Itemtypes::SIZE, &types),
        );
        // Armor "qui " on torso (component 1), transform = 2, non-lit gfx.
        let mut qui = vec![0u8; Armor::SIZE];
        qui[128..132].copy_from_slice(b"qui ");
        qui[144..148].copy_from_slice(b"qui ");
        qui[277] = TR; // component
        qui[286..288].copy_from_slice(&3u16.to_le_bytes());
        qui[321] = 2; // transform
        src.insert(
            &d2_data::bin::excel_path("armor.bin"),
            test_bin_table(Armor::SIZE, &[qui]),
        );
        // Weapon "ssd " on RH (component 5, 1hs, weapon type 45).
        let mut ssd = vec![0u8; Weapons::SIZE];
        ssd[128..132].copy_from_slice(b"ssd ");
        ssd[144..148].copy_from_slice(b"ssd ");
        ssd[192..196].copy_from_slice(b"1hs ");
        ssd[277] = RH;
        ssd[286..288].copy_from_slice(&45u16.to_le_bytes());
        ssd[321] = 1; // transform
        src.insert(
            &d2_data::bin::excel_path("weapons.bin"),
            test_bin_table(Weapons::SIZE, &[ssd]),
        );
        let mut uniq = vec![0u8; Uniqueitems::SIZE];
        uniq[40..44].copy_from_slice(b"qui ");
        uniq[56] = 5; // chrtransform
        src.insert(
            &d2_data::bin::excel_path("uniqueitems.bin"),
            test_bin_table(Uniqueitems::SIZE, &[uniq]),
        );

        let mut w = ClientWorld::default();
        let pk = UnitKey::new(PLAYER, 1);
        local_player(&mut w, pk, (100, 100));
        // Unique torso armor (body 3).
        let armor_key = UnitKey::new(ITEM, 10);
        let mut au = ClientUnit::new(armor_key);
        au.kind = KindData::Item(ItemData {
            last: Some(ItemRecord {
                id: 0x9C,
                action: 0,
                category: 0,
                owner: Some(pk),
                seq: 0,
                stream: test_body_stream(0x10, 3, b"qui ", 7, &[(0, 12)]),
            }),
            ..ItemData::default()
        });
        w.units.insert(armor_key, au);
        // Ethereal sword (body 4, flag 0x400000).
        let sw_key = UnitKey::new(ITEM, 11);
        let mut su = ClientUnit::new(sw_key);
        su.kind = KindData::Item(ItemData {
            last: Some(ItemRecord {
                id: 0x9C,
                action: 0,
                category: 0,
                owner: Some(pk),
                seq: 0,
                stream: test_body_stream(0x400010, 4, b"ssd ", 2, &[]),
            }),
            ..ItemData::default()
        });
        w.units.insert(sw_key, su);
        // Ghostly monster (flags & 0x40 != 0).
        let gk = UnitKey::new(MONSTER, 20);
        let mut gu = ClientUnit::new(gk);
        gu.position = Some((102, 100));
        gu.kind = KindData::Monster(Box::new(MonsterData {
            flags: 0x40,
            ..MonsterData::default()
        }));
        w.units.insert(gk, gu);

        let mut assets = ViewAssets::new(Palette {
            colors: [Rgb::default(); 256],
        });
        let mut preview = Preview::new(TileAssets::new(Some(std::sync::Arc::new(src)), None));
        preview.prepare(&w, &[], &mut assets).unwrap();

        let base = assets.item_palettes.expect("worn item palettes pushed");
        let expected_armor = crate::scene::MapId(base.0 + u32::from(ITEM_PALETTE_MAPS) + 5);
        let player = &w.units[&pk];
        let tr_look = preview.light.look().look(player, &dummy_req(TR)).unwrap();
        assert_eq!(
            tr_look.remap,
            Some(expected_armor),
            "torso takes armor color"
        );
        let la_look = preview.light.look().look(player, &dummy_req(LA)).unwrap();
        assert_eq!(
            la_look.remap,
            Some(expected_armor),
            "left arm inherits torso armor color"
        );

        let rh_req = dummy_req(RH);
        let rh_look = preview.light.look().look(player, &rh_req).unwrap();
        assert_eq!(
            rh_look.override_input.and_then(|o| unit_override(&o)),
            Some(1),
            "ethereal right-hand weapon overrides draw mode to 1"
        );

        let ghost = &w.units[&gk];
        let g_req = dummy_req(TR);
        let g_look = preview.light.look().look(ghost, &g_req).unwrap();
        assert!(g_look.ghostly, "ghostly monster sets ghostly flag");
        assert_eq!(layer_mode(&g_look, &g_req), 1);

        // State palette_index 0x6C suppresses worn item colors.
        let mut chilled = player.clone();
        chilled.palette_index = 0x6C;
        let chilled_tr = preview.light.look().look(&chilled, &dummy_req(TR)).unwrap();
        assert_ne!(chilled_tr.remap, Some(expected_armor));
    }

    #[test]
    fn preview_look_forwards_player_fade_transparent_weapon_and_monster_fade() {
        use crate::assets::path::MemorySource;
        use crate::bridge::items::ITEM;
        use crate::bridge::world::{ItemData, ItemRecord, KindData, MONSTER};
        use crate::rules::blend::unit_override;
        use crate::rules::lighting::view::layer_mode;
        use crate::rules::unit_composite::component::{RH, TR};
        use crate::world_view::preview::Preview;
        use crate::world_view::tile_assets::TileAssets;
        use crate::world_view::ViewAssets;
        use d2_data::tables::{Itemtypes, Record, Weapons};
        use d2_formats::palette::{Palette, Rgb};

        let mut src = MemorySource::default();
        let mut types = vec![vec![0u8; Itemtypes::SIZE]; 46];
        types[45][0..4].copy_from_slice(b"weap");
        src.insert(
            &d2_data::bin::excel_path("itemtypes.bin"),
            test_bin_table(Itemtypes::SIZE, &types),
        );
        // Non-ethereal transparent weapon ("crs ") on RH with transtbl = 3.
        let mut crs = vec![0u8; Weapons::SIZE];
        crs[128..132].copy_from_slice(b"crs ");
        crs[144..148].copy_from_slice(b"crs ");
        crs[192..196].copy_from_slice(b"1hs ");
        crs[277] = RH;
        crs[286..288].copy_from_slice(&45u16.to_le_bytes());
        crs[300] = 1; // transparent
        crs[301] = 3; // transtbl
        src.insert(
            &d2_data::bin::excel_path("weapons.bin"),
            test_bin_table(Weapons::SIZE, &[crs]),
        );

        let mut w = ClientWorld::default();
        let pk = UnitKey::new(PLAYER, 1);
        local_player(&mut w, pk, (100, 100));
        let sw_key = UnitKey::new(ITEM, 11);
        let mut su = ClientUnit::new(sw_key);
        su.kind = KindData::Item(ItemData {
            last: Some(ItemRecord {
                id: 0x9C,
                action: 0,
                category: 0,
                owner: Some(pk),
                seq: 0,
                stream: test_body_stream(0x10, 4, b"crs ", 2, &[]),
            }),
            ..ItemData::default()
        });
        w.units.insert(sw_key, su);

        let mk = UnitKey::new(MONSTER, 30);
        let mut mu = ClientUnit::new(mk);
        mu.position = Some((103, 100));
        mu.stats.insert(STAT_FADE, 10);
        mu.kind = KindData::Monster(Box::default());
        w.units.insert(mk, mu);

        let mut assets = ViewAssets::new(Palette {
            colors: [Rgb::default(); 256],
        });
        let mut preview = Preview::new(TileAssets::new(Some(std::sync::Arc::new(src)), None));
        preview.prepare(&w, &[], &mut assets).unwrap();

        // Non-ethereal transparent weapon uses its transtbl draw mode.
        let player = &w.units[&pk];
        let rh_req = dummy_req(RH);
        let rh_look = preview.light.look().look(player, &rh_req).unwrap();
        assert_eq!(
            rh_look.override_input.and_then(|o| unit_override(&o)),
            Some(3)
        );
        assert_eq!(layer_mode(&rh_look, &rh_req), 3);

        // Fading player torso (STAT_FADE != 0 on non-weapon component, even with no worn entry).
        let mut fading_player = player.clone();
        fading_player.stats.insert(STAT_FADE, 1);
        let tr_req = dummy_req(TR);
        let tr_look = preview.light.look().look(&fading_player, &tr_req).unwrap();
        assert_eq!(
            tr_look.override_input.and_then(|o| unit_override(&o)),
            Some(1)
        );
        assert_eq!(layer_mode(&tr_look, &tr_req), 1);

        let unarmed_key = UnitKey::new(PLAYER, 99);
        let mut unarmed = ClientUnit::new(unarmed_key);
        unarmed.stats.insert(STAT_FADE, 1);
        let unarmed_look = preview.light.look().look(&unarmed, &tr_req).unwrap();
        assert_eq!(
            unarmed_look.override_input.and_then(|o| unit_override(&o)),
            Some(1)
        );
        assert_eq!(layer_mode(&unarmed_look, &tr_req), 1);

        // Monster with fade in 1..=15 becomes translucent even without ethereal items.
        let monster = &w.units[&mk];
        let m_look = preview.light.look().look(monster, &tr_req).unwrap();
        assert_eq!(
            m_look.override_input.and_then(|o| unit_override(&o)),
            Some(1)
        );
        assert_eq!(layer_mode(&m_look, &tr_req), 1);

        // Monster with fade > 15 without ethereal items stays opaque.
        let mut high_fade = monster.clone();
        high_fade.stats.insert(STAT_FADE, 20);
        let hf_look = preview.light.look().look(&high_fade, &tr_req).unwrap();
        assert_eq!(hf_look.override_input.and_then(|o| unit_override(&o)), None);
        assert_eq!(layer_mode(&hf_look, &tr_req), 5);
    }
}
