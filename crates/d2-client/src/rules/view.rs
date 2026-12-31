//! [`OriginalView`]: the world view's placement hooks, answered by the camera and placement
//! rules.
//!
//! `tiles` places map tiles (handed positions from the camera, culled to the view, DT1
//! images placed block by block), `unit_params` sets the frame clip and `place` puts each
//! component cel on screen. Every other question (which tiles and units, poses, component
//! frames, draw keys, shading, blend, UI) goes to the wrapped rules `R` or the
//! [`ViewSource`].

use std::sync::Arc;

use d2_formats::cof::Cof;
use d2_formats::dt1::Dt1Tile;

use crate::bridge::world::ClientWorld;
use crate::bridge::ClientUnit;
use crate::composite::{
    ComponentDraw, ComponentFrame, ComponentRequest, CompositeError, UnitParams,
};
use crate::frames::{FrameAnchor, FrameSetKey, IndexFrame, StoreError, DT1_BLOCK_FRAME0};
use crate::scene::{
    BlendOp, DrawItem, DrawKey, FrameId, GradientKind, LightGradient, Rect, ShadeChain,
};
use crate::ui::{ImageRequest, TextRequest};
use crate::world_view::{TileDraw, UiRules, UiSprite, UnitPose, ViewAssets, ViewError, ViewRules};

use super::camera::{Camera, TileList, UnitPosition};
use super::draw_order::{OrderKey, UnitSlot};
use super::placement;
use super::unit_composite::{cof_box_visible, shadow_box_visible};

/// One DT1 block's rectangle in tile coordinates (`b.x`, `b.y`, size), for the per-block
/// wall culling ([`Camera::wall_block_visible`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl BlockRect {
    /// Every block of a DT1 tile, in file order.
    pub fn of_tile(tile: &Dt1Tile) -> Vec<BlockRect> {
        tile.blocks
            .iter()
            .map(|b| {
                let (w, h) = b.size();
                BlockRect {
                    x: i32::from(b.x),
                    y: i32::from(b.y),
                    width: w as u32,
                    height: h as u32,
                }
            })
            .collect()
    }
}

/// The shade and blend of one DT1 block of a tile: each 32-pixel block has its own light,
/// and translucent walls blend block by block. A gradient in `shade` is positioned at the
/// block when the tile is placed (its `x`, `y` are overwritten).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockShade {
    pub block: BlockRect,
    pub shade: ShadeChain,
    pub blend: BlendOp,
}

/// One map tile to draw, as the map and draw order state it: the cell, its tile list, its
/// assembled DT1 image, its blocks, and its shade, blend and draw key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapTile {
    /// Absolute tile cell `(tx, ty)`.
    pub cell: (i32, i32),
    pub list: TileList,
    /// The DT1 tile frame set (`FramePart::Tile`) and frame 0.
    pub frame: ComponentFrame,
    /// The tile's blocks (`BlockRect::of_tile`), for wall culling.
    pub blocks: Arc<[BlockRect]>,
    /// The tile's shade (a light map), for the whole tile when `look` has no
    /// per-block shades.
    pub shade: ShadeChain,
    /// The tile's blend (roof fade, translucent walls), for the whole tile when no blocks
    /// are given.
    pub blend: BlendOp,
    /// The tile's place in the draw order ([`super::draw_order::source`]).
    pub key: DrawKey,
    pub look: TileLook,
}

/// What the frame's light and fades give one tile.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TileLook {
    /// The per-block shade and blend (`rules::lighting::draws` and
    /// `rules::shading` answer them from the frame's light map). Empty = the tile's own
    /// `shade` and `blend` for the whole tile.
    pub blocks: Arc<[BlockShade]>,
    /// The tile's light digest for the render facts export; `None`: not measured.
    pub light: Option<String>,
    /// The alpha byte of a translucent wall tile's record, as the render facts export
    /// reports it; `None`: not measured.
    pub alpha: Option<u8>,
}

/// The inputs placement reads from the client world model. An implementation whose inputs
/// the model does not hold returns an error, never a default.
pub trait ViewSource {
    /// The unit's position as the client keeps it: 16.16 subtiles of a moving unit,
    /// integer subtiles of a static one, as the server's messages last placed it.
    fn unit_position(&self, unit: &ClientUnit) -> Result<UnitPosition, String>;

    /// The per-unit extra offsets `(ox, oy)` added to the unit's draw position:
    /// `(ox, oy + oz)` of the client motion record, plus the object and missile offsets
    /// (`rules::unit_composite::unit_offset`).
    fn unit_offset(&self, unit: &ClientUnit, pose: &UnitPose) -> Result<(i32, i32), String>;

    /// The shadow's extra offset: `(ox + oz / 2, oy + oz / 2)` of the motion record plus
    /// the object offsets, so a raised unit's shadow lands below and beside it. The
    /// default is [`Self::unit_offset`] (equal without a height `oz`).
    fn unit_shadow_offset(&self, unit: &ClientUnit, pose: &UnitPose) -> Result<(i32, i32), String> {
        self.unit_offset(unit, pose)
    }

    /// The tiles of the frame, each with its list and draw key. A source with a map-tile
    /// feed is wrapped in `draw_order::source::OrderedSource`, which answers this; a
    /// source without one states its tiles directly.
    fn map_tiles(
        &self,
        world: &ClientWorld,
        assets: &ViewAssets,
    ) -> Result<Vec<MapTile>, ViewError>;

    fn map_tiles_ref(&self) -> Option<&[MapTile]> {
        None
    }

    /// The unit's slot in the frame's draw order. [`UnitSlot::Unordered`] (the default)
    /// leaves the unit and its keys to the wrapped rules.
    fn unit_slot(&self, _unit: &ClientUnit) -> UnitSlot {
        UnitSlot::Unordered
    }

    /// The unit's shadow entry in the frame's shadow pass: its draw key position. `None`
    /// (the default): no shadow is drawn.
    fn unit_shadow_slot(&self, _unit: &ClientUnit) -> Option<OrderKey> {
        None
    }
}

/// The camera and placement rules over wrapped rules `R` (pose, component frames, draw
/// keys, shading, blend, UI) and a [`ViewSource`]. Build one per drawn frame: `camera` is
/// that frame's one camera.
#[derive(Debug, Clone, Copy)]
pub struct OriginalView<'a, R: ?Sized, S: ?Sized> {
    pub camera: Camera,
    pub rules: &'a R,
    pub source: &'a S,
    /// Play preview (decision D1, `// D2Gamma's own, unverified`): a unit cel
    /// cut by the frame edge is placed and left to the frame clip instead
    /// of failing the frame. Off by
    /// default: the strict path.
    pub edge_clip: bool,
}

const CAMERA: &str = "render/camera.md";
const PLACEMENT: &str = "render/sprite-placement.md";

fn unresolved(what: &'static str, spec: &'static str, message: impl Into<String>) -> ViewError {
    ViewError::Unresolved {
        what,
        spec,
        message: message.into(),
    }
}

fn component_error(
    req: &ComponentRequest<'_>,
    what: &'static str,
    message: String,
) -> CompositeError {
    CompositeError::Unresolved {
        slot: req.slot.slot,
        component: req.slot.component,
        what,
        message,
    }
}

impl<'a, R: ?Sized, S: ?Sized> OriginalView<'a, R, S> {
    pub fn new(camera: Camera, rules: &'a R, source: &'a S) -> Self {
        OriginalView {
            camera,
            rules,
            source,
            edge_clip: false,
        }
    }

    /// This view with the preview edge clip on or off ([`Self::edge_clip`]).
    pub fn with_edge_clip(mut self, on: bool) -> Self {
        self.edge_clip = on;
        self
    }

    /// The draw of one map tile, or `None` when culled. A tile handed to its drawer that
    /// puts no pixel in the frame (a floor or roof inside the view rectangle but wholly
    /// off-frame, a wall whose every block is culled) is a call without pixels: a draw with
    /// an empty clip ([`TileDraw::is_call_only`]), kept for the draw-call log, never
    /// composed.
    pub fn tile(&self, tile: &MapTile, image: &IndexFrame) -> Result<Option<TileDraw>, ViewError> {
        self.placed_tile(tile, image, true)
    }

    fn placed_tile(
        &self,
        tile: &MapTile,
        image: &IndexFrame,
        wall_clip: bool,
    ) -> Result<Option<TileDraw>, ViewError> {
        if image.anchor != FrameAnchor::Top {
            return Err(unresolved(
                "tile placement",
                PLACEMENT,
                "a DT1 tile image must be top-anchored (§8)",
            ));
        }
        let cam = &self.camera;
        // The tile drawers' clip: top 0, bottom the world's bottom edge (`H − 47`, the rows
        // above the control panel; the whole frame with the world drawn under the HUD).
        let frame = cam.tile_clip();
        let handed = cam.tile_handed(tile.list, tile.cell.0, tile.cell.1);
        let origin = cam.block_origin(tile.list, handed);
        let clip = match tile.list {
            TileList::Floor | TileList::Roof { .. } => {
                if !cam.floor_roof_visible(handed) {
                    return Ok(None);
                }
                Some(frame)
            }
            TileList::Wall if wall_clip => self.wall_clip(tile, origin, frame)?,
            TileList::Wall => Some(frame),
        };
        let placed = placement::place(image, origin.0, origin.1, clip.unwrap_or(frame));
        let clip = clip
            .and(placed.clip)
            .unwrap_or_else(|| Rect::new(placed.x, placed.y, 0, 0));
        Ok(Some(TileDraw {
            frame: tile.frame.clone(),
            x: placed.x,
            y: placed.y,
            clip,
            shade: tile.shade,
            blend: tile.blend,
            key: tile.key,
            cell: tile.cell,
            light: None,
            alpha: None,
        }))
    }

    /// The draws of one tile: [`Self::tile`] when `blocks` is empty, else
    /// one draw per block shade (in the tile's block order): the block's
    /// own image (frame [`DT1_BLOCK_FRAME0`] + `i` of the tile's set, so a block lights
    /// only its own pixels even where isometric neighbours' rectangles overlap) at its
    /// screen position (`placement::block_pixel`), clipped to the tile's clip, with the
    /// block's shade (its gradient moved to the block) and blend. Blocks outside the tile's
    /// clip (culled) draw nothing.
    pub fn tile_draws(
        &self,
        tile: &MapTile,
        image: &IndexFrame,
        blocks: &[BlockShade],
    ) -> Result<Vec<TileDraw>, ViewError> {
        let mut out = Vec::new();
        self.tile_draws_into(tile, image, blocks, &mut out)?;
        Ok(out)
    }

    pub fn tile_draws_into(
        &self,
        tile: &MapTile,
        image: &IndexFrame,
        blocks: &[BlockShade],
        out: &mut Vec<TileDraw>,
    ) -> Result<(), ViewError> {
        // Overlapping DT1 block rectangles cannot always be represented by one clip of the assembled image.
        let (whole, separate) = match self.tile(tile, image) {
            Err(ViewError::Unresolved {
                what: "wall block culling",
                ..
            }) => (self.placed_tile(tile, image, false)?, true),
            result => (result?, false),
        };
        let Some(whole) = whole else {
            return Ok(());
        };
        let uniform;
        let blocks = if separate && blocks.is_empty() {
            uniform = tile
                .blocks
                .iter()
                .map(|block| BlockShade {
                    block: *block,
                    shade: tile.shade,
                    blend: tile.blend,
                })
                .collect::<Vec<_>>();
            uniform.as_slice()
        } else {
            blocks
        };
        if blocks.is_empty() || whole.is_call_only() {
            out.push(whole);
            return Ok(());
        }
        let cam = &self.camera;
        let origin = cam.block_origin(
            tile.list,
            cam.tile_handed(tile.list, tile.cell.0, tile.cell.1),
        );
        let start = out.len();
        out.reserve(blocks.len());
        let mut next = 0;
        for b in blocks {
            let same = |r: &BlockRect| {
                r.x == b.block.x
                    && r.y == b.block.y
                    && r.width == b.block.width
                    && b.block.height <= r.height
            };
            let Some(i) = (next..tile.blocks.len()).find(|&j| same(&tile.blocks[j])) else {
                out.truncate(start);
                return Err(unresolved(
                    "tile blocks",
                    PLACEMENT,
                    format!(
                        "tile {:?}: block shade {:?} is not a block of the tile in order",
                        tile.cell, b.block
                    ),
                ));
            };
            next = i + 1;
            let (x, y) = placement::block_pixel(origin, (b.block.x, b.block.y), (0, 0));
            if separate && !cam.wall_block_visible(x, y) {
                continue;
            }
            let Some(clip) = whole
                .clip
                .intersect(&Rect::new(x, y, b.block.width, b.block.height))
            else {
                continue;
            };
            let (shade, clip) = match b.shade.gradient() {
                Some(g) => {
                    let kind = match (g.kind, tile.blocks[i].height) {
                        (GradientKind::RleFloor, 15) => GradientKind::IsoFloor,
                        (kind, _) => kind,
                    };
                    let g = LightGradient { x, y, kind, ..*g };
                    let Some(clip) = clip.intersect(&g.block()) else {
                        continue;
                    };
                    (b.shade.with_gradient(g), clip)
                }
                None => (b.shade, clip),
            };
            out.push(TileDraw {
                frame: ComponentFrame {
                    set: tile.frame.set.clone(),
                    index: DT1_BLOCK_FRAME0 + i,
                },
                x,
                y,
                clip,
                shade,
                blend: b.blend,
                key: whole.key,
                cell: whole.cell,
                light: None,
                alpha: None,
            });
        }
        if out.len() == start {
            let clip = Rect::new(whole.x, whole.y, 0, 0);
            out.push(TileDraw { clip, ..whole });
        }
        Ok(())
    }

    /// Wall block culling as a clip of the assembled image: the
    /// frame when every block is kept, `None` when none is, else the
    /// bounding box of the kept blocks, which must not touch a culled
    /// block (otherwise one clip cannot express the cull: an error).
    fn wall_clip(
        &self,
        tile: &MapTile,
        origin: (i32, i32),
        frame: Rect,
    ) -> Result<Option<Rect>, ViewError> {
        let screen = |b: &BlockRect| {
            let (x, y) = placement::block_pixel(origin, (b.x, b.y), (0, 0));
            Rect::new(x, y, b.width, b.height)
        };
        let mut any_culled = false;
        let mut kept_bounds: Option<(i64, i64, i64, i64)> = None;
        for b in tile.blocks.iter() {
            let r = screen(b);
            if self.camera.wall_block_visible(r.x, r.y) {
                let rx0 = i64::from(r.x);
                let ry0 = i64::from(r.y);
                let rx1 = rx0 + i64::from(r.width);
                let ry1 = ry0 + i64::from(r.height);
                kept_bounds = Some(match kept_bounds {
                    Some((x0, y0, x1, y1)) => (x0.min(rx0), y0.min(ry0), x1.max(rx1), y1.max(ry1)),
                    None => (rx0, ry0, rx1, ry1),
                });
            } else {
                any_culled = true;
            }
        }
        if !any_culled {
            return Ok(Some(frame));
        }
        let Some((x0, y0, x1, y1)) = kept_bounds else {
            return Ok(None);
        };
        let bounds = Rect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32);
        for b in tile.blocks.iter() {
            let r = screen(b);
            if !self.camera.wall_block_visible(r.x, r.y) && r.intersect(&bounds).is_some() {
                return Err(unresolved(
                    "wall block culling",
                    CAMERA,
                    format!(
                        "tile {:?}: culled block at ({}, {}) overlaps the kept blocks",
                        tile.cell, r.x, r.y
                    ),
                ));
            }
        }
        Ok(bounds.intersect(&frame))
    }
}

impl<R: ViewRules + ?Sized, S: ViewSource + ?Sized> ViewRules for OriginalView<'_, R, S> {
    fn tiles(&self, world: &ClientWorld, assets: &ViewAssets) -> Result<Vec<TileDraw>, ViewError> {
        let owned_tiles;
        let tiles: &[MapTile] = match self.source.map_tiles_ref() {
            Some(tiles) => tiles,
            None => {
                owned_tiles = self.source.map_tiles(world, assets)?;
                &owned_tiles
            }
        };
        let cap = tiles.iter().fold(0usize, |acc, t| {
            let n = if t.look.blocks.is_empty() {
                1
            } else {
                t.look.blocks.len()
            };
            acc.saturating_add(n)
        });
        let mut out = Vec::with_capacity(cap);
        let mut last_set: Option<(&FrameSetKey, FrameId, usize)> = None;
        for (index, tile) in tiles.iter().enumerate() {
            let tile_error = |e: ViewError| ViewError::Tile {
                index,
                error: Box::new(e),
            };
            let (first_id, len) = match last_set {
                Some((set, first_id, len)) if set == &tile.frame.set => (first_id, len),
                _ => {
                    let (first_id, len) = assets
                        .frames
                        .range(&tile.frame.set)
                        .map_err(|e| tile_error(ViewError::Frame(e)))?;
                    last_set = Some((&tile.frame.set, first_id, len));
                    (first_id, len)
                }
            };
            if tile.frame.index >= len {
                return Err(tile_error(ViewError::Frame(StoreError::Index {
                    key: tile.frame.set.clone(),
                    index: tile.frame.index,
                    len,
                })));
            }
            let image = assets
                .frames
                .frame(FrameId(first_id.0 + tile.frame.index as u32))
                .expect("the store gave the id, so it holds the frame");
            let start = out.len();
            self.tile_draws_into(tile, image, &tile.look.blocks, &mut out)
                .map_err(tile_error)?;
            if tile.look.light.is_some() || tile.look.alpha.is_some() {
                for d in &mut out[start..] {
                    d.light = tile.look.light.clone();
                    d.alpha = tile.look.alpha;
                }
            }
        }
        Ok(out)
    }

    fn unit_pose(
        &self,
        world: &ClientWorld,
        unit: &ClientUnit,
    ) -> Result<Option<UnitPose>, ViewError> {
        if self.source.unit_slot(unit) == UnitSlot::NotDrawn {
            return Ok(None);
        }
        self.rules.unit_pose(world, unit)
    }

    /// The COF box test at the unit's final draw position (unit position, extra offsets,
    /// camera origins and panel shift), for the composite types 0–2.
    fn unit_box_visible(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        cof: &Cof,
    ) -> Result<bool, ViewError> {
        if unit.key.unit_type > 2 {
            return Ok(true);
        }
        let at = self
            .source
            .unit_position(unit)
            .map_err(|m| unresolved("unit position", CAMERA, m))?
            .client();
        let extra = self
            .source
            .unit_offset(unit, pose)
            .map_err(|m| unresolved("unit offset", CAMERA, m))?;
        let ((x, y), (w, h)) = self.camera.boxed(self.camera.unit_draw(at, extra));
        Ok(cof_box_visible(cof, x, y, w, h))
    }

    /// The shadow's own box test at the shadow position (2 pixels left, `oz / 2` on both axes), types
    /// 0–2.
    fn unit_shadow_box_visible(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        cof: &Cof,
    ) -> Result<bool, ViewError> {
        if unit.key.unit_type > 2 {
            return Ok(true);
        }
        let at = self
            .source
            .unit_position(unit)
            .map_err(|m| unresolved("unit position", CAMERA, m))?
            .client();
        let extra = self
            .source
            .unit_shadow_offset(unit, pose)
            .map_err(|m| unresolved("unit shadow offset", CAMERA, m))?;
        let ((x, y), (w, h)) = self.camera.boxed(self.camera.unit_draw(at, extra));
        Ok(shadow_box_visible(cof, x - 2, y, w, h))
    }

    /// Draw keys from the draw order when the source has one, else from the wrapped rules;
    /// the clip is the whole frame (the play area is not a clip).
    fn unit_params(
        &self,
        world: &ClientWorld,
        unit: &ClientUnit,
        pose: &UnitPose,
    ) -> Result<UnitParams, ViewError> {
        let mut params = self.rules.unit_params(world, unit, pose)?;
        if let UnitSlot::Drawn(at) = self.source.unit_slot(unit) {
            params.pass = at.pass;
            params.major = at.major;
            params.minor = at.minor;
        }
        params.clip = self.camera.size.rect();
        Ok(params)
    }

    fn component_frame(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        req: &ComponentRequest<'_>,
    ) -> Result<ComponentFrame, CompositeError> {
        self.rules.component_frame(unit, pose, req)
    }

    /// The wrapped rules' shadow draws, keyed at the shadow pass slot the
    /// source states; none without one.
    fn unit_shadows(
        &self,
        world: &ClientWorld,
        unit: &ClientUnit,
        pose: &UnitPose,
        _at: Option<OrderKey>,
        draws: &[ComponentDraw],
        assets: &ViewAssets,
    ) -> Result<Vec<DrawItem>, ViewError> {
        let Some(at) = self.source.unit_shadow_slot(unit) else {
            return Ok(Vec::new());
        };
        self.rules
            .unit_shadows(world, unit, pose, Some(at), draws, assets)
    }

    fn unit_slot_calls(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        cof: &Cof,
    ) -> Result<Vec<crate::world_view::SlotCall>, ViewError> {
        self.rules.unit_slot_calls(unit, pose, cof)
    }

    /// The shadow pass slot the source states.
    fn unit_shadow_key(&self, unit: &ClientUnit) -> Option<OrderKey> {
        self.source.unit_shadow_slot(unit)
    }

    fn unit_draws_body(&self, unit: &ClientUnit) -> bool {
        self.rules.unit_draws_body(unit)
    }

    fn unit_light_word(&self, unit: &ClientUnit) -> Option<u32> {
        self.rules.unit_light_word(unit)
    }

    /// The unit's client point the camera draws it at.
    fn unit_client_point(&self, unit: &ClientUnit) -> Option<(i32, i32)> {
        let c = self.source.unit_position(unit).ok()?.client();
        Some((c.x, c.y))
    }

    fn component_call(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Option<crate::scene::CelArgs> {
        self.rules.component_call(unit, req)
    }

    fn unit_listed_key(&self, unit: &ClientUnit) -> Option<OrderKey> {
        match self.source.unit_slot(unit) {
            UnitSlot::Drawn(at) => Some(at),
            _ => None,
        }
    }

    fn component_item_trans(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Option<(u8, u8)> {
        self.rules.component_item_trans(unit, req)
    }

    fn component_slot_frame(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        req: &ComponentRequest<'_>,
    ) -> Result<Option<ComponentFrame>, CompositeError> {
        self.rules.component_slot_frame(unit, pose, req)
    }

    /// The camera's unit draw position, then the cel's placement. A cel whose rasterizer
    /// rows differ from the unit's frame clip (a top-down DC6 cel crossing an edge) is an
    /// error, unless [`Self::edge_clip`] is on: the unit's components share one clip.
    fn place(
        &self,
        unit: &ClientUnit,
        pose: &UnitPose,
        req: &ComponentRequest<'_>,
        image: &IndexFrame,
    ) -> Result<(i32, i32), CompositeError> {
        let at = self
            .source
            .unit_position(unit)
            .map_err(|m| component_error(req, "unit position", m))?
            .client();
        let extra = self
            .source
            .unit_offset(unit, pose)
            .map_err(|m| component_error(req, "unit offset", m))?;
        let (x, y) = self.camera.unit_draw(at, extra);
        let frame = self.camera.size.rect();
        let placed = placement::place(image, x, y, frame);
        // D2Gamma's own, unverified (D1): the preview clips at the frame edge.
        if !self.edge_clip && !placed.same_as_frame(image.width, image.height, frame) {
            return Err(component_error(
                req,
                "placement",
                format!(
                    "top-down cel at ({x}, {y}) is cut by the rasterizer (TODO(spec: {PLACEMENT}) §4): \
                     a per-component clip is needed"
                ),
            ));
        }
        Ok((placed.x, placed.y))
    }

    fn shade(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Result<ShadeChain, CompositeError> {
        self.rules.shade(unit, req)
    }

    fn blend(
        &self,
        unit: &ClientUnit,
        req: &ComponentRequest<'_>,
    ) -> Result<BlendOp, CompositeError> {
        self.rules.blend(unit, req)
    }
}

impl<R: UiRules + ?Sized, S: ?Sized> UiRules for OriginalView<'_, R, S> {
    fn ui_image(&self, req: &ImageRequest, assets: &ViewAssets) -> Result<UiSprite, ViewError> {
        self.rules.ui_image(req, assets)
    }

    fn ui_text(&self, req: &TextRequest, assets: &ViewAssets) -> Result<Vec<UiSprite>, ViewError> {
        self.rules.ui_text(req, assets)
    }

    /// Pass 11: everything drawn after the world.
    fn ui_pass(&self) -> Result<u32, ViewError> {
        Ok(crate::scene::order::pass::UI)
    }
}

#[cfg(test)]
mod tests {
    use d2_formats::palette::{Palette, Rgb};

    use super::*;
    use crate::frames::{FramePart, FrameSet};
    use crate::rules::camera::{ClientPos, FrameSize, OpenMode};
    use crate::scene::MapId;
    use crate::world_view::Unspecified;

    fn test_camera(mode: u8) -> Camera {
        Camera::new(
            FrameSize::D2GAMMA,
            OpenMode::new(mode).unwrap(),
            ClientPos { x: 0, y: 0 },
            (0, 0),
        )
    }

    fn test_tile(cell: (i32, i32), list: TileList, name: &str, blocks: Vec<BlockRect>) -> MapTile {
        MapTile {
            cell,
            list,
            frame: ComponentFrame {
                set: FrameSetKey::new(format!("data/global/tiles/{name}.dt1"), FramePart::Tile(0))
                    .unwrap(),
                index: 0,
            },
            blocks: blocks.into(),
            shade: ShadeChain::EMPTY,
            blend: BlendOp::Opaque,
            key: DrawKey::default(),
            look: TileLook::default(),
        }
    }

    fn block(x: i32, y: i32) -> BlockRect {
        BlockRect {
            x,
            y,
            width: 32,
            height: 32,
        }
    }

    #[test]
    fn wall_clip_handles_all_cases_without_allocating() {
        let view = OriginalView::new(test_camera(0), &(), &());
        let frame = Rect::new(0, 0, 800, 553);
        let origin = (0, 0);

        let all_visible = test_tile(
            (0, 0),
            TileList::Wall,
            "wall",
            vec![block(10, 20), block(42, 20)],
        );
        assert_eq!(
            view.wall_clip(&all_visible, origin, frame).unwrap(),
            Some(frame)
        );

        let empty = test_tile((0, 0), TileList::Wall, "wall", vec![]);
        assert_eq!(view.wall_clip(&empty, origin, frame).unwrap(), Some(frame));

        let all_culled = test_tile(
            (0, 0),
            TileList::Wall,
            "wall",
            vec![block(-100, 20), block(900, 20)],
        );
        assert_eq!(view.wall_clip(&all_culled, origin, frame).unwrap(), None);

        let disjoint = test_tile(
            (0, 0),
            TileList::Wall,
            "wall",
            vec![block(-64, 20), block(10, 20), block(42, 52)],
        );
        assert_eq!(
            view.wall_clip(&disjoint, origin, frame).unwrap(),
            Some(Rect::new(10, 20, 64, 64))
        );

        let overlapping = test_tile(
            (0, 0),
            TileList::Wall,
            "wall",
            vec![block(-40, 20), block(-20, 20)],
        );
        assert!(matches!(
            view.wall_clip(&overlapping, origin, frame),
            Err(ViewError::Unresolved {
                what: "wall block culling",
                ..
            })
        ));
    }

    #[test]
    fn tile_draws_into_matches_tile_draws() {
        let view = OriginalView::new(test_camera(0), &(), &());
        let image = IndexFrame::new(64, 32, 0, 0, vec![1; 64 * 32]).unwrap();
        let wall = test_tile(
            (0, 0),
            TileList::Wall,
            "wall",
            vec![block(0, 0), block(32, 0)],
        );
        let gradient = LightGradient {
            kind: GradientKind::Wall,
            x: 0,
            y: 0,
            corners: [0, 255, 255, 0],
            light0: MapId(3),
        };
        let shades = [
            BlockShade {
                block: block(0, 0),
                shade: ShadeChain::EMPTY,
                blend: BlendOp::Opaque,
            },
            BlockShade {
                block: block(32, 0),
                shade: ShadeChain::EMPTY.with_gradient(gradient),
                blend: BlendOp::IndexTableSrcRow(MapId(9)),
            },
        ];
        let culled_floor = test_tile((-500, 0), TileList::Floor, "floor", vec![block(0, 0)]);

        let mut expected = view.tile_draws(&wall, &image, &[]).unwrap();
        expected.extend(view.tile_draws(&wall, &image, &shades).unwrap());
        expected.extend(view.tile_draws(&culled_floor, &image, &[]).unwrap());

        let mut actual = Vec::new();
        view.tile_draws_into(&wall, &image, &[], &mut actual)
            .unwrap();
        view.tile_draws_into(&wall, &image, &shades, &mut actual)
            .unwrap();
        view.tile_draws_into(&culled_floor, &image, &[], &mut actual)
            .unwrap();
        assert_eq!(actual, expected);

        let before = actual.len();
        let bad_shades = [shades[1], shades[0]];
        assert!(view
            .tile_draws_into(&wall, &image, &bad_shades, &mut actual)
            .is_err());
        assert_eq!(actual.len(), before);
    }

    #[test]
    fn original_view_tiles_borrows_map_tiles_ref_and_caches_frame_set() {
        struct RefOnlySource(Vec<MapTile>);

        impl ViewSource for RefOnlySource {
            fn unit_position(&self, _: &ClientUnit) -> Result<UnitPosition, String> {
                unreachable!()
            }

            fn unit_offset(&self, _: &ClientUnit, _: &UnitPose) -> Result<(i32, i32), String> {
                unreachable!()
            }

            fn map_tiles(
                &self,
                _: &ClientWorld,
                _: &ViewAssets,
            ) -> Result<Vec<MapTile>, ViewError> {
                Err(ViewError::unresolved(
                    "map tiles",
                    "should not clone when map_tiles_ref is Some",
                ))
            }

            fn map_tiles_ref(&self) -> Option<&[MapTile]> {
                Some(&self.0)
            }
        }

        let mut t1 = test_tile((0, 0), TileList::Wall, "shared", vec![block(0, 0)]);
        t1.look.light = Some("L1".into());
        t1.look.alpha = Some(128);
        let t2 = test_tile((1, 0), TileList::Wall, "shared", vec![block(0, 0)]);
        let source = RefOnlySource(vec![t1.clone(), t2]);

        let mut assets = ViewAssets::new(Palette {
            colors: [Rgb::default(); 256],
        });
        assets
            .frames
            .insert(
                t1.frame.set.clone(),
                FrameSet {
                    frames: vec![IndexFrame::new(32, 32, 0, 0, vec![1; 32 * 32]).unwrap()],
                },
            )
            .unwrap();

        let view = OriginalView::new(test_camera(0), &Unspecified, &source);
        let draws = view.tiles(&ClientWorld::default(), &assets).unwrap();
        assert_eq!(draws.len(), 2);
        assert_eq!(draws[0].light.as_deref(), Some("L1"));
        assert_eq!(draws[0].alpha, Some(128));
        assert_eq!(draws[1].light, None);
        assert_eq!(draws[1].alpha, None);
    }
}
