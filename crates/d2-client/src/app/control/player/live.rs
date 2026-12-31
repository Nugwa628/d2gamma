//! The running game as the player commands read and drive it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bevy::prelude::{Resource, World};
use d2_data::tables::{Monstats, Superuniques};
use d2_proto::dev::{DevCommand, Target};
use d2_server::dev::{DevCatalog, DevServer};
use d2_server::seams::Clock;
use d2_sim::drlg::preset::{Ds1File, PresetUnit};
use d2_sim::drlg::LevelIdx;
use d2_sim::wiring::worldgen::{SharedTypes, WorldTypes};

use super::nav::{self, Rect};
use super::parse::What;
use super::{panel, Input, Item, Kind, LevelMap, Link, Me, Opens, Place, Room, Slot, Spec, Unit};
use super::{View, Waypoint};
use crate::app::control::protocol::{self, MessageLog};
use crate::app::game_map::overrides;
use crate::app::server_thread::ThreadLink;
use crate::app::single_player::{self, LiveData};
use crate::bridge::items;
use crate::bridge::world::{ITEM, MONSTER, OBJECT, PLAYER, TILE};
use crate::bridge::BridgeResource;
use crate::ui::messages::socket::Step;
use crate::ui::ui_ids::UiElement;
use crate::ui::{Point, UiEvent};
use crate::world_view::script_skills::{name_key, SkillNames};
use crate::world_view::walk::PreviewWalk;
use crate::world_view::{WorldViewState, WorldViewUi};

type Thread<C> = Mutex<ThreadLink<single_player::Link<C>>>;

/// The names the commands look up, from the game's tables.
#[derive(Resource)]
pub struct Names {
    catalog: DevCatalog,
    skills: Option<SkillNames>,
    /// Level pairs joined over their border that the tables do not name.
    borders: Vec<(u32, u32)>,
    /// The operate function of each object class.
    operate: Vec<u8>,
    /// How many monster classes there are, and the class of each named boss.
    monsters: u32,
    bosses: Vec<u32>,
    files: MapFiles,
}

/// What the map puts somewhere: unit type, class, cell.
type Placed = (u8, u32, nav::Cell);

/// The units of the map files read so far, by path, in cells of the file.
type MapFiles = Arc<Mutex<BTreeMap<Vec<u8>, Vec<Placed>>>>;

/// Units that stand there only by chance: the game draws for them when the
/// character comes near.
fn by_chance(unit_type: u32, class: i32) -> bool {
    matches!(
        (unit_type, class),
        (1, 204 | 205 | 371 | 372) | (2, 196 | 261 | 581)
    )
}

/// What the map places in the rooms of `level` that were never built. The
/// game reads a map file when the character first comes near; this only looks
/// into the file it will take.
fn unbuilt(types: &WorldTypes, act: u8, level: LevelIdx, files: &MapFiles) -> Vec<Placed> {
    let Some(presets) = types.act_presets(act) else {
        return Vec::new();
    };
    let placed = |u: &PresetUnit| {
        let class = u32::try_from(u.class).ok()?;
        (!by_chance(u.unit_type, u.class)).then_some((u.unit_type as u8, class, (u.x, u.y)))
    };
    let data = &types.preset_data;
    let read = |path: &Vec<u8>| -> Vec<Placed> {
        let input = types.ds1.ds1(path);
        let file = input.and_then(|i| Ds1File::from_input(i, data).ok());
        let own = file.map(|f| f.units).unwrap_or_default();
        let extra = types.ds1.extra_units(path);
        own.iter().chain(extra).filter_map(placed).collect()
    };
    let mut files = files.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for map in presets.level_maps(level) {
        let Ok(map) = presets.map(*map) else { continue };
        if map.ds1.is_some() {
            continue;
        }
        let row = data.def(map.def).ok();
        let picked = usize::try_from(map.picked_file).ok();
        let Some(path) = row.zip(picked).and_then(|(r, n)| r.file.get(n)) else {
            continue;
        };
        let units = files.entry(path.clone()).or_insert_with(|| read(path));
        let at = rect(map.rect);
        out.extend(
            units
                .iter()
                .map(|&(t, c, (x, y))| (t, c, (at.x + x, at.y + y))),
        );
    }
    out
}

/// The operate function of a teleport pad.
const OPERATE_PAD: u8 = 27;

/// The window an object with this operate function opens in `mode`.
fn opens(operate: u8, mode: u32) -> Option<Opens> {
    let (panel, needs_item) = match operate {
        17 | 25 => (panel::SOCKET, true),
        // The first use of a waypoint only turns it on.
        23 if mode != 0 => (panel::WAYPOINT, false),
        32 => (panel::STASH, false),
        _ => return None,
    };
    Some(Opens { panel, needs_item })
}

impl Names {
    pub fn load(live: &LiveData) -> Result<Names, String> {
        let strings = crate::app::strings::TableStrings::load(
            live.archives.as_ref(),
            crate::app::strings::LANG,
        )
        .map_err(|e| e.to_string())?;
        let over = overrides::parse(overrides::BASE)?;
        let mut borders: Vec<(u32, u32)> = over
            .paths
            .iter()
            .flat_map(|p| p.areas.windows(2).map(|w| (w[0], w[1])))
            .collect();
        borders.extend(over.links.iter().map(|l| (l.from, l.to)));
        Ok(Names {
            catalog: crate::app::dev::catalog(live, &strings),
            skills: SkillNames::load(live.archives.as_ref())?,
            borders,
            files: MapFiles::default(),
            operate: live.waypoints.objects.iter().map(|o| o.operatefn).collect(),
            monsters: live
                .tables
                .rows::<Monstats>()
                .map_err(|e| e.to_string())?
                .len() as u32,
            bosses: live
                .tables
                .rows::<Superuniques>()
                .map_err(|e| e.to_string())?
                .iter()
                .map(|r| r.class)
                .collect(),
        })
    }
}

/// The monster class of a map unit: the map numbers the named bosses after
/// the last of the `monsters` classes.
fn placed_class(unit_type: u8, class: u32, monsters: u32, bosses: &[u32]) -> u32 {
    let boss = class.checked_sub(monsters).filter(|_| unit_type == MONSTER);
    let found = boss.and_then(|b| bosses.get(b as usize));
    found.copied().unwrap_or(class)
}

/// Loads [`Names`] into `world` once.
pub fn load_names(world: &mut World, live: &LiveData) -> Result<(), String> {
    if !world.contains_resource::<Names>() {
        let names = Names::load(live)?;
        world.insert_resource(names);
    }
    Ok(())
}

fn names(world: &World) -> Result<&Names, String> {
    world
        .get_resource::<Names>()
        .ok_or_else(|| "this run loaded no names for the player commands".into())
}

fn text(t: &[u16]) -> String {
    plain(&String::from_utf16_lossy(t))
}

/// `t` without its colour codes (`ÿc` and one character).
fn plain(t: &str) -> String {
    let mut parts = t.split("ÿc");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |out, p| {
        let mut rest = p.chars();
        rest.next();
        out + rest.as_str()
    })
}

/// The name of an item on the ground: its label, else its code.
fn ground_name(label: Option<&str>, item: Option<[u8; 4]>) -> String {
    label.map_or_else(|| code(item), plain)
}

pub fn view(world: &World) -> Result<View, String> {
    let bridge = &world.resource::<BridgeResource>().0;
    let w = bridge.world();
    let ui = world.non_send::<WorldViewUi>();
    let o = ui.original.as_ref().ok_or("the game UI is not up")?;
    let state = world.resource::<WorldViewState>();
    let me = w.local().ok_or("no local player")?;
    let cell = w.local_cell().ok_or("the local player has no place yet")?;
    let stat = |id: u16| w.total(me.key, id, 0);
    let level = w.player_level().map_or(0, u32::from);
    // The string of an empty table cell stands for no name.
    let unnamed = ui
        .strings
        .get_id(crate::ui::original::skill_hover_lines::STR_DUMMY);
    let string = |id: u16| {
        let found = ui.strings.get_id(id).filter(|t| Some(*t) != unnamed);
        found.map(text).unwrap_or_default()
    };
    let menu = o.npc_menu();
    let topics = o.npc_topics();
    let rows = if let Some(t) = &topics {
        let n = (0..t.len())
            .filter(|&k| o.npc_topic_point(k).is_some())
            .count();
        t[t.len() - n..].iter().map(|t| text(t)).collect()
    } else {
        menu.as_ref()
            .filter(|m| !m.talking)
            .map(|m| m.rows.iter().map(|r| string(r.string)).collect())
            .unwrap_or_default()
    };
    let shop = o.shop_state().open.is_some() && o.is_open(panel::SHOP);
    let cam = state
        .anchor
        .map(|a| {
            a.camera(
                crate::rules::camera::FrameSize::play(),
                crate::rules::camera::OpenMode::NONE,
            )
        })
        .or_else(|| crate::world_view::input_script::script_camera(w, None))
        .ok_or("no camera")?;
    let ground = o.ground_label_texts(w);
    let named = names(world)?;
    let units = w
        .units
        .iter()
        .filter(|(k, _)| Some(**k) != w.local_player)
        .filter_map(|(k, u)| {
            let pos = u.position?;
            let label = |key| {
                state
                    .object_labels
                    .text(w, key, ui.strings.as_ref())
                    .filter(|t| Some(t.as_slice()) != unnamed)
                    .map(|t| text(&t))
                    .unwrap_or_default()
            };
            let mut at = crate::bridge::hover::unit_feet(&cam, k.unit_type, pos);
            let mut leads_to = None;
            let mut item_code = String::new();
            let mut door = false;
            let mut wears = 0;
            let mut window = None;
            let (kind, name) = match k.unit_type {
                PLAYER if u.mode == crate::bridge::modes::player_mode::DEAD => {
                    wears = items::owned_items(w, *k).len() as u32;
                    (Kind::Corpse, "corpse".to_owned())
                }
                PLAYER => (Kind::Player, String::new()),
                MONSTER => {
                    let row = state.monster_labels.rows.get(u.class as usize)?;
                    let kind = if row.interact {
                        Kind::Npc
                    } else {
                        Kind::Monster
                    };
                    (kind, string(row.name_str))
                }
                OBJECT => {
                    let row = state.object_labels.rows.get(u.class as usize);
                    door = row.is_some_and(|r| r.is_door);
                    let operate = named.operate.get(u.class as usize);
                    window = operate.and_then(|&f| opens(f, u.mode));
                    let label = label(*k);
                    let name = label.lines().next().unwrap_or_default().trim();
                    (Kind::Object, name.to_owned())
                }
                ITEM => {
                    let i = items::item(w, *k).filter(|i| i.on_ground())?;
                    let label = ground.get(&k.guid);
                    item_code = code(i.code);
                    (Kind::Item, ground_name(label.map(String::as_str), i.code))
                }
                TILE => {
                    let (l, t, r, b) = crate::bridge::hover::tile_rect(w, &cam, u)?;
                    at = ((l + r) / 2, (t + b) / 2);
                    leads_to = w
                        .unit_room(*k)
                        .and_then(|r| w.drlg.as_ref()?.warp_dest_level(r.room, u.class));
                    (Kind::Exit, label(*k))
                }
                _ => return None,
            };
            let selectable = kind != Kind::Monster || crate::bridge::hover::monster_selectable(u);
            Some(Unit {
                key: *k,
                kind,
                class: u.class,
                code: item_code,
                name,
                cell: (i32::from(pos.0), i32::from(pos.1)),
                mode: u.mode,
                dead: kind != Kind::Corpse && u.is_dead(),
                hostile: kind == Kind::Monster
                    && selectable
                    && crate::bridge::combat::hostile(w, bridge.inputs(), *k),
                door,
                wears,
                opens: window,
                life: w.total(*k, 6, 0),
                leads_to,
                at,
            })
        })
        .collect();
    let feet = crate::bridge::hover::unit_feet(&cam, PLAYER, cell);
    let skills = me.skills.as_ref();
    let hand = |i: Option<usize>| Some(skills?.entries.get(i?)?.skill);
    Ok(View {
        me: Me {
            cell: (i32::from(cell.0), i32::from(cell.1)),
            level,
            dead: me.is_dead(),
            life: (stat(6) >> 8, stat(7) >> 8),
            mana: (stat(8) >> 8, stat(9) >> 8),
            clvl: stat(12),
            exp: stat(13) as u32,
            gold: stat(14),
            stat_points: stat(4),
            skill_points: stat(5),
            mode: me.mode,
        },
        feet: (feet.0, feet.1 - 8),
        level_name: named
            .catalog
            .level(&Target::Id(level))
            .map(|(_, n)| n)
            .unwrap_or_default(),
        units,
        hover: state.rect_hover,
        open: (0u8..0x30).filter(|&i| o.is_open(i)).collect(),
        menu: rows,
        topics: topics.is_some(),
        npc: menu.as_ref().map(|m| m.guid),
        talking: menu.is_some_and(|m| m.talking),
        dialog: o.npc_dialog_lines().is_some(),
        waiting: o.npc_waiting_note(),
        shop,
        slot: o.socket_step().and_then(|s| match s {
            Step::Open => Some(Slot::Empty),
            Step::Placed => Some(Slot::Filled),
            Step::Waiting => Some(Slot::Waiting),
            Step::Closed => None,
        }),
        identify: o.identify_pending(),
        waypoints: o
            .waypoint_rows()
            .iter()
            .map(|r| Waypoint {
                level: u32::from(r.level),
                name: text(&r.name),
                known: r.known,
                current: r.current,
            })
            .collect(),
        running: world.resource::<PreviewWalk>().run.run_lock,
        skills: skills.map_or_else(Vec::new, |s| s.entries.iter().map(|e| e.skill).collect()),
        hands: [
            hand(skills.and_then(|s| s.left)),
            hand(skills.and_then(|s| s.right)),
        ],
    })
}

fn code(code: Option<[u8; 4]>) -> String {
    code.map(|c| String::from_utf8_lossy(&c).trim_end().to_owned())
        .unwrap_or_default()
}

/// The stat that counts a stack or a book's scrolls.
const QUANTITY: u16 = 70;

/// Where the player has an item; `held`: the pointer carries it. An item the
/// game took off the pointer keeps its mode in the client and is nowhere.
fn place_of(mode: u8, page: u8, held: bool) -> Option<Place> {
    Some(match (mode, page) {
        (items::mode::STORED, 0) => Place::Pack,
        (items::mode::STORED, 3) => Place::Cube,
        (items::mode::STORED, _) => Place::Stash,
        (items::mode::BODY, _) => Place::Worn,
        (items::mode::BELT, _) => Place::Belt,
        (items::mode::CURSOR, _) if held => Place::Cursor,
        _ => return None,
    })
}

pub fn items_of(world: &World) -> Result<Vec<Item>, String> {
    let w = world.resource::<BridgeResource>().0.world();
    let ui = world.non_send::<WorldViewUi>();
    let o = ui.original.as_ref().ok_or("the game UI is not up")?;
    let space = crate::ui::ui_space::current();
    let name = |guid: u32| plain(&o.item_tip_text(w, guid).join("\n"));
    let shop = o.shop_state();
    // The cube's and the stash's cells, while their window is up.
    let cells = if o.is_open(panel::CUBE) || o.is_open(panel::STASH) {
        elements(world)
    } else {
        Vec::new()
    };
    let mut filled = std::collections::BTreeMap::new();
    for i in items::items(w) {
        if let (items::mode::SOCKETED, Some(into)) = (i.mode, i.owner) {
            *filled.entry(into).or_insert(0) += 1;
        }
    }
    let held = items::cursor_item(w).map(|i| i.key);
    let mut out = Vec::new();
    for i in items::local_items(w) {
        let Some(place) = place_of(i.mode, i.page, held == Some(i.key)) else {
            continue;
        };
        out.push(Item {
            guid: i.key.guid,
            code: code(i.code),
            name: name(i.key.guid),
            place,
            slot: if place == Place::Worn {
                u16::from(i.body)
            } else {
                i.x
            },
            count: w.total(i.key, QUANTITY, 0),
            filled: filled.get(&i.key).copied().unwrap_or(0),
            cell: (i32::from(i.x), i32::from(i.y)),
            size: o.item_size(i.code),
            at: match place {
                Place::Cube | Place::Stash => {
                    let window = if place == Place::Cube {
                        "cube"
                    } else {
                        "stash"
                    };
                    let id = format!("{window}.slot({},{})", i.x, i.y);
                    cells.iter().find(|e| e.id == id).map(|e| e.at)
                }
                _ => o
                    .inv_item_point(w, i.key.guid)
                    .map(|p| space.box_to_frame(p)),
            },
            price: None,
        });
    }
    if shop.open.is_some() {
        for i in items::store_items(w) {
            out.push(Item {
                guid: i.key.guid,
                code: code(i.code),
                name: name(i.key.guid),
                place: Place::Store,
                slot: 0,
                count: w.total(i.key, QUANTITY, 0),
                filled: filled.get(&i.key).copied().unwrap_or(0),
                cell: (i32::from(i.x), i32::from(i.y)),
                size: o.item_size(i.code),
                at: o
                    .store_item_point(w, i.key.guid)
                    .map(|p| space.box_to_frame(p)),
                price: shop.price(i.key.guid),
            });
        }
    }
    Ok(out)
}

fn rect(t: d2_sim::drlg::TileRect) -> Rect {
    Rect {
        x: t.x * 5,
        y: t.y * 5,
        w: t.w * 5,
        h: t.h * 5,
    }
}

fn cell_of(mask: u16) -> u8 {
    use d2_sim::drlg::collision::bits;
    if mask & bits::DOOR != 0 {
        nav::DOOR
    } else if mask & (bits::WALL | bits::NOPLAYER | bits::OBJECT) != 0 {
        nav::WALL
    } else if mask & bits::NO_PATH != 0 {
        nav::UNIT
    } else {
        nav::FREE
    }
}

/// The path-finding cells of a room; `doors`: where its door objects stand.
/// A barred door sets only the object bit.
fn cells_of(at: Rect, masks: &[u16], doors: &[nav::Cell]) -> Vec<u8> {
    use d2_sim::drlg::collision::bits;
    let cell = |(i, &m): (usize, &u16)| {
        let c = (at.x + i as i32 % at.w, at.y + i as i32 / at.w);
        let door = m & (bits::OBJECT | bits::WALL) == bits::OBJECT
            && doors.iter().any(|&d| nav::distance(d, c) <= 2);
        if door {
            nav::DOOR
        } else {
            cell_of(m)
        }
    };
    masks.iter().enumerate().map(cell).collect()
}

/// The levels a room's exits lead to, by its flags: known for every room,
/// streamed in or not.
fn exits(flags: u32, vis: &[u32; 8], warp: &[i32; 8]) -> Vec<u32> {
    use d2_sim::drlg::room_flags::WARP_0;
    (0..8)
        .filter(|&i| flags & (WARP_0 << i) != 0 && warp[i] != -1 && vis[i] != 0)
        .map(|i| vis[i])
        .collect()
}

/// Joins each teleport pad with the one of its class in the same room, else
/// with the nearest in a room beside it.
fn pair_pads(rooms: &mut [Room], is_pad: impl Fn(u32) -> bool) {
    let mut all: Vec<(usize, u32, nav::Cell)> = Vec::new();
    for (n, r) in rooms.iter().enumerate() {
        let pads = r.presets.iter().filter(|p| p.0 == OBJECT && is_pad(p.1));
        all.extend(pads.map(|p| (n, p.1, p.2)));
    }
    for &(n, class, at) in &all {
        let others = all.iter().filter(|o| o.1 == class && o.2 != at);
        let near = others.filter(|o| o.0 == n || rooms[o.0].rect.touches(&rooms[n].rect));
        let to = near.min_by_key(|o| (o.0 != n, nav::distance(o.2, at), o.2));
        if let Some(to) = to.map(|o| o.2) {
            rooms[n].pads.push((at, to));
        }
    }
}

pub fn map<C: Clock + Send + 'static>(
    world: &World,
    server: &Thread<C>,
    levels: &[u32],
) -> Result<Vec<LevelMap>, String> {
    let levels = levels.to_vec();
    let rows = &world.resource::<WorldViewState>().object_labels.rows;
    let is_door: Vec<bool> = rows.iter().map(|r| r.is_door).collect();
    let named = names(world)?;
    let files = named.files.clone();
    let (operate, bosses, monsters) = (named.operate.clone(), named.bosses.clone(), named.monsters);
    with_act(server, move |d, svc, types| {
        let mut out = Vec::new();
        for id in levels {
            let Some(li) = d.find_level(id) else { continue };
            let vis = d.vis_array(svc.data, id).unwrap_or_default();
            let warp = d.warp_array(svc.data, id).unwrap_or([-1; 8]);
            let unbuilt = unbuilt(&types.borrow(), d.act, li, &files);
            let mut rooms = Vec::new();
            for r in d.level_rooms(li) {
                let at = rect(d.room(r).rect);
                let built = svc.types.preset_units(d, r).into_iter();
                let built = built.map(|u| (u.unit_type as u8, u.class, (at.x + u.x, at.y + u.y)));
                let later = unbuilt.iter().copied().filter(|p| at.contains(p.2));
                let presets: Vec<Placed> = built
                    .chain(later)
                    .map(|(t, c, cell)| (t, placed_class(t, c, monsters, &bosses), cell))
                    .collect();
                let doors: Vec<nav::Cell> = presets
                    .iter()
                    .filter(|p| p.0 == OBJECT && is_door.get(p.1 as usize) == Some(&true))
                    .map(|p| p.2)
                    .collect();
                let room = d.room(r);
                let grid = room.active().map(|a| {
                    let c = &a.collision;
                    let r = Rect {
                        x: c.rect.x,
                        y: c.rect.y,
                        w: c.rect.w,
                        h: c.rect.h,
                    };
                    (r, cells_of(r, &c.masks, &doors))
                });
                rooms.push(Room {
                    level: id,
                    rect: at,
                    grid,
                    exits: exits(room.flags, &vis, &warp),
                    presets,
                    pads: Vec::new(),
                });
            }
            pair_pads(&mut rooms, |c| {
                operate.get(c as usize) == Some(&OPERATE_PAD)
            });
            out.push(LevelMap {
                id,
                rect: rect(d.level(li).rect),
                rooms,
            });
        }
        out
    })
}

/// Runs `f` on the map of the local player's act, on the server thread.
fn with_act<C: Clock + Send + 'static, R: Send + 'static>(
    server: &Thread<C>,
    f: impl FnOnce(&mut d2_sim::drlg::Drlg, &mut d2_sim::drlg::Services<'_>, &SharedTypes) -> R
        + Send
        + 'static,
) -> Result<R, String> {
    server
        .lock()
        .map_err(|_| "the server thread failed")?
        .with(|l| {
            let sim = &mut l.host_mut().game;
            let (p, _) = single_player::local_player(sim)?;
            let act = sim.events.action.sys.units.get(p)?.act;
            let types = sim.events.world.types.clone();
            let drlg = &mut sim.events.action.hooks().drlg;
            drlg.with_act(act, &mut sim.game.lists, |d, svc| f(d, svc, &types))
        })
        .map_err(|e| format!("{e:?}"))?
        .ok_or_else(|| "no local player or act".into())
}

pub fn links<C: Clock + Send + 'static>(
    world: &World,
    server: &Thread<C>,
) -> Result<Vec<Link>, String> {
    let borders = names(world)?.borders.clone();
    with_act(server, move |d, svc, _| {
        let mut out: Vec<Link> = Vec::new();
        for from in 1..svc.data.levels.len() as u32 {
            let (Ok(vis), Ok(warp)) = (d.vis_array(svc.data, from), d.warp_array(svc.data, from))
            else {
                continue;
            };
            for (&to, &warp) in vis.iter().zip(&warp).filter(|(to, _)| **to != 0) {
                out.push(Link {
                    from,
                    to,
                    exit: warp >= 0,
                });
            }
        }
        for (a, b) in borders {
            for (from, to) in [(a, b), (b, a)] {
                if !out.iter().any(|l| l.from == from && l.to == to) {
                    out.push(Link {
                        from,
                        to,
                        exit: false,
                    });
                }
            }
        }
        out
    })
}

pub fn elements(world: &World) -> Vec<UiElement> {
    let bridge = world.resource::<BridgeResource>();
    let ui = world.non_send::<WorldViewUi>();
    crate::world_view::ui_bind::ui_elements(&ui.root, bridge.0.world(), &*ui.strings)
}

/// Queues `input`; the window keys to hold for the next pass.
pub fn input(world: &mut World, input: Input) -> Vec<bevy::prelude::KeyCode> {
    let mut ui = world.non_send_mut::<WorldViewUi>();
    let mut pointer = |at: Point, e| protocol::pointer(&mut ui, at, e);
    match input {
        Input::Move(at) => pointer(at, None),
        Input::Press(button, at) => pointer(at, Some(UiEvent::Press { button, at })),
        Input::Release(button, at) => pointer(at, Some(UiEvent::Release { button, at })),
        Input::Key(vk) => return protocol::key(&mut ui, vk),
        Input::Ctrl(on) => {
            if let Some(o) = ui.original.as_mut() {
                o.set_ctrl(on);
            }
        }
    }
    Vec::new()
}

pub fn count(log: &MessageLog, id: u8) -> u32 {
    let log = log.lock().unwrap_or_else(|e| e.into_inner());
    log.get(&id).copied().unwrap_or(0)
}

pub fn skill_id(world: &World, name: &str) -> Result<Option<u16>, String> {
    if let Ok(id) = name.parse() {
        return Ok(Some(id));
    }
    let names = names(world)?;
    let skills = names.skills.as_ref();
    Ok(skills.ok_or("no skills.txt; name skills by id")?.id(name))
}

pub fn level_id(world: &World, name: &str) -> Result<Option<u32>, String> {
    let catalog = &names(world)?.catalog;
    if let Ok(id) = name.parse() {
        return Ok(catalog.level(&Target::Id(id)).ok().map(|l| l.0));
    }
    let found = catalog.level(&Target::Name(name.to_owned())).ok();
    Ok(found
        .filter(|(_, n)| name_key(n) == name_key(name))
        .map(|l| l.0))
}

pub fn classes(world: &World, target: &Spec) -> Vec<(u8, u32)> {
    let state = world.resource::<WorldViewState>();
    let ui = world.non_send::<WorldViewUi>();
    let of = |t: u8| match target.kind {
        None => true,
        Some(Kind::Npc | Kind::Monster) => t == MONSTER,
        Some(Kind::Object) => t == OBJECT,
        Some(Kind::Exit) => t == TILE,
        _ => false,
    };
    let wanted = match &target.what {
        What::Name(n) => n,
        What::Class(c) => {
            let types = [MONSTER, OBJECT, TILE].into_iter();
            return types.filter(|&t| of(t)).map(|t| (t, *c)).collect();
        }
        _ => return Vec::new(),
    };
    let named = |name: Option<&[u16]>, raw: &str| match name {
        Some(t) => name_key(&text(t)) == *wanted,
        None => name_key(raw) == *wanted,
    };
    let monsters = state.monster_labels.rows.iter().enumerate();
    let objects = state.object_labels.rows.iter().enumerate();
    let mut out: Vec<(u8, u32)> = Vec::new();
    if of(MONSTER) {
        out.extend(
            monsters
                .filter(|(_, r)| named(ui.strings.get_id(r.name_str), ""))
                .map(|(c, _)| (MONSTER, c as u32)),
        );
    }
    if of(OBJECT) {
        out.extend(
            objects
                .filter(|(_, r)| named(ui.strings.get(&r.name), &r.name))
                .map(|(c, _)| (OBJECT, c as u32)),
        );
    }
    out
}

pub fn help<C: Clock + Send + 'static>(
    world: &World,
    server: &Thread<C>,
    command: &DevCommand,
) -> Result<String, String> {
    let mut dev = DevServer::new(names(world)?.catalog.clone());
    let command = command.clone();
    let reply = server
        .lock()
        .map_err(|_| "the server thread failed")?
        .with(move |l| {
            let sim = &mut l.host_mut().game;
            let player = single_player::local_player(sim).map(|(p, _)| p);
            dev.apply(sim, player, &command)
        })
        .map_err(|e| format!("{e:?}"))?;
    if reply.ok {
        Ok(reply.text)
    } else {
        Err(reply.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_their_colour_codes() {
        assert_eq!(plain("Durability: 34 of ÿc334"), "Durability: 34 of 34");
        assert_eq!(plain("ÿc4Gold ÿc"), "Gold ");
        let quest = ground_name(Some("ÿc4Khalim's Eye"), Some(*b"qey "));
        assert_eq!(quest, "Khalim's Eye");
        assert_eq!(ground_name(None, Some(*b"qey ")), "qey");
    }

    #[test]
    fn a_room_knows_its_exits_without_being_streamed_in() {
        let vis = [78, 0, 89, 90, 0, 0, 0, 0];
        let warp = [70, -1, 71, -1, -1, -1, -1, -1];
        assert_eq!(exits(0x10 | 0x40 | 0x80, &vis, &warp), [78, 89]);
        assert!(exits(0, &vis, &warp).is_empty());
    }

    #[test]
    fn pads_of_one_class_in_a_room_or_beside_it_are_a_pair() {
        let room = |x: i32, presets| Room {
            level: 74,
            rect: Rect {
                x,
                y: 0,
                w: 20,
                h: 20,
            },
            grid: None,
            exits: Vec::new(),
            presets,
            pads: Vec::new(),
        };
        let mut rooms = [
            room(
                0,
                vec![(2, 192, (2, 2)), (2, 192, (18, 18)), (2, 102, (5, 5))],
            ),
            room(20, vec![(2, 304, (22, 2)), (2, 192, (30, 2))]),
            room(40, vec![(2, 304, (42, 2))]),
            room(200, vec![(2, 305, (202, 2))]),
        ];
        pair_pads(&mut rooms, |c| matches!(c, 192 | 304 | 305));
        assert_eq!(rooms[0].pads, [((2, 2), (18, 18)), ((18, 18), (2, 2))]);
        assert!(rooms[1].pads.contains(&((22, 2), (42, 2))));
        assert_eq!(rooms[2].pads, [((42, 2), (22, 2))]);
        assert!(rooms[3].pads.is_empty());
    }

    #[test]
    fn a_named_boss_on_the_map_is_a_monster_of_its_class() {
        let bosses = [38, 250];
        assert_eq!(placed_class(MONSTER, 701, 700, &bosses), 250);
        assert_eq!(placed_class(MONSTER, 250, 700, &bosses), 250);
        assert_eq!(placed_class(MONSTER, 702, 700, &bosses), 702);
        assert_eq!(placed_class(OBJECT, 701, 700, &bosses), 701);
    }

    #[test]
    fn an_item_the_pointer_no_longer_carries_is_nowhere() {
        use items::mode::{BODY, CURSOR};
        assert_eq!(place_of(CURSOR, 0, true), Some(Place::Cursor));
        assert_eq!(place_of(CURSOR, 0, false), None);
        assert_eq!(place_of(BODY, 0, false), Some(Place::Worn));
    }

    #[test]
    fn a_waypoint_opens_its_window_once_it_is_on() {
        assert_eq!(opens(23, 0), None);
        assert_eq!(opens(23, 2).map(|o| o.panel), Some(panel::WAYPOINT));
        assert_eq!(opens(25, 0).map(|o| o.needs_item), Some(true));
        assert_eq!(opens(8, 0), None);
    }

    #[test]
    fn a_barred_door_is_a_door_and_a_barrel_a_wall() {
        let at = Rect {
            x: 10,
            y: 0,
            w: 9,
            h: 1,
        };
        let masks = [1, 0x400, 0x400, 0x400, 0, 0x806, 0x1080, 0x400, 0x401];
        let cells = cells_of(at, &masks, &[(12, 0)]);
        assert_eq!(cells, b"#DDD.Du##");
    }
}
