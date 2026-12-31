//! The pointer against the picture on screen. Between two ticks the picture
//! ([`Shown`]) is not the last tick's frame: the ground and each moving unit
//! are drawn a few pixels away from where that frame put them. What the
//! pointer hovers and clicks is what is drawn under it, so the drawn boxes
//! ([`PickSet`]) and the click's camera ([`click_shake`]) move with it.

use std::collections::BTreeMap;

use bevy::math::IVec2;

use crate::bridge::hover::{
    item_selectable, monster_hoverable, pick_layers, tile_rects, UnitLayers, UnitRects,
};
use crate::bridge::items::ITEM;
use crate::bridge::world::{ClientUnit, ClientWorld, UnitKey, MONSTER, OBJECT};
use crate::rules::camera::{moving_to_client, Camera, FrameSize, OpenMode};
use crate::rules::OriginalView;

use super::present::WorldViewState;
use super::unit_motion::Shown;
use super::WorldFrame;

/// The boxes of everything the pointer can hover, as one frame draws them.
#[derive(Debug, Clone, Default)]
pub struct PickSet {
    rects: UnitRects,
    layers: UnitLayers,
    /// The client points the ranking measures distance by.
    points: BTreeMap<UnitKey, (i32, i32)>,
    player: Option<(i32, i32)>,
}

impl PickSet {
    /// The units, ground items and warp tiles of `world` under `camera`;
    /// `player`: the local player's client point.
    #[cfg(test)]
    pub(super) fn of(
        world: &ClientWorld,
        state: &WorldViewState,
        camera: Camera,
        player: Option<(i32, i32)>,
    ) -> PickSet {
        let feed = state.feed.as_ref();
        let view =
            OriginalView::new(camera, state.rules.as_ref(), feed).with_edge_clip(feed.edge_clip());
        let (mut rects, mut layers, _) = super::unit_body_rects(world, &view, &state.assets);
        add_ground_and_tiles(world, state, &camera, &mut rects);
        filter_visible(world, feed, &mut rects, &mut layers);
        let points = rects
            .keys()
            .filter_map(|k| {
                let c = feed.unit_position(world.units.get(k)?).ok()?.client();
                Some((*k, (c.x, c.y)))
            })
            .collect();
        PickSet {
            rects,
            layers,
            points,
            player,
        }
    }

    /// Builds a [`PickSet`] from an already-composited wide frame without recompositing units.
    pub fn from_wide(
        world: &ClientWorld,
        state: &WorldViewState,
        wide: &WorldFrame,
        camera: Camera,
        player: Option<(i32, i32)>,
    ) -> PickSet {
        let feed = state.feed.as_ref();
        let mut rects = UnitRects::new();
        let mut layers = UnitLayers::new();
        for (&key, list) in &wide.unit_layers {
            let Some(first) = list.first() else {
                continue;
            };
            let mut bounds = first.rect;
            for lr in &list[1..] {
                bounds = (
                    bounds.0.min(lr.rect.0),
                    bounds.1.min(lr.rect.1),
                    bounds.2.max(lr.rect.2),
                    bounds.3.max(lr.rect.3),
                );
            }
            rects.insert(key, bounds);
            layers.insert(key, list.clone());
        }
        add_ground_and_tiles(world, state, &camera, &mut rects);
        filter_visible(world, feed, &mut rects, &mut layers);
        let points = rects
            .keys()
            .filter_map(|k| {
                let c = feed.unit_position(world.units.get(k)?).ok()?.client();
                Some((*k, (c.x, c.y)))
            })
            .collect();
        PickSet {
            rects,
            layers,
            points,
            player,
        }
    }

    /// Picks the unit under `mouse` at the current tick, compositing only hoverable visible units.
    pub fn pick_at(
        world: &ClientWorld,
        state: &WorldViewState,
        camera: Camera,
        mouse: (i32, i32),
        prev: Option<UnitKey>,
        player: Option<(i32, i32)>,
    ) -> Option<UnitKey> {
        let feed = state.feed.as_ref();
        let view =
            OriginalView::new(camera, state.rules.as_ref(), feed).with_edge_clip(feed.edge_clip());
        let (mut rects, layers, _) =
            super::unit_body_rects_world_where(world, &view, &state.assets, |u| {
                unit_pickable(world, feed, u)
            });
        for d in state
            .ground_items
            .draws(world, &camera, &state.assets, None)
        {
            let key = UnitKey::new(ITEM, d.guid);
            if !world
                .units
                .get(&key)
                .is_some_and(|u| item_selectable(u) && unit_visible(world, feed, u))
            {
                continue;
            }
            let Some(f) = state.assets.frames.frame(d.item.frame) else {
                continue;
            };
            let (l, t) = (d.item.x, d.item.y);
            rects.insert(key, (l, t, l + f.width as i32, t + f.height as i32));
        }
        for (key, rect) in tile_rects(world, &camera) {
            if world
                .units
                .get(&key)
                .is_some_and(|u| unit_visible(world, feed, u))
            {
                rects.insert(key, rect);
            }
        }
        pick_layers(world, &rects, &layers, mouse, prev, player, &|k| {
            let c = feed.unit_position(world.units.get(&k)?).ok()?.client();
            Some((c.x, c.y))
        })
    }

    /// What the pointer at `mouse` hovers in the picture `shown`; `prev`:
    /// the last target, which stays while it is still hit.
    pub fn pick(
        &self,
        world: &ClientWorld,
        shown: &Shown,
        mouse: (i32, i32),
        prev: Option<UnitKey>,
    ) -> Option<UnitKey> {
        if shown.world == IVec2::ZERO && shown.units.is_empty() {
            return pick_layers(
                world,
                &self.rects,
                &self.layers,
                mouse,
                prev,
                self.player,
                &|k| self.points.get(&k).copied(),
            );
        }
        let moved = |k: &UnitKey, (l, t, r, b): (i32, i32, i32, i32)| {
            let d = shown.unit(*k);
            (l + d.x, t + d.y, r + d.x, b + d.y)
        };
        let rects = self.rects.iter().map(|(k, r)| (*k, moved(k, *r))).collect();
        let mut layers = self.layers.clone();
        for (k, list) in &mut layers {
            for l in list {
                l.rect = moved(k, l.rect);
            }
        }
        pick_layers(world, &rects, &layers, mouse, prev, self.player, &|k| {
            self.points.get(&k).copied()
        })
    }
}

fn add_ground_and_tiles(
    world: &ClientWorld,
    state: &WorldViewState,
    camera: &Camera,
    rects: &mut UnitRects,
) {
    for d in state.ground_items.draws(world, camera, &state.assets, None) {
        let Some(f) = state.assets.frames.frame(d.item.frame) else {
            continue;
        };
        let (l, t) = (d.item.x, d.item.y);
        rects.insert(
            UnitKey::new(ITEM, d.guid),
            (l, t, l + f.width as i32, t + f.height as i32),
        );
    }
    rects.extend(tile_rects(world, camera));
}

fn unit_visible(world: &ClientWorld, feed: &dyn super::ViewFeed, u: &ClientUnit) -> bool {
    feed.unit_facts(world, u)
        .ok()
        .and_then(|mut f| crate::rules::draw_order::unit_draws(&mut f).ok())
        .unwrap_or(true)
}

fn unit_pickable(world: &ClientWorld, feed: &dyn super::ViewFeed, u: &ClientUnit) -> bool {
    if !matches!(u.key.unit_type, MONSTER | OBJECT) || Some(u.key) == world.local_player {
        return false;
    }
    if u.key.unit_type == MONSTER && !monster_hoverable(world, u) {
        return false;
    }
    if u.key.unit_type == OBJECT
        && world
            .objclient
            .selectable
            .get(u.class as usize)
            .is_some_and(|s| s[(u.mode & 7) as usize] == 0)
    {
        return false;
    }
    unit_visible(world, feed, u)
}

/// The shake that puts the click's camera, centred on the player at `own`
/// (16.16), where the picture on screen shows the ground: `drawn` is the
/// last tick frame's camera, `shift` how far the ground is from there.
pub fn click_shake(
    drawn: &Camera,
    shift: (i32, i32),
    size: FrameSize,
    mode: OpenMode,
    own: (u32, u32),
) -> (i32, i32) {
    let still = Camera::new(size, mode, moving_to_client(own.0, own.1), (0, 0));
    (
        drawn.unit.x - shift.0 - still.unit.x,
        drawn.unit.y - shift.1 - still.unit.y,
    )
}

/// Drops units excluded from drawing (out of line-of-sight or skipped) so hover cannot pick them.
fn filter_visible(
    world: &ClientWorld,
    feed: &dyn super::ViewFeed,
    rects: &mut UnitRects,
    layers: &mut UnitLayers,
) {
    rects.retain(|k, _| {
        let Some(u) = world.units.get(k) else {
            return true;
        };
        unit_visible(world, feed, u)
    });
    layers.retain(|k, _| rects.contains_key(k));
}

#[cfg(test)]
#[path = "shown_pick_tests.rs"]
mod tests;

#[cfg(test)]
mod los_tests {
    use super::*;
    use crate::bridge::world::{ClientUnit, MONSTER, OBJECT};
    use crate::rules::draw_order::UnitFacts;
    use crate::rules::MapTile;
    use crate::world_view::{RunningShake, ViewError, ViewFeed};
    use d2_sim::rng::Seed;

    struct HiddenMonsterFeed(UnitKey, Seed);

    impl crate::rules::ViewSource for HiddenMonsterFeed {
        fn unit_position(
            &self,
            _: &ClientUnit,
        ) -> Result<crate::rules::camera::UnitPosition, String> {
            Err("unused".into())
        }
        fn unit_offset(
            &self,
            _: &ClientUnit,
            _: &crate::world_view::UnitPose,
        ) -> Result<(i32, i32), String> {
            Ok((0, 0))
        }
        fn map_tiles(
            &self,
            _: &ClientWorld,
            _: &crate::world_view::ViewAssets,
        ) -> Result<Vec<MapTile>, ViewError> {
            Ok(Vec::new())
        }
    }

    impl ViewFeed for HiddenMonsterFeed {
        fn player(
            &self,
            _: &ClientWorld,
        ) -> Result<Option<crate::rules::camera::UnitPosition>, ViewError> {
            Ok(None)
        }
        fn open_mode(&self, _: &ClientWorld) -> Result<OpenMode, ViewError> {
            Ok(OpenMode::NONE)
        }
        fn shake(&self, _: &ClientWorld) -> Result<Option<RunningShake>, ViewError> {
            Ok(None)
        }
        fn player_seed(&mut self, _: &ClientWorld) -> Result<&mut Seed, ViewError> {
            Ok(&mut self.1)
        }
        fn blank_screen(&self, _: &ClientWorld) -> Result<bool, ViewError> {
            Ok(false)
        }
        fn unit_facts(&self, _: &ClientWorld, unit: &ClientUnit) -> Result<UnitFacts, ViewError> {
            Ok(UnitFacts {
                unit_type: unit.key.unit_type,
                mode: unit.mode,
                sight_hidden: Some(unit.key == self.0),
                ..UnitFacts::default()
            })
        }
    }

    #[test]
    fn hidden_monster_behind_door_cannot_steal_door_hover() {
        let mut world = ClientWorld::default();
        let monster = UnitKey::new(MONSTER, 10);
        let door = UnitKey::new(OBJECT, 20);
        let mut m = ClientUnit::new(monster);
        m.mode = 1;
        world.units.insert(monster, m);
        let mut d = ClientUnit::new(door);
        d.mode = 0;
        world.units.insert(door, d);

        let rect = (100, 100, 140, 180);
        let mut rects: UnitRects = [(monster, rect), (door, rect)].into();
        let mut layers = UnitLayers::new();

        // Without LOS filtering, monster priority (0) beats door priority (-6).
        assert_eq!(
            PickSet {
                rects: rects.clone(),
                ..PickSet::default()
            }
            .pick(&world, &Shown::default(), (120, 140), None),
            Some(monster)
        );

        filter_visible(
            &world,
            &HiddenMonsterFeed(monster, Seed::default()),
            &mut rects,
            &mut layers,
        );
        assert_eq!(
            PickSet {
                rects,
                layers,
                ..PickSet::default()
            }
            .pick(&world, &Shown::default(), (120, 140), None),
            Some(door)
        );
    }
}

#[cfg(test)]
mod pick_equiv_tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use d2_formats::cof::Cof;
    use d2_formats::palette::{Palette, Rgb};
    use d2_sim::drlg::{DrlgData, LevelDef, LevelTypes, WarpDef};
    use d2_sim::rng::Seed;

    use super::*;
    use crate::assets::path::{CanonicalPath, MemorySource};
    use crate::bridge::drlg::{ClientDrlg, DrlgSource};
    use crate::bridge::hover::{unit_feet, CorpseClass, CorpseTables};
    use crate::bridge::items::{ItemArtRow, ItemArtRows};
    use crate::bridge::skills::{SkillEntry, SkillList};
    use crate::bridge::world::{ItemData, ItemRecord, KindData, PlayerData, PLAYER, TILE};
    use crate::composite::{ComponentFrame, ComponentRequest, CompositeError, UnitParams};
    use crate::frames::{FramePart, FrameSet, FrameSetKey, IndexFrame};
    use crate::rules::camera::UnitPosition;
    use crate::rules::draw_order::UnitFacts;
    use crate::rules::MapTile;
    use crate::scene::{order::pass, BlendOp, ItemTag, Rect, ShadeChain};
    use crate::ui::{ImageRequest, TextRequest};
    use crate::world_view::ground_items::GroundItems;
    use crate::world_view::{
        build, RunningShake, TileDraw, UiRules, UiSprite, UnitPose, ViewAssets, ViewError,
        ViewFeed, ViewRules,
    };

    const COF_PATH: &str = "data/global/test/unit.cof";
    const CEL_PATH: &str = "data/global/test/unit.dc6";
    const FIND_ITEM: u16 = 142;

    struct NoTypes;
    impl LevelTypes for NoTypes {}

    struct NoTiles;
    impl d2_sim::drlg::TileSource for NoTiles {
        fn dt1(&self, _: &[u8]) -> Option<&[d2_sim::drlg::TileInfo]> {
            None
        }
    }

    struct TestRules;

    impl ViewRules for TestRules {
        fn tiles(&self, _: &ClientWorld, _: &ViewAssets) -> Result<Vec<TileDraw>, ViewError> {
            Ok(Vec::new())
        }

        fn unit_pose(
            &self,
            _: &ClientWorld,
            unit: &ClientUnit,
        ) -> Result<Option<UnitPose>, ViewError> {
            if !matches!(unit.key.unit_type, PLAYER | MONSTER | OBJECT) {
                return Ok(None);
            }
            Ok(Some(UnitPose {
                cof: CanonicalPath::new(COF_PATH).unwrap(),
                dir: 0,
                dir64: 0,
                frame: 0,
                sub_frame: 0,
            }))
        }

        fn unit_params(
            &self,
            _: &ClientWorld,
            unit: &ClientUnit,
            _: &UnitPose,
        ) -> Result<UnitParams, ViewError> {
            Ok(UnitParams {
                pass: pass::WALLS_UNITS,
                major: 0,
                minor: 0,
                clip: Rect::world_clip(),
                tag: ItemTag::Unit(unit.key.guid),
            })
        }

        fn component_frame(
            &self,
            _: &ClientUnit,
            _: &UnitPose,
            _: &ComponentRequest<'_>,
        ) -> Result<ComponentFrame, CompositeError> {
            Ok(ComponentFrame {
                set: FrameSetKey::new(CEL_PATH, FramePart::Dir(0)).unwrap(),
                index: 0,
            })
        }

        fn place(
            &self,
            _: &ClientUnit,
            _: &UnitPose,
            _: &ComponentRequest<'_>,
            _: &IndexFrame,
        ) -> Result<(i32, i32), CompositeError> {
            Ok((0, 0))
        }

        fn shade(
            &self,
            _: &ClientUnit,
            _: &ComponentRequest<'_>,
        ) -> Result<ShadeChain, CompositeError> {
            Ok(ShadeChain::EMPTY)
        }

        fn blend(
            &self,
            _: &ClientUnit,
            _: &ComponentRequest<'_>,
        ) -> Result<BlendOp, CompositeError> {
            Ok(BlendOp::Opaque)
        }
    }

    impl UiRules for TestRules {
        fn ui_image(&self, _: &ImageRequest, _: &ViewAssets) -> Result<UiSprite, ViewError> {
            unreachable!()
        }

        fn ui_text(&self, _: &TextRequest, _: &ViewAssets) -> Result<Vec<UiSprite>, ViewError> {
            unreachable!()
        }

        fn ui_pass(&self) -> Result<u32, ViewError> {
            Ok(pass::UI)
        }
    }

    struct TestFeed {
        hidden: BTreeSet<UnitKey>,
        seed: Seed,
    }

    impl crate::rules::ViewSource for TestFeed {
        fn unit_position(&self, unit: &ClientUnit) -> Result<UnitPosition, String> {
            let (sx, sy) = unit.position.ok_or_else(|| "no position".to_string())?;
            if matches!(unit.key.unit_type, OBJECT | ITEM | TILE) {
                Ok(UnitPosition::Static {
                    sx: i32::from(sx),
                    sy: i32::from(sy),
                })
            } else {
                Ok(UnitPosition::Moving {
                    x16: (u32::from(sx) << 16) | 0x8000,
                    y16: (u32::from(sy) << 16) | 0x8000,
                })
            }
        }

        fn unit_offset(&self, _: &ClientUnit, _: &UnitPose) -> Result<(i32, i32), String> {
            Ok((0, 0))
        }

        fn map_tiles(&self, _: &ClientWorld, _: &ViewAssets) -> Result<Vec<MapTile>, ViewError> {
            Ok(Vec::new())
        }
    }

    impl ViewFeed for TestFeed {
        fn player(&self, world: &ClientWorld) -> Result<Option<UnitPosition>, ViewError> {
            let Some(u) = world.local() else {
                return Ok(None);
            };
            Ok(crate::rules::ViewSource::unit_position(self, u).ok())
        }

        fn open_mode(&self, _: &ClientWorld) -> Result<OpenMode, ViewError> {
            Ok(OpenMode::NONE)
        }

        fn edge_clip(&self) -> bool {
            true
        }

        fn shake(&self, _: &ClientWorld) -> Result<Option<RunningShake>, ViewError> {
            Ok(None)
        }

        fn player_seed(&mut self, _: &ClientWorld) -> Result<&mut Seed, ViewError> {
            Ok(&mut self.seed)
        }

        fn blank_screen(&self, _: &ClientWorld) -> Result<bool, ViewError> {
            Ok(false)
        }

        fn unit_facts(&self, _: &ClientWorld, unit: &ClientUnit) -> Result<UnitFacts, ViewError> {
            Ok(UnitFacts {
                unit_type: unit.key.unit_type,
                mode: unit.mode,
                sight_hidden: Some(self.hidden.contains(&unit.key)),
                ..UnitFacts::default()
            })
        }
    }

    fn item_stream(loc: (u16, u16), code: &[u8; 4]) -> Vec<u8> {
        let bits = [
            (0x10u32, 32u32),
            (0x65, 10),
            (3, 3),
            (u32::from(loc.0), 16),
            (u32::from(loc.1), 16),
            (u32::from_le_bytes(*code), 32),
        ];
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

    fn flippy_dc6() -> Vec<u8> {
        let rows = [4u8, 1, 2, 3, 4, 0x80, 4, 1, 2, 3, 4, 0x80];
        let mut d = Vec::new();
        for v in [6i32, 1, 0] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(&[0xEE; 4]);
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&((d.len() + 4) as u32).to_le_bytes());
        for v in [0i32, 4, 2, 0, 0, 0, 0, rows.len() as i32] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(&rows);
        d.extend_from_slice(&[0xEE; 3]);
        d
    }

    fn synthetic_cof() -> Cof {
        let mut v = vec![1, 1, 1, 20, 0, 0, 0, 0];
        for x in [-12i32, 12, -24, 0] {
            v.extend_from_slice(&x.to_le_bytes());
        }
        v.extend_from_slice(&256u32.to_le_bytes());
        v.extend_from_slice(&[1, 0, 1, 0, 0]);
        v.extend_from_slice(b"hth\0");
        v.push(0);
        v.push(1);
        Cof::parse(&v).unwrap()
    }

    struct PickFixture {
        world: ClientWorld,
        state: WorldViewState,
        camera: Camera,
        player_pt: (i32, i32),
        samples: Vec<(i32, i32)>,
    }

    fn fixture() -> PickFixture {
        let mut data = DrlgData {
            levels: vec![LevelDef::default(); 4],
            ..DrlgData::default()
        };
        for l in &mut data.levels {
            l.warp = [-1; 8];
        }
        data.warps = vec![WarpDef {
            id: 7,
            direction: b'b',
            select: (-20, -40, 40, 30),
            ..WarpDef::default()
        }];
        let drlg_src = DrlgSource {
            data: Arc::new(data),
            tiles: Arc::new(NoTiles),
            types: Arc::new(|| Box::new(NoTypes)),
        };
        let mut world = ClientWorld {
            drlg: Some(ClientDrlg::build(&drlg_src, 0, 1, 0).unwrap()),
            ..ClientWorld::default()
        };

        let local_key = UnitKey::new(PLAYER, 1);
        let mut local = ClientUnit::new(local_key);
        local.position = Some((100, 100));
        local.kind = KindData::Player(PlayerData::default());
        local.skills = Some(SkillList {
            entries: vec![SkillEntry {
                skill: FIND_ITEM,
                ..SkillEntry::default()
            }],
            right: Some(0),
            ..SkillList::default()
        });
        world.units.insert(local_key, local);
        world.local_player = Some(local_key);

        let mut selectproc = vec![0; 200];
        selectproc[FIND_ITEM as usize] = 5;
        let mut monsters = vec![None; 20];
        monsters[19] = Some(CorpseClass {
            corpse_sel: true,
            soft: true,
            moves: Some(true),
            can_switch: true,
            base_id: 19,
        });
        world.corpse_tables = CorpseTables {
            selectproc,
            monsters,
            udead: vec![false],
        };
        world.objclient.selectable = vec![[1; 8], [0; 8]];

        let monster_key = UnitKey::new(MONSTER, 10);
        let mut monster = ClientUnit::new(monster_key);
        monster.class = 19;
        monster.mode = 1;
        monster.position = Some((102, 100));
        world.units.insert(monster_key, monster);

        let monster2_key = UnitKey::new(MONSTER, 13);
        let mut monster2 = ClientUnit::new(monster2_key);
        monster2.class = 19;
        monster2.mode = 1;
        monster2.position = Some((102, 100));
        world.units.insert(monster2_key, monster2);

        let corpse_key = UnitKey::new(MONSTER, 11);
        let mut corpse = ClientUnit::new(corpse_key);
        corpse.class = 19;
        corpse.mode = 12;
        corpse.flag_2 = Some(false);
        corpse.flag_4 = true;
        corpse.position = Some((100, 103));
        world.units.insert(corpse_key, corpse);

        let hidden_monster_key = UnitKey::new(MONSTER, 12);
        let mut hidden_monster = ClientUnit::new(hidden_monster_key);
        hidden_monster.class = 19;
        hidden_monster.mode = 1;
        hidden_monster.position = Some((98, 100));
        world.units.insert(hidden_monster_key, hidden_monster);

        let sel_obj_key = UnitKey::new(OBJECT, 20);
        let mut sel_obj = ClientUnit::new(sel_obj_key);
        sel_obj.class = 0;
        sel_obj.mode = 0;
        sel_obj.position = Some((98, 100));
        world.units.insert(sel_obj_key, sel_obj);

        let unsel_obj_key = UnitKey::new(OBJECT, 21);
        let mut unsel_obj = ClientUnit::new(unsel_obj_key);
        unsel_obj.class = 1;
        unsel_obj.mode = 0;
        unsel_obj.position = Some((104, 100));
        world.units.insert(unsel_obj_key, unsel_obj);

        let set_c_mon_key = UnitKey::new(MONSTER, 50);
        let mut set_c_mon = ClientUnit::new(set_c_mon_key);
        set_c_mon.class = 19;
        set_c_mon.mode = 1;
        set_c_mon.position = Some((102, 100));
        world.objclient.set_c.insert(set_c_mon_key, set_c_mon);

        let set_c_obj_key = UnitKey::new(OBJECT, 51);
        let mut set_c_obj = ClientUnit::new(set_c_obj_key);
        set_c_obj.class = 0;
        set_c_obj.mode = 0;
        set_c_obj.position = Some((98, 100));
        world.objclient.set_c.insert(set_c_obj_key, set_c_obj);

        let item_key = UnitKey::new(ITEM, 30);
        let mut item = ClientUnit::new(item_key);
        item.position = Some((100, 97));
        item.mode = 3;
        item.frame = 0x1000;
        item.flag_2 = Some(true);
        item.kind = KindData::Item(ItemData {
            last: Some(ItemRecord {
                id: 0x9C,
                action: 0,
                category: 0,
                owner: None,
                seq: 0,
                stream: item_stream((100, 97), b"cap "),
            }),
            ..ItemData::default()
        });
        world.units.insert(item_key, item);

        let tile_key = UnitKey::new(TILE, 40);
        let mut tile = ClientUnit::new(tile_key);
        tile.class = 7;
        tile.position = Some((102, 102));
        world.units.insert(tile_key, tile);

        let mut assets = ViewAssets::new(Palette {
            colors: [Rgb::default(); 256],
        });
        assets
            .cofs
            .insert(CanonicalPath::new(COF_PATH).unwrap(), synthetic_cof());
        assets
            .frames
            .insert(
                FrameSetKey::new(CEL_PATH, FramePart::Dir(0)).unwrap(),
                FrameSet {
                    frames: vec![IndexFrame::new(24, 24, -12, -24, vec![1; 24 * 24]).unwrap()],
                },
            )
            .unwrap();

        let mut src = MemorySource::default();
        src.insert("data\\global\\items\\flpcap.dc6", flippy_dc6());
        let mut rows = ItemArtRows::default();
        rows.0.insert(
            *b"cap ",
            ItemArtRow {
                inv_w: 2,
                inv_h: 2,
                inv_file: "invcap".into(),
                flippy_file: "flpcap".into(),
                beltable: false,
            },
        );
        let mut ground = GroundItems::new(Arc::new(src), rows);
        ground.ensure(&world, &mut assets);

        let mut state = WorldViewState::new(
            assets,
            Box::new(TestRules),
            Box::new(TestFeed {
                hidden: BTreeSet::from([hidden_monster_key]),
                seed: Seed::default(),
            }),
        );
        state.ground_items = ground;

        let at = moving_to_client((100 << 16) | 0x8000, (100 << 16) | 0x8000);
        let camera = Camera::new(FrameSize::D2GAMMA, OpenMode::NONE, at, (0, 0));
        let player_pt = (at.x, at.y);
        let body_center = |kind, cell| {
            let (x, y) = unit_feet(&camera, kind, cell);
            (x, y - 12)
        };
        let samples = vec![
            body_center(PLAYER, (100, 100)),
            body_center(MONSTER, (102, 100)),
            body_center(MONSTER, (100, 103)),
            body_center(OBJECT, (98, 100)),
            body_center(OBJECT, (104, 100)),
            unit_feet(&camera, ITEM, (100, 97)),
            {
                let (x, y) = unit_feet(&camera, TILE, (102, 102));
                (x, y - 20)
            },
            (10, 10),
        ];
        PickFixture {
            world,
            state,
            camera,
            player_pt,
            samples,
        }
    }

    #[test]
    fn from_wide_matches_of_and_pick_at_matches_pick() {
        let PickFixture {
            world,
            state,
            camera,
            player_pt,
            samples,
        } = fixture();
        let feed = state.feed.as_ref();
        let view =
            OriginalView::new(camera, state.rules.as_ref(), feed).with_edge_clip(feed.edge_clip());
        let wide = build(&world, &[], &view, &state.assets).unwrap();

        let from_of = PickSet::of(&world, &state, camera, Some(player_pt));
        let from_wide = PickSet::from_wide(&world, &state, &wide, camera, Some(player_pt));
        assert_eq!(from_wide.rects, from_of.rects);
        assert_eq!(from_wide.layers, from_of.layers);
        assert_eq!(from_wide.points, from_of.points);
        assert_eq!(from_wide.player, from_of.player);

        let prevs = [
            None,
            Some(UnitKey::new(MONSTER, 10)),
            Some(UnitKey::new(MONSTER, 11)),
            Some(UnitKey::new(MONSTER, 12)),
            Some(UnitKey::new(MONSTER, 13)),
            Some(UnitKey::new(OBJECT, 20)),
            Some(UnitKey::new(OBJECT, 21)),
            Some(UnitKey::new(ITEM, 30)),
            Some(UnitKey::new(TILE, 40)),
        ];
        let mut saw_kinds = BTreeSet::new();
        for &mouse in &samples {
            for &prev in &prevs {
                let want = from_of.pick(&world, &Shown::default(), mouse, prev);
                let got_wide = from_wide.pick(&world, &Shown::default(), mouse, prev);
                let got_at = PickSet::pick_at(&world, &state, camera, mouse, prev, Some(player_pt));
                assert_eq!(
                    got_wide, want,
                    "from_wide mismatch at {mouse:?} prev {prev:?}"
                );
                assert_eq!(got_at, want, "pick_at mismatch at {mouse:?} prev {prev:?}");
                if let Some(k) = want {
                    saw_kinds.insert(k);
                }
            }
        }
        assert!(saw_kinds.contains(&UnitKey::new(MONSTER, 10)));
        assert!(saw_kinds.contains(&UnitKey::new(MONSTER, 11)));
        assert!(!saw_kinds.contains(&UnitKey::new(MONSTER, 12)));
        assert!(saw_kinds.contains(&UnitKey::new(MONSTER, 13)));
        assert!(saw_kinds.contains(&UnitKey::new(OBJECT, 20)));
        assert!(!saw_kinds.contains(&UnitKey::new(OBJECT, 21)));
        assert!(saw_kinds.contains(&UnitKey::new(ITEM, 30)));
        assert!(saw_kinds.contains(&UnitKey::new(TILE, 40)));
    }
}
