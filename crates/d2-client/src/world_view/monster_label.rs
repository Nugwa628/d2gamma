//! The mouse-over label of a hovered monster.
//!
//! A town NPC (`monstats` `interact`): the control panel's pop-up text
//! (text, then the box and glyphs) at
//! the unit's screen point, `PixHeight` above its feet, centred.
//!
//! A hostile monster (`interact` clear, `killable` set, `NameStr` ≠ 0):
//! the name with its health bar at the top of the screen
//! (row 0x20), centred on the part of the screen the open panels leave
//! free. The text is the space string `0xF9B`, again it,
//! the name, and two more of it; a corpse gets `Corpse` (0x90B) and one
//! space instead of the last two and is red (colour 1); a corpse in town
//! gets no label. The text colour is 4 for a unique monster, 3 for a
//! champion (it wins), 1 for a corpse, and 4 again for the classes 0xF3,
//! 0x14D, 0xF2, 0xD3, 0x220, 0x23A, 0xE5 and 0x2C0–0x2C5. The bar is
//! `value` / 128 of the box in dark red, `value` = life · 128 / max life
//! clamped to 2–128; a monster in mode 0 or 0xC has value 0
//! (the plain box).
//!
//! Under the pop-up (right after), two lines in
//! font 6, centred on the same free span: the monster type (`Demon` /
//! `Undead` and a space, then `DescStr`) in the label colour at y =
//! height(font 1) + 0x27, and the immunities (the
//! resistances of 100 or more, each in its own colour code) one font-1
//! line lower when the type line is not empty. A corpse has neither.
// A champion's name has its umod prefix (`champion_name`; measured on a
// hovered champion: "Champion Fallen"). The modifier line (built, drawn)
// is not drawn, only the shift it gives the immunity line: neither the
// recorded champion hover nor the unique one has such a row. PROVISIONAL
// (settled by a recorded superunique hover and the label's name
// branches): a unique's own
// name (monster data +0x2C) is not in the client model, the class `NameStr`
// is shown. Not modelled: the party-roster life percent and the unit flag
// 0x10000.

use crate::bridge::hover::unit_feet;
use crate::bridge::world::{ClientWorld, KindData, UnitKey};
use crate::rules::camera::Camera;
use crate::ui::draw::{TextRequest, TextStyle, UiDraw, UiDrawSink};
use crate::ui::original::hud_tips::{self, PopupBar};
use crate::ui::original::FontMeasure;
use crate::ui::text::TextOpts;
use crate::ui::{Point, StringLookup};

/// The unit type of a monster.
pub const MONSTER: u8 = 1;
/// String 0xF9B: a single space.
pub const STR_SPACE: u16 = 0xF9B;
/// String 0x90B: `Corpse`.
pub const STR_CORPSE: u16 = 0x90B;
/// The label's row (`push 0x20`).
pub const LABEL_Y: i32 = 0x20;
/// String 0x275E `Demon`, 0x275D `Undead`.
pub const STR_DEMON: u16 = 0x275E;
pub const STR_UNDEAD: u16 = 0x275D;
/// `DescStr` 0x1506: no description.
pub const DESC_NONE: u16 = 0x1506;
/// String 0xF9A: the colour-code lead; 0xF0C: the
/// immunity separator.
pub const STR_COLOR: u16 = 0xF9A;
pub const STR_SEPARATOR: u16 = 0xF0C;
/// The font of the type and immunity lines (`push 6`).
pub const LINE_FONT: u16 = 6;
/// The first line's offset below the font-1 height.
const LINE_Y: i32 = 0x27;
/// The immunity table (stat, string, colour code).
const IMMUNITIES: [(u16, u16, u8); 6] = [
    (36, 0x2765, 4),
    (37, 0x2766, 8),
    (39, 0x2761, 1),
    (41, 0x2763, 9),
    (43, 0x2762, 3),
    (45, 0x2764, 2),
];
/// The classes with no immunity line.
const NO_IMMUNITY_CLASSES: std::ops::RangeInclusive<u32> = 0x2C0..=0x2C5;
/// Monster mode 0 (death) and 0xC (dead).
const MODE_DEATH: u32 = 0;
const MODE_DEAD: u32 = 0xC;
/// Monster data type flags: superunique, champion, unique, minion.
const FLAG_SUPERUNIQUE: u8 = 0x02;
const FLAG_CHAMPION: u8 = 0x04;
const FLAG_UNIQUE: u8 = 0x08;
const FLAG_MINION: u8 = 0x10;
const STR_MINION: u16 = 0xC95;
const STR_UNIQUE_TWO: u16 = 0x6B9;
const STR_UNIQUE_THREE: u16 = 0x6BA;
const STR_UMOD_12_NAME: u16 = 0xC27;
const MOD_LINE_MAX_CHARS: usize = 255;
const MOD_LINE_MAX_WIDTH: i32 = 0x1E0;
const UMOD_STRINGS: [u16; 44] = [
    0, 0, 0, 0, 0, 0xC85, 0xC86, 0xC87, 0xC88, 0xC89, 0, 0, 0, 0, 0, 0, 0, 0xC8B, 0xC8A, 0, 0, 0,
    0, 0, 0xC91, 0xC8C, 0xC8E, 0xC8D, 0xC8F, 0xC90, 0xC92, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
/// The classes whose label is gold (...).
const GOLD_CLASSES: [u32; 13] = [
    0xF3, 0x14D, 0xF2, 0xD3, 0x220, 0x23A, 0xE5, 0x2C4, 0x2C3, 0x2C2, 0x2C1, 0x2C5, 0x2C0,
];

/// Which UI states leave the screen free for the label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FreeScreen {
    /// One of the states 0x17, 0x19, 0x1A, 0x0C, 0x1C, 0x1B is open: no
    /// label.
    pub blocked: bool,
    /// A left panel is open (states 0x1D, 0x16, 2, 0x0F, 0x24, 0x25, 0x14):
    /// the label's span starts at W / 2.
    pub left: bool,
    /// A right panel is open (states 1, 4): the span ends at W / 2.
    pub right: bool,
}

impl FreeScreen {
    /// The span (left, right) of the free part of a screen of width `w`;
    /// `None` when returns 0.
    ///
    /// An open side panel takes its columns from its edge of the frame
    /// ([`crate::rules::camera::side_panel_span`]: W / 2 at 4:3); a
    /// blocking panel set takes both sides, which at 4:3 leaves nothing
    /// and in a wider frame leaves the world between the panels.
    pub fn span(self, w: i32) -> Option<(i32, i32)> {
        let span = crate::rules::camera::side_panel_span(w);
        let left = if self.left || self.blocked { span } else { 0 };
        let right = if self.right || self.blocked {
            w - span
        } else {
            w
        };
        (left < right).then_some((left, right))
    }
}

/// What the label draw reads besides the world.
pub struct LabelEnv<'a> {
    pub screen: (i32, i32),
    pub fonts: Option<&'a FontMeasure>,
    pub free: FreeScreen,
    /// The palette index of the bar's red (the nearest palette entry to
    /// (0x50, 0, 0));
    /// `None` until the host sets the palette (the plain box).
    pub bar_color: Option<u8>,
}

pub use d2_server::game::rows::{MonsterLabelRow, UniqueNameTables};

/// The rows by monster class id and unique-name string tables.
#[derive(Clone, Debug, Default)]
pub struct MonsterLabels {
    pub rows: Vec<MonsterLabelRow>,
    pub unique_names: UniqueNameTables,
}

/// The health value of a monster: 0 in mode 0 / 0xC,
/// else life · 128 / max life clamped to 2–128.
pub fn health_value(mode: u32, life: i32, max_life: i32) -> i32 {
    if mode == MODE_DEATH || mode == MODE_DEAD {
        return 0;
    }
    if max_life == 0 {
        return 0x80;
    }
    let v = (life << 7) / max_life;
    v.clamp(2, 0x80)
}

/// The champion name prefixes by umod id (the umod handler's table):
/// umod 0x10 "Champion" (`string.tbl` 3220), 0x24
/// "Ghostly", 0x25 "Fanatic", 0x26 "Possessed", 0x27 "Berserker"
/// (`patchstring` 11084-11087).
const CHAMPION_PREFIXES: [(u8, u16); 5] = [
    (0x10, 3220),
    (0x24, 11084),
    (0x25, 11085),
    (0x26, 11086),
    (0x27, 11087),
];

/// The format "%0 %1" (`patchstring` 11072) of a champion's name.
const STR_CHAMPION_FORMAT: u16 = 11072;

fn format_wide(fmt: &[u16], args: &[&[u16]]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] == u16::from(b'%') && i + 1 < fmt.len() {
            let next = fmt[i + 1];
            if let Some(idx) = next
                .checked_sub(0x30)
                .filter(|&d| (d as usize) < args.len())
            {
                out.extend_from_slice(args[idx as usize]);
            } else {
                out.extend([0x25, next]);
            }
            i += 2;
        } else {
            out.push(fmt[i]);
            i += 1;
        }
    }
    out
}

fn boss_unique_name_id(class: u32) -> Option<u16> {
    Some(match class {
        0x9C => 0xBCD,
        0xD3 | 0x2C4 => 0xBEE,
        0xF2 | 0x2C0 => 0xBF6,
        0x100 | 0x2C2 => 0x3F6,
        0xF3 | 0x14D | 0x2C1 => 0xBF4,
        0x220 | 0x2C5 => 0xBF5,
        0x2C3 => 0x2B92,
        _ => return None,
    })
}

fn champion_name(kind: &KindData, class_name: &[u16], strings: &dyn StringLookup) -> Vec<u16> {
    let KindData::Monster(m) = kind else {
        return class_name.to_vec();
    };
    let prefix = (m.flags & FLAG_CHAMPION != 0)
        .then(|| {
            m.umods
                .iter()
                .rev()
                .find_map(|u| CHAMPION_PREFIXES.iter().find(|(id, _)| id == u))
        })
        .flatten();
    let (Some((_, id)), Some(fmt)) = (prefix, strings.get_id(STR_CHAMPION_FORMAT)) else {
        return class_name.to_vec();
    };
    let Some(p) = strings.get_id(*id) else {
        return class_name.to_vec();
    };
    format_wide(fmt, &[p, class_name])
}

fn monster_display_name(
    unique_names: &UniqueNameTables,
    class: u32,
    kind: &KindData,
    class_name: &[u16],
    strings: &dyn StringLookup,
) -> Vec<u16> {
    let KindData::Monster(m) = kind else {
        return class_name.to_vec();
    };
    if m.flags & FLAG_UNIQUE != 0 {
        if m.flags & FLAG_SUPERUNIQUE != 0 {
            if let Some(&raw) = unique_names.superuniques.get(usize::from(m.hc_idx)) {
                let id = if raw == 0 { DESC_NONE } else { raw };
                if let Some(name) = strings.get_id(id) {
                    return name.to_vec();
                }
            }
            return class_name.to_vec();
        }
        if m.flags & FLAG_CHAMPION != 0 {
            return champion_name(kind, class_name, strings);
        }
        if m.umods.contains(&12) {
            if let Some(name) = strings.get_id(STR_UMOD_12_NAME) {
                return name.to_vec();
            }
        }
        if let Some(id) = boss_unique_name_id(class) {
            if let Some(name) = strings.get_id(id) {
                return name.to_vec();
            }
        }
        if !unique_names.prefixes.is_empty() && !unique_names.suffixes.is_empty() {
            let mut seed = d2_sim::rng::Seed::init_low(u32::from(m.name_seed));
            let pick = |table: &[u16], seed: &mut d2_sim::rng::Seed| -> &[u16] {
                let idx = seed.roll(table.len() as i32) as usize;
                let id = table.get(idx).copied().unwrap_or(0);
                if id == 0 {
                    &[]
                } else {
                    strings.get_id(id).unwrap_or(&[])
                }
            };
            // Variadic cdecl calls evaluate arguments right-to-left on x86.
            let suf = pick(&unique_names.suffixes, &mut seed);
            let pre = pick(&unique_names.prefixes, &mut seed);
            if seed.roll(100) < 50 && !unique_names.appellations.is_empty() {
                let app = pick(&unique_names.appellations, &mut seed);
                let suf2 = pick(&unique_names.suffixes, &mut seed);
                let pre2 = pick(&unique_names.prefixes, &mut seed);
                if let Some(fmt) = strings.get_id(STR_UNIQUE_THREE) {
                    return format_wide(fmt, &[pre2, suf2, app]);
                }
            }
            if let Some(fmt) = strings.get_id(STR_UNIQUE_TWO) {
                return format_wide(fmt, &[pre, suf]);
            }
        }
        return class_name.to_vec();
    }
    champion_name(kind, class_name, strings)
}

pub fn mod_line_color(flags: u8) -> u16 {
    if flags & FLAG_CHAMPION != 0 {
        3
    } else if flags & FLAG_UNIQUE != 0 {
        4
    } else {
        0
    }
}

/// A hireling's own name: the name id of its pet record (S→C 0x81
/// u32@0x10, low 16 bits; the hire list's name id), a string id. The class
/// `NameStr` of a hireling class names no one (a Rogue's resolves to the
/// "an evil force" placeholder). `None` for any other monster, or before
/// the 0x81 that carries the id.
fn hireling_name<'a>(
    world: &ClientWorld,
    key: UnitKey,
    strings: &'a dyn StringLookup,
) -> Option<&'a [u16]> {
    use crate::bridge::world::PET_HIRELING;
    use crate::ui::panels::npc_menu::{MERC_NAME_ALT_ID, STR_MERC_NAME_ALT};
    let r = world
        .pets
        .iter()
        .find(|r| r.pet == key.guid && r.pet_type == PET_HIRELING)?;
    let id = r.extra?[1] as u16;
    let id = if id == MERC_NAME_ALT_ID {
        STR_MERC_NAME_ALT
    } else {
        id
    };
    strings.get_id(id).filter(|s| !s.is_empty())
}

/// The label colour (module doc).
pub fn label_color(class: u32, flags: u8, dead: bool) -> u16 {
    let mut c = 0;
    if flags & FLAG_UNIQUE != 0 {
        c = 4;
    }
    if flags & FLAG_CHAMPION != 0 {
        c = 3;
    }
    if dead {
        c = 1;
    }
    if GOLD_CLASSES.contains(&class) {
        c = 4;
    }
    c
}

impl MonsterLabels {
    /// Whether the hovered `key`'s label stands over the unit itself (a town
    /// NPC's name) instead of at the top of the screen.
    pub fn over_unit(&self, world: &ClientWorld, key: UnitKey) -> bool {
        let class = world.units.get(&key).map(|u| u.class as usize);
        key.unit_type == MONSTER
            && class
                .and_then(|c| self.rows.get(c))
                .is_some_and(|row| row.interact)
    }

    /// The pop-up draws of the hovered unit `hover`: the NPC name, or the
    /// hostile monster's name with its health bar; nothing for other
    /// units.
    pub fn draw(
        &self,
        world: &ClientWorld,
        cam: &Camera,
        hover: Option<UnitKey>,
        strings: &dyn StringLookup,
        env: &LabelEnv<'_>,
    ) -> Vec<UiDraw> {
        let mut out: Vec<UiDraw> = Vec::new();
        let Some(key) = hover.filter(|k| k.unit_type == MONSTER) else {
            return out;
        };
        let Some(u) = world.units.get(&key) else {
            return out;
        };
        let Some(row) = self.rows.get(u.class as usize) else {
            return out;
        };
        if row.interact {
            let (Some(cell), Some(text)) = (u.position, strings.get_id(row.name_str)) else {
                return out;
            };
            let (x, y) = unit_feet(cam, key.unit_type, cell);
            let at = Point::new(x, y - i32::from(row.pix_height));
            hud_tips::push_popup(
                text.to_vec(),
                at,
                0,
                true,
                env.screen,
                env.fonts,
                &mut out as &mut dyn UiDrawSink,
            );
            return out;
        }
        if !(row.killable && row.name_str != 0) {
            return out;
        }
        let dead = u.mode == MODE_DEAD;
        if dead && crate::bridge::modes::in_town(world, key) {
            return out;
        }
        let name = match hireling_name(world, key, strings) {
            Some(own) => own.to_vec(),
            None => {
                let Some(class_name) = strings.get_id(row.name_str) else {
                    return out;
                };
                monster_display_name(&self.unique_names, u.class, &u.kind, class_name, strings)
            }
        };
        let name = &name;
        let space = strings
            .get_id(STR_SPACE)
            .map_or_else(|| vec![0x20], <[u16]>::to_vec);
        let mut text = Vec::new();
        text.extend_from_slice(&space);
        text.extend_from_slice(&space);
        text.extend_from_slice(name);
        text.extend_from_slice(&space);
        if dead {
            if let Some(c) = strings.get_id(STR_CORPSE) {
                text.extend_from_slice(c);
            }
            text.extend_from_slice(&space);
        }
        text.extend_from_slice(&space);
        let flags = match &u.kind {
            KindData::Monster(m) => m.flags,
            _ => 0,
        };
        let color = label_color(u.class, flags, dead);
        let Some((left, right)) = env.free.span(env.screen.0) else {
            return out;
        };
        let width = env
            .fonts
            .and_then(|f| f.width_a(hud_tips::TIP_FONT, &text))
            .unwrap_or(0);
        let x = ((left + right) >> 1) - (width >> 1);
        let value = health_value(u.mode, world.total(key, 6, 0), world.total(key, 7, 0));
        hud_tips::push_popup_bar(
            text,
            Point::new(x, LABEL_Y),
            color,
            false,
            env.screen,
            env.fonts,
            env.bar_color.map(|color| PopupBar { value, color }),
            &mut out as &mut dyn UiDrawSink,
        );
        if !dead {
            self.push_lines(world, key, row, flags, color, strings, env, &mut out);
        }
        out
    }

    /// The type and immunity lines (module doc).
    #[allow(clippy::too_many_arguments)]
    fn push_lines(
        &self,
        world: &ClientWorld,
        key: UnitKey,
        row: &MonsterLabelRow,
        flags: u8,
        color: u16,
        strings: &dyn StringLookup,
        env: &LabelEnv<'_>,
        out: &mut Vec<UiDraw>,
    ) {
        let Some(u) = world.units.get(&key) else {
            return;
        };
        let class = u.class;
        let s = |id: u16| strings.get_id(id).unwrap_or(&[]);
        let type_str = if row.demon {
            STR_DEMON
        } else if row.undead {
            STR_UNDEAD
        } else {
            0
        };
        let has_mod_line = flags & (FLAG_UNIQUE | FLAG_MINION) != 0;
        let mut first_line = Vec::new();
        let first_color;
        if has_mod_line {
            first_color = mod_line_color(flags);
            if flags & FLAG_MINION != 0 {
                if type_str != 0 {
                    first_line.extend_from_slice(s(type_str));
                    first_line.extend_from_slice(s(STR_SPACE));
                }
                first_line.extend_from_slice(s(STR_MINION));
            } else {
                let width_of =
                    |t: &[u16]| env.fonts.and_then(|f| f.width_a(LINE_FONT, t)).unwrap_or(0);
                let mut words = 0u32;
                let mut px_width = 0i32;
                if type_str != 0 {
                    let t = s(type_str);
                    first_line.extend_from_slice(t);
                    px_width = width_of(t);
                    words = 1;
                }
                if !NO_IMMUNITY_CLASSES.contains(&class) {
                    if let KindData::Monster(m) = &u.kind {
                        let sp = [0x20u16];
                        let sp_w = width_of(&sp);
                        for &umod in &m.umods {
                            let id = UMOD_STRINGS.get(usize::from(umod)).copied().unwrap_or(0);
                            if id == 0 {
                                continue;
                            }
                            if words > 0 && first_line.len() + 1 < MOD_LINE_MAX_CHARS {
                                first_line.push(0x20);
                                px_width += sp_w;
                            }
                            let word = s(id);
                            if first_line.len() + word.len() < MOD_LINE_MAX_CHARS {
                                first_line.extend_from_slice(word);
                                px_width += width_of(word);
                                words += 1;
                            }
                            if px_width > MOD_LINE_MAX_WIDTH {
                                break;
                            }
                        }
                    }
                }
            }
        } else {
            first_color = color;
            if type_str != 0 {
                first_line.extend_from_slice(s(type_str));
                first_line.extend_from_slice(s(STR_SPACE));
            }
            if row.desc_str != DESC_NONE {
                first_line.extend_from_slice(s(row.desc_str));
            }
        }
        let mut imm = Vec::new();
        if !NO_IMMUNITY_CLASSES.contains(&class) {
            for (stat, id, code) in IMMUNITIES {
                if world.total(key, stat, 0) < 100 {
                    continue;
                }
                if !imm.is_empty() {
                    imm.extend_from_slice(s(STR_SEPARATOR));
                    imm.extend_from_slice(s(STR_SPACE));
                }
                let text = s(id);
                if !text.is_empty() {
                    imm.extend_from_slice(s(STR_COLOR));
                    imm.push(u16::from(b'0' + code));
                    imm.extend_from_slice(text);
                }
            }
        }
        let height = env
            .fonts
            .and_then(|f| f.font_height(hud_tips::TIP_FONT))
            .unwrap_or(0);
        let y1 = height + LINE_Y;
        let y2 = if !first_line.is_empty() {
            y1 + height
        } else {
            y1
        };
        self.push_line(first_line, y1, first_color, env, out);
        self.push_line(imm, y2, 4, env, out);
    }

    /// With (6, y, colour): `text` centred on the free span.
    fn push_line(
        &self,
        text: Vec<u16>,
        y: i32,
        color: u16,
        env: &LabelEnv<'_>,
        out: &mut Vec<UiDraw>,
    ) {
        if text.is_empty() {
            return;
        }
        let Some((left, right)) = env.free.span(env.screen.0) else {
            return;
        };
        let width = env
            .fonts
            .and_then(|f| f.width_a(LINE_FONT, &text))
            .unwrap_or(0);
        let x = ((left + right) >> 1) - (width >> 1);
        out.push(UiDraw::Text(TextRequest {
            text,
            at: Point::new(x, y),
            style: TextStyle {
                font: LINE_FONT,
                color,
            },
            opts: TextOpts::centered(),
            clip: crate::ui::geom::screen_clip(env.screen),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_value_clamps_and_dead_is_zero() {
        assert_eq!(health_value(1, 0x8000, 0x8000), 128);
        assert_eq!(health_value(1, 0x4000, 0x8000), 64);
        // Under 3 -> 2; over 127 -> 128.
        assert_eq!(health_value(1, 0x100, 0x8000), 2);
        assert_eq!(health_value(1, 0x9000, 0x8000), 128);
        assert_eq!(health_value(0, 0x8000, 0x8000), 0);
        assert_eq!(health_value(0xC, 0x8000, 0x8000), 0);
        // No max life: full.
        assert_eq!(health_value(1, 5, 0), 128);
    }

    // (the immunity line colour)
    #[test]
    fn label_colour_order_unique_champion_dead_class() {
        assert_eq!(label_color(1, 0, false), 0);
        assert_eq!(label_color(1, FLAG_UNIQUE, false), 4);
        assert_eq!(label_color(1, FLAG_UNIQUE | FLAG_CHAMPION, false), 3);
        assert_eq!(label_color(1, FLAG_CHAMPION, true), 1);
        // The class list wins over all of them.
        assert_eq!(label_color(0xF3, 0, true), 4);
    }

    #[test]
    fn free_span_follows_the_open_panels() {
        let f = FreeScreen::default();
        assert_eq!(f.span(800), Some((0, 800)));
        assert_eq!(FreeScreen { left: true, ..f }.span(800), Some((400, 800)));
        assert_eq!(FreeScreen { right: true, ..f }.span(800), Some((0, 400)));
        assert_eq!(
            FreeScreen {
                left: true,
                right: true,
                ..f
            }
            .span(800),
            None
        );
        assert_eq!(FreeScreen { blocked: true, ..f }.span(800), None);
        // The 16:9 frame opens its panels at its edges, 320 columns each:
        // the label keeps the world beside and between them.
        assert_eq!(FreeScreen { left: true, ..f }.span(1068), Some((320, 1068)));
        assert_eq!(FreeScreen { right: true, ..f }.span(1068), Some((0, 748)));
        assert_eq!(
            FreeScreen { blocked: true, ..f }.span(1068),
            Some((320, 748))
        );
    }

    use crate::assets::path::MemorySource;
    use crate::bridge::world::{ClientUnit, MonsterData};
    use crate::rules::camera::{ClientPos, FrameSize, OpenMode};
    use crate::ui::draw::RectRequest;
    use crate::ui::font_info;

    struct Strs;
    impl StringLookup for Strs {
        fn get(&self, _: &str) -> Option<&[u16]> {
            None
        }
        fn get_id(&self, id: u16) -> Option<&[u16]> {
            // Leaked once per call: a test-only lookup of static text.
            let leak = |t: &str| -> &'static [u16] {
                Box::leak(t.encode_utf16().collect::<Vec<_>>().into_boxed_slice())
            };
            let t: &'static [u16] = match id {
                STR_DEMON => leak("Demon"),
                STR_UNDEAD => leak("Undead"),
                STR_MINION => leak("Minion"),
                STR_UNIQUE_TWO => leak("%0 %1"),
                STR_UNIQUE_THREE => leak("%0 %1 %2"),
                STR_UMOD_12_NAME => leak("The Cow King"),
                0xBCD => leak("Andariel"),
                0xC85 => leak("Extra Strong"),
                0xC86 => leak("Extra Fast"),
                0xC87 => leak("Cursed"),
                0xC88 => leak("Magic Resistant"),
                0xC89 => leak("Fire Enchanted"),
                0xC8B => leak("Lightning Enchanted"),
                0xC8F => leak("Stone Skin"),
                0xC90 => leak("Multiple Shots"),
                0xC92 => leak("Aura Enchanted"),
                4001 => leak("Bishibosh"),
                4010 => leak("Bile"),
                4011 => leak("Blood"),
                4020 => leak("Fist"),
                4021 => leak("Maw"),
                4030 => leak("the Grim"),
                STR_COLOR => leak("\u{ff}c"),
                STR_SEPARATOR => leak(","),
                0x2761 => leak("Immune to Fire"),
                0x2762 => leak("Immune to Cold"),
                STR_SPACE => Box::leak(vec![0x20u16].into_boxed_slice()),
                STR_CORPSE => Box::leak(
                    "Corpse"
                        .encode_utf16()
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                ),
                3411 => leak("Paige"),
                7 => Box::leak(
                    "Fallen"
                        .encode_utf16()
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                ),
                _ => return None,
            };
            Some(t)
        }
    }

    /// A `.tbl`: 256 records of width 6.
    fn font_tbl() -> Vec<u8> {
        let mut d = b"Woo!".to_vec();
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&0u16.to_le_bytes());
        d.extend_from_slice(&256u16.to_le_bytes());
        d.extend_from_slice(&[10, 0]);
        for i in 0..256u16 {
            d.extend_from_slice(&i.to_le_bytes());
            d.extend_from_slice(&[0, 6, 10, 0, 0, 0]);
            d.extend_from_slice(&i.to_le_bytes());
            d.extend_from_slice(&[0; 4]);
        }
        d
    }

    fn fonts() -> FontMeasure {
        let mut src = MemorySource::default();
        for id in crate::ui::original::CHARACTER_FONTS {
            src.insert(font_info(id).unwrap().tbl_path, font_tbl());
        }
        FontMeasure::load(&src, &crate::ui::original::CHARACTER_FONTS).unwrap()
    }

    const MON: UnitKey = UnitKey {
        unit_type: MONSTER,
        guid: 9,
    };

    /// A Fallen (class 3, `NameStr` 7) with `life` of 128 at mode `mode`.
    fn world(mode: u32, life: i32, flags: u8) -> ClientWorld {
        let mut w = ClientWorld::default();
        let mut u = ClientUnit::new(MON);
        u.class = 3;
        u.mode = mode;
        u.position = Some((1000, 1000));
        u.stats.insert(7, 0x8000);
        u.stats.insert(6, life << 8);
        u.kind = KindData::Monster(Box::new(MonsterData {
            flags,
            ..Default::default()
        }));
        w.units.insert(MON, u);
        w
    }

    fn labels() -> MonsterLabels {
        let row = |killable| MonsterLabelRow {
            name_str: 7,
            interact: false,
            killable,
            pix_height: 40,
            desc_str: DESC_NONE,
            demon: true,
            undead: false,
        };
        MonsterLabels {
            rows: vec![row(false), row(false), row(false), row(true)],
            unique_names: UniqueNameTables {
                superuniques: vec![4001],
                prefixes: vec![4010, 4011],
                suffixes: vec![4020, 4021],
                appellations: vec![4030],
            },
        }
    }

    fn draw(w: &ClientWorld, free: FreeScreen, fonts: &FontMeasure) -> Vec<UiDraw> {
        let cam = Camera::new(
            FrameSize::play(),
            OpenMode::NONE,
            ClientPos { x: 0, y: 0 },
            (0, 0),
        );
        let env = LabelEnv {
            screen: (800, 600),
            fonts: Some(fonts),
            free,
            bar_color: Some(109),
        };
        labels().draw(w, &cam, Some(MON), &Strs, &env)
    }

    fn rects(d: &[UiDraw]) -> Vec<RectRequest> {
        d.iter()
            .filter_map(|d| match d {
                UiDraw::Rect(r) => Some(*r),
                _ => None,
            })
            .collect()
    }

    fn texts(d: &[UiDraw]) -> Vec<TextRequest> {
        d.iter()
            .filter_map(|d| match d {
                UiDraw::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn text(d: &[UiDraw]) -> TextRequest {
        d.iter()
            .find_map(|d| match d {
                UiDraw::Text(t) => Some(t.clone()),
                _ => None,
            })
            .expect("a text draw")
    }

    // A hired Rogue is labelled with her own name, the name id of her pet
    // record's 0x81 values (a recorded hire: id 0x0D53), not the class
    // `NameStr`; another player's pet record with that GUID's class name
    // stays, and before the 0x81 the class name is shown.
    #[test]
    fn a_hireling_is_labelled_with_her_own_name() {
        use crate::bridge::world::{PetRecord, PET_HIRELING};
        let f = fonts();
        let mut w = world(1, 128, 0);
        let pet = |extra| PetRecord {
            class: 271,
            pet_type: PET_HIRELING,
            pet: MON.guid,
            owner: 1,
            f1c: 100,
            gone: false,
            extra,
        };
        w.pets.push(pet(None));
        let name = |w: &ClientWorld| {
            String::from_utf16_lossy(&text(&draw(w, FreeScreen::default(), &f)).text)
        };
        assert_eq!(name(&w), "  Fallen  ", "no 0x81 yet: the class name");
        w.pets[0] = pet(Some([0x51D9_3B08, 0x0D53, 0]));
        assert_eq!(name(&w), "  Paige  ");
        // A name id the strings do not hold falls back to the class name.
        w.pets[0] = pet(Some([0x51D9_3B08, 0x0D54, 0]));
        assert_eq!(name(&w), "  Fallen  ");
    }

    // (playtest B010)
    #[test]
    fn a_hovered_hostile_monster_gets_its_name_and_a_health_bar() {
        let f = fonts();
        // Half life: the left half of the box in the bar colour (mode 1),
        // the rest in the translucent black (mode 2).
        let d = draw(&world(1, 64, 0), FreeScreen::default(), &f);
        let r = rects(&d);
        assert_eq!(r.len(), 2, "{d:?}");
        let width = r[1].x1 - r[0].x0;
        assert_eq!((r[0].color, r[0].mode), (109, 1));
        assert_eq!(r[0].x1 - r[0].x0, (64 * width) >> 7);
        assert_eq!((r[1].color, r[1].mode, r[1].x0), (0, 2, r[0].x1));
        // The name between spaces: "  Fallen  ", colour 0.
        let t = text(&d);
        assert_eq!(String::from_utf16_lossy(&t.text), "  Fallen  ");
        assert_eq!(t.style.color, 0);
        // The text is centred on the screen (span [0, 800]); the box is
        // the text's width + 8 from the text's left: 4 px right of centre.
        assert_eq!((r[0].x0 + r[1].x1) / 2, 400 + 4);
        assert_eq!(r[0].y0.max(r[0].y1), 0x20 + 2);
    }

    #[test]
    fn full_life_fills_the_box_and_a_champion_is_blue() {
        let f = fonts();
        let d = draw(
            &world(1, 128, FLAG_CHAMPION | FLAG_UNIQUE),
            FreeScreen::default(),
            &f,
        );
        let r = rects(&d);
        assert_eq!(r.len(), 1, "the whole box is the bar: {r:?}");
        assert_eq!((r[0].color, r[0].mode), (109, 1));
        assert_eq!(text(&d).style.color, 3);
    }

    // (a corpse has no bar, reads Corpse and is red.)
    #[test]
    fn a_corpse_is_red_with_the_plain_box() {
        let f = fonts();
        let d = draw(&world(0xC, 0, 0), FreeScreen::default(), &f);
        let r = rects(&d);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].color, r[0].mode), (0, 2));
        let t = text(&d);
        assert_eq!(String::from_utf16_lossy(&t.text), "  Fallen Corpse  ");
        assert_eq!(t.style.color, 1);
    }

    #[test]
    fn an_open_panel_moves_or_removes_the_label() {
        let f = fonts();
        let w = world(1, 128, 0);
        let both = FreeScreen {
            left: true,
            right: true,
            ..FreeScreen::default()
        };
        assert!(draw(&w, both, &f).is_empty());
        let blocked = FreeScreen {
            blocked: true,
            ..FreeScreen::default()
        };
        assert!(draw(&w, blocked, &f).is_empty());
        // A left panel: the span is [400, 800], the box centres on 600.
        let left = FreeScreen {
            left: true,
            ..FreeScreen::default()
        };
        let r = rects(&draw(&w, left, &f));
        assert_eq!((r[0].x0 + r[r.len() - 1].x1) / 2, 600 + 4);
    }

    #[test]
    fn a_class_that_is_not_killable_has_no_label() {
        let f = fonts();
        let mut w = world(1, 128, 0);
        w.units.get_mut(&MON).unwrap().class = 0;
        assert!(draw(&w, FreeScreen::default(), &f).is_empty());
    }

    // (draws-fx-frozen-armor-flight t302: "Demon " in font 6 at y 49)
    #[test]
    fn a_demon_gets_its_type_line_under_the_name() {
        let f = fonts();
        let d = draw(&world(1, 128, 0), FreeScreen::default(), &f);
        let t = texts(&d);
        assert_eq!(t.len(), 2, "{d:?}");
        assert_eq!(String::from_utf16_lossy(&t[1].text), "Demon ");
        assert_eq!((t[1].style.font, t[1].style.color), (LINE_FONT, 0));
        // y = font-1 height 10 + 0x27; x = 400 - (6 * 6 >> 1).
        assert_eq!(t[1].at, Point::new(400 - 18, 49));
        assert_eq!(t[1].opts, TextOpts::centered());
        // A left panel centres it on 600.
        let left = FreeScreen {
            left: true,
            ..FreeScreen::default()
        };
        assert_eq!(texts(&draw(&world(1, 128, 0), left, &f))[1].at.x, 600 - 18);
    }

    #[test]
    fn immunities_follow_the_type_line_in_their_colours() {
        let f = fonts();
        let mut w = world(1, 128, 0);
        let u = w.units.get_mut(&MON).unwrap();
        u.stats.insert(39, 100);
        u.stats.insert(43, 150);
        u.stats.insert(41, 99);
        let t = texts(&draw(&w, FreeScreen::default(), &f));
        assert_eq!(t.len(), 3);
        assert_eq!(
            String::from_utf16_lossy(&t[2].text),
            "\u{ff}c1Immune to Fire, \u{ff}c3Immune to Cold"
        );
        assert_eq!((t[2].style.font, t[2].style.color, t[2].at.y), (6, 4, 59));
        // A champion gets its modifier line at y1 in blue, immunities one line down.
        let u = w.units.get_mut(&MON).unwrap();
        u.kind = KindData::Monster(Box::new(MonsterData {
            flags: FLAG_CHAMPION | FLAG_UNIQUE,
            ..Default::default()
        }));
        let t = texts(&draw(&w, FreeScreen::default(), &f));
        assert_eq!(t.len(), 3);
        assert_eq!(String::from_utf16_lossy(&t[1].text), "Demon");
        assert_eq!((t[1].style.color, t[1].at.y), (3, 49));
        assert_eq!(t[2].at.y, 59);
    }

    #[test]
    fn a_corpse_or_a_plain_monster_has_no_second_line() {
        let f = fonts();
        assert_eq!(
            texts(&draw(&world(0xC, 0, 0), FreeScreen::default(), &f)).len(),
            1
        );
        let mut l = labels();
        l.rows[3].demon = false;
        let cam = Camera::new(
            FrameSize::play(),
            OpenMode::NONE,
            ClientPos { x: 0, y: 0 },
            (0, 0),
        );
        let env = LabelEnv {
            screen: (800, 600),
            fonts: Some(&f),
            free: FreeScreen::default(),
            bar_color: None,
        };
        let d = l.draw(&world(1, 128, 0), &cam, Some(MON), &Strs, &env);
        assert_eq!(texts(&d).len(), 1);
    }

    #[test]
    fn a_champion_name_has_its_umod_prefix() {
        struct S;
        impl StringLookup for S {
            fn get(&self, _: &str) -> Option<&[u16]> {
                None
            }
            fn get_id(&self, id: u16) -> Option<&[u16]> {
                let leak = |t: &str| -> &'static [u16] {
                    Box::leak(t.encode_utf16().collect::<Vec<_>>().into_boxed_slice())
                };
                Some(match id {
                    11072 => leak("%0 %1"),
                    3220 => leak("Champion"),
                    11084 => leak("Ghostly"),
                    _ => return None,
                })
            }
        }
        let name: Vec<u16> = "Fallen".encode_utf16().collect();
        let kind = |flags: u8, umods: [u8; 9]| {
            KindData::Monster(Box::new(MonsterData {
                flags,
                umods,
                ..Default::default()
            }))
        };
        let text = |k: &KindData| String::from_utf16_lossy(&champion_name(k, &name, &S));
        let mut m = [0u8; 9];
        m[0] = 16;
        assert_eq!(text(&kind(FLAG_CHAMPION, m)), "Champion Fallen");
        m[1] = 0x24;
        assert_eq!(text(&kind(FLAG_CHAMPION, m)), "Ghostly Fallen");
        // Not a champion, or no prefixed umod: the class name.
        assert_eq!(text(&kind(0, m)), "Fallen");
        assert_eq!(
            text(&kind(FLAG_CHAMPION, [5, 0, 0, 0, 0, 0, 0, 0, 0])),
            "Fallen"
        );
    }

    #[test]
    fn superunique_name_and_modifier_line_draw_above_immunities() {
        let f = fonts();
        let mut w = world(1, 128, FLAG_SUPERUNIQUE | FLAG_UNIQUE);
        let u = w.units.get_mut(&MON).unwrap();
        u.stats.insert(39, 100);
        u.kind = KindData::Monster(Box::new(MonsterData {
            flags: FLAG_SUPERUNIQUE | FLAG_UNIQUE,
            hc_idx: 0,
            umods: [6, 9, 30, 0, 0, 0, 0, 0, 0],
            ..Default::default()
        }));
        let t = texts(&draw(&w, FreeScreen::default(), &f));
        assert_eq!(t.len(), 3);
        assert_eq!(String::from_utf16_lossy(&t[0].text), "  Bishibosh  ");
        assert_eq!(t[0].style.color, 4);
        assert_eq!(
            String::from_utf16_lossy(&t[1].text),
            "Demon Extra Fast Fire Enchanted Aura Enchanted"
        );
        assert_eq!((t[1].style.font, t[1].style.color, t[1].at.y), (6, 4, 49));
        assert_eq!(
            String::from_utf16_lossy(&t[2].text),
            "\u{ff}c1Immune to Fire"
        );
        assert_eq!((t[2].style.font, t[2].style.color, t[2].at.y), (6, 4, 59));
    }

    #[test]
    fn random_unique_name_and_boss_overrides_resolve_from_tables() {
        let l = labels();
        let class_name: Vec<u16> = "Fallen".encode_utf16().collect();
        let mut seen_two = false;
        let mut seen_three = false;
        for seed in 0u16..32 {
            let kind = KindData::Monster(Box::new(MonsterData {
                flags: FLAG_UNIQUE,
                name_seed: seed,
                ..Default::default()
            }));
            let got = String::from_utf16_lossy(&monster_display_name(
                &l.unique_names,
                3,
                &kind,
                &class_name,
                &Strs,
            ));
            let parts: Vec<&str> = got.split(' ').collect();
            assert!(matches!(parts[0], "Bile" | "Blood"), "seed {seed}: {got}");
            assert!(matches!(parts[1], "Fist" | "Maw"), "seed {seed}: {got}");
            if parts.len() == 2 {
                seen_two = true;
            } else {
                assert_eq!(&parts[2..], &["the", "Grim"]);
                seen_three = true;
            }
        }
        assert!(seen_two && seen_three);

        // Fixed boss override (0x9C Andariel) and umod 12 override.
        let boss = KindData::Monster(Box::new(MonsterData {
            flags: FLAG_UNIQUE,
            ..Default::default()
        }));
        assert_eq!(
            String::from_utf16_lossy(&monster_display_name(
                &l.unique_names,
                0x9C,
                &boss,
                &class_name,
                &Strs,
            )),
            "Andariel"
        );
        let u12 = KindData::Monster(Box::new(MonsterData {
            flags: FLAG_UNIQUE,
            umods: [12, 0, 0, 0, 0, 0, 0, 0, 0],
            ..Default::default()
        }));
        assert_eq!(
            String::from_utf16_lossy(&monster_display_name(
                &l.unique_names,
                3,
                &u12,
                &class_name,
                &Strs,
            )),
            "The Cow King"
        );
    }

    #[test]
    fn minion_line_and_modifier_width_cap() {
        let f = fonts();
        // Demon minion gets "Demon Minion" in white at y = 49.
        let w = world(1, 128, FLAG_MINION);
        let t = texts(&draw(&w, FreeScreen::default(), &f));
        assert_eq!(t.len(), 2);
        assert_eq!(String::from_utf16_lossy(&t[1].text), "Demon Minion");
        assert_eq!((t[1].style.font, t[1].style.color, t[1].at.y), (6, 0, 49));

        // 8 long modifiers exceed 0x1E0 (480px) at 6px/glyph -> loop stops early.
        let mut w = world(1, 128, FLAG_UNIQUE);
        w.units.get_mut(&MON).unwrap().kind = KindData::Monster(Box::new(MonsterData {
            flags: FLAG_UNIQUE,
            umods: [17, 8, 9, 29, 30, 5, 6, 28, 7],
            ..Default::default()
        }));
        let t = texts(&draw(&w, FreeScreen::default(), &f));
        let line = String::from_utf16_lossy(&t[1].text);
        assert!(line.starts_with("Demon Lightning Enchanted Magic Resistant Fire Enchanted"));
        assert!(!line.contains("Cursed"), "should stop past 480px: {line}");
    }
}
