use std::cell::Cell;

use super::merc_portrait::{self, Give};
use super::{character_defense, FontMeasure, SharedRef};
use crate::bridge::items::{self, mode, ItemView};
use crate::bridge::world::{ClientWorld, UnitKey};
use crate::ui::draw::{
    CelCall, CelLook, ImageRef, ImageRequest, RectRequest, TextRequest, TextStyle, UiDraw,
    UiDrawSink,
};
use crate::ui::geom::{Point, Rect, FRAME};
use crate::ui::inv_grid::EquipBox;
use crate::ui::layout::Screen;
use crate::ui::panel::{
    ClientIntent, Panel, PanelId, StringLookup, UiCtx, UiEvent, UiResponse, WidgetId,
};
use crate::ui::panels::inv_items::InvLayout;
use crate::ui::panels::npc_menu::{MERC_NAME_ALT_ID, STR_MERC_NAME_ALT};
use crate::ui::panels::{cel, PanelOutput};
use crate::ui::states::id;
use crate::ui::text::TextOpts;
use crate::ui::ui_ids::UiElement;
use crate::ui::PointerButton;

pub(super) const NPC_INV_FILE: &str = "panel\\npcinv";
const CLOSE_FILE: &str = "panel\\buysellbtn";

pub(super) fn merc_files() -> [String; 4] {
    [
        NPC_INV_FILE.to_string(),
        "panel\\inv_armor".to_string(),
        "panel\\inv_helm_glove".to_string(),
        "panel\\inv_weapons".to_string(),
    ]
}
const FONT_STAT: u16 = 0;
const FONT_LABEL: u16 = 6;
const MERC_INV_REC: usize = 0x0D;
const SLOTS: [u8; 4] = [1, 3, 4, 5];

struct StatLabel {
    x: i32,
    center_right: i32,
    y: i32,
    str_id: u16,
}

const STAT_LABELS: [StatLabel; 12] = [
    StatLabel {
        x: 0x0F,
        center_right: 0,
        y: 0xEC,
        str_id: 0xFDA,
    },
    StatLabel {
        x: 0x91,
        center_right: 0,
        y: 0xEC,
        str_id: 0xFD9,
    },
    StatLabel {
        x: 0xC8,
        center_right: 0,
        y: 0xEC,
        str_id: 0xFDB,
    },
    StatLabel {
        x: 0x0F,
        center_right: 0,
        y: 0x119,
        str_id: 0xFDC,
    },
    StatLabel {
        x: 0x0F,
        center_right: 0,
        y: 0x131,
        str_id: 0xFDE,
    },
    StatLabel {
        x: 0x0F,
        center_right: 0,
        y: 0x149,
        str_id: 0xFDD,
    },
    StatLabel {
        x: 0x0F,
        center_right: 0,
        y: 0x161,
        str_id: 0xFE0,
    },
    StatLabel {
        x: 0xB4,
        center_right: 0xF5,
        y: 0x119,
        str_id: 0xFE7,
    },
    StatLabel {
        x: 0xB4,
        center_right: 0xF5,
        y: 0x131,
        str_id: 0xFE8,
    },
    StatLabel {
        x: 0xB4,
        center_right: 0xF5,
        y: 0x149,
        str_id: 0xFE9,
    },
    StatLabel {
        x: 0xB4,
        center_right: 0xF5,
        y: 0x161,
        str_id: 0xFEA,
    },
    StatLabel {
        x: 0xB4,
        center_right: 0,
        y: 0xD6,
        str_id: 0xFE4,
    },
];

struct StatRow {
    left_x: i32,
    right_x: i32,
    y: i32,
    max_w: i32,
    stat: u16,
}

const STAT_ROWS: [StatRow; 12] = [
    StatRow {
        left_x: 0,
        right_x: 0x78,
        y: 0xFE,
        max_w: 0,
        stat: 13,
    },
    StatRow {
        left_x: 0,
        right_x: 0xAF,
        y: 0xFE,
        max_w: 0,
        stat: 12,
    },
    StatRow {
        left_x: 0,
        right_x: 0x131,
        y: 0xFE,
        max_w: 0,
        stat: 30,
    },
    StatRow {
        left_x: 0,
        right_x: 0x9A,
        y: 0x11A,
        max_w: 0x30,
        stat: 0,
    },
    StatRow {
        left_x: 0,
        right_x: 0x9A,
        y: 0x132,
        max_w: 0x30,
        stat: 2,
    },
    StatRow {
        left_x: 0,
        right_x: 0x9A,
        y: 0x14A,
        max_w: 0x30,
        stat: 21,
    },
    StatRow {
        left_x: 0,
        right_x: 0x9A,
        y: 0x162,
        max_w: 0x30,
        stat: 31,
    },
    StatRow {
        left_x: 0,
        right_x: 0x135,
        y: 0x11A,
        max_w: 0x30,
        stat: 39,
    },
    StatRow {
        left_x: 0,
        right_x: 0x135,
        y: 0x132,
        max_w: 0x30,
        stat: 43,
    },
    StatRow {
        left_x: 0,
        right_x: 0x135,
        y: 0x14A,
        max_w: 0x30,
        stat: 41,
    },
    StatRow {
        left_x: 0,
        right_x: 0x135,
        y: 0x162,
        max_w: 0x30,
        stat: 45,
    },
    StatRow {
        left_x: 0xD2,
        right_x: 0x131,
        y: 0xD7,
        max_w: 0,
        stat: 6,
    },
];

fn merc_record(s: &Screen) -> usize {
    if s.res2() {
        MERC_INV_REC + 16
    } else {
        MERC_INV_REC
    }
}

const fn eq_box(left: i32, top: i32, w: i32, h: i32) -> EquipBox {
    EquipBox {
        left,
        right: left + w,
        top,
        bottom: top + h,
        w,
        h,
    }
}

fn fallback_slots(s: &Screen) -> [EquipBox; 11] {
    let mut e = [eq_box(0, 0, 0, 0); 11];
    let (dx, dy) = (s.sx(), -s.sy() + s.panel_dy());
    e[1] = eq_box(132 + dx, 6 + dy, 56, 56);
    e[3] = eq_box(132 + dx, 76 + dy, 56, 84);
    e[4] = eq_box(17 + dx, 47 + dy, 56, 113);
    e[5] = eq_box(247 + dx, 47 + dy, 56, 113);
    e
}

fn equip_slots(sh: &super::Shared) -> [EquipBox; 11] {
    let s = sh.config.screen;
    sh.items
        .layouts
        .as_ref()
        .and_then(|l: &Vec<InvLayout>| l.get(merc_record(&s)))
        .filter(|l| l.equip[1].w > 0 || l.equip[3].w > 0 || l.equip[4].w > 0)
        .map_or_else(|| fallback_slots(&s), |l| l.equip)
}

fn slot_rect(b: EquipBox) -> Rect {
    Rect::new(b.left, b.top, b.w.max(0) as u16, b.h.max(0) as u16)
}

fn close_rect(s: &Screen) -> Rect {
    Rect::new(
        s.sx() + 0x110,
        s.h + s.sy() - 0x5F + s.panel_dy(),
        0x20,
        0x20,
    )
}

fn merc_items(world: &ClientWorld, merc: UnitKey) -> Vec<ItemView> {
    items::items(world)
        .into_iter()
        .filter(|i| i.mode == mode::BODY && i.owner == Some(merc))
        .collect()
}

fn format_commas(n: i32) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    for (i, ch) in s.chars().enumerate() {
        let rem = s.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn draw_text(text: Vec<u16>, x: i32, y: i32, font: u16, color: u16, out: &mut dyn UiDrawSink) {
    out.push(UiDraw::Text(TextRequest {
        text,
        at: Point::new(x, y),
        style: TextStyle { font, color },
        opts: TextOpts::default(),
        clip: FRAME,
    }));
}

fn text_width(fonts: Option<&FontMeasure>, font: u16, s: &[u16]) -> i32 {
    fonts
        .and_then(|f| f.width_a(font, s))
        .unwrap_or(s.len() as i32 * 6)
}

fn draw_centered(
    text: Vec<u16>,
    span: (i32, i32),
    y: i32,
    font: u16,
    color: u16,
    fonts: Option<&FontMeasure>,
    out: &mut dyn UiDrawSink,
) {
    let w = text_width(fonts, font, &text);
    let x = span.0 + ((span.1 - span.0 - w) / 2).max(0);
    draw_text(text, x, y, font, color, out);
}

fn merc_name(world: &ClientWorld, key: UnitKey, strings: &dyn StringLookup) -> Option<Vec<u16>> {
    let raw = world
        .pets
        .iter()
        .find(|r| r.pet == key.guid)
        .and_then(|r| r.extra)
        .map_or(0, |e| e[1] as u16);
    if raw == 0 {
        return None;
    }
    let id = if raw == MERC_NAME_ALT_ID {
        STR_MERC_NAME_ALT
    } else {
        raw
    };
    strings.get_id(id).map(<[u16]>::to_vec)
}

fn merc_damage(world: &ClientWorld, key: UnitKey, class: u32) -> (i32, i32, u16) {
    let t = |s: u16| world.total(key, s, 0);
    let mut dmg_pct = t(25);
    let min_pct = t(18);
    let max_pct = t(17);
    let mut color = if min_pct + dmg_pct > 0 {
        3
    } else if min_pct + dmg_pct < 0 {
        1
    } else {
        0
    };
    let min_base = t(21);
    let max_base = t(22);
    if class == 0x10F {
        dmg_pct += t(2);
    } else {
        dmg_pct += t(0);
    }
    let dmg_pct = dmg_pct.max(-90);
    let mut min = (min_pct + dmg_pct + 100) * min_base / 100;
    let mut max = (max_pct + dmg_pct + 100) * max_base / 100;
    for (s_min, s_max, c) in [(48u16, 49u16, 1u16), (50, 51, 9), (52, 53, 3), (54, 55, 3)] {
        let lo = t(s_min);
        let hi = t(s_max);
        if lo != 0 || hi != 0 {
            color = c;
            min += lo;
            max += hi;
        }
    }
    let p_min = t(57);
    let p_max = t(58);
    if p_min != 0 || p_max != 0 {
        let count = t(326).max(1);
        let len = t(59) / count;
        min += (len * p_min) >> 8;
        max += (len * p_max) >> 8;
        color = 2;
    }
    (min, max, color)
}

fn resist_penalty(sh: &super::Shared, world: &ClientWorld) -> i32 {
    if world.expansion != 0 {
        sh.resist_penalties
            .as_ref()
            .and_then(|p| p.get(usize::from(world.difficulty)).copied())
            .unwrap_or(0)
    } else {
        match world.difficulty {
            1 => -20,
            2 => -50,
            _ => 0,
        }
    }
}

fn draw_stats(
    sh: &super::Shared,
    world: &ClientWorld,
    key: UnitKey,
    class: u32,
    strings: &dyn StringLookup,
    out: &mut dyn UiDrawSink,
) {
    let s = sh.config.screen;
    let fonts = sh.fonts.as_ref();
    let dy = -s.sy() + s.panel_dy();
    if let Some(mut name) = merc_name(world, key, strings) {
        while !name.is_empty() && text_width(fonts, FONT_LABEL, &name) > 0xA0 {
            name.pop();
        }
        draw_text(name, s.sx() + 0x0F, 0xD6 + dy, FONT_LABEL, 0, out);
    }
    for lbl in &STAT_LABELS {
        let Some(raw) = strings.get_id(lbl.str_id) else {
            continue;
        };
        let x = lbl.x + s.sx();
        let y = lbl.y + dy;
        let cr = if lbl.center_right > 0 {
            lbl.center_right + s.sx()
        } else {
            0
        };
        if let Some(pos) = raw.iter().position(|&u| u == u16::from(b'\n')) {
            let a = raw[..pos].to_vec();
            let b = raw[pos + 1..].to_vec();
            if cr > 0 {
                draw_centered(a, (x, cr), y - 4, FONT_LABEL, 0, fonts, out);
                draw_centered(b, (x, cr), y + 4, FONT_LABEL, 0, fonts, out);
            } else {
                draw_text(a, x, y - 4, FONT_LABEL, 0, out);
                draw_text(b, x, y + 4, FONT_LABEL, 0, out);
            }
        } else if cr > 0 {
            draw_centered(raw.to_vec(), (x, cr), y, FONT_LABEL, 0, fonts, out);
        } else {
            draw_text(raw.to_vec(), x, y, FONT_LABEL, 0, out);
        }
    }
    for row in &STAT_ROWS {
        let val = world.total(key, row.stat, 0);
        let base = world.base(key, row.stat, 0);
        let mut color: u16 = if val > base {
            3
        } else if val < base {
            1
        } else {
            0
        };
        let text_str = match row.stat {
            6 => {
                let max_hp = (world.total(key, 7, 0) >> 8).max(0);
                let pct = merc_portrait::life_percent(world, key) as i32;
                let hp = if pct > 0 {
                    pct * max_hp / 100
                } else {
                    (world.total(key, 6, 0) >> 8).max(0)
                };
                if (world.base(key, 7, 0) >> 8) < max_hp {
                    color = 3;
                }
                format!("{hp} / {max_hp}")
            }
            21 => {
                let (lo, hi, c) = merc_damage(world, key, class);
                color = c;
                format!("{lo}-{hi}")
            }
            31 => format_commas(character_defense(world, key)),
            39 | 41 | 43 | 45 => {
                let max_stat = match row.stat {
                    39 => 40,
                    41 => 42,
                    43 => 44,
                    _ => 46,
                };
                let cap = (world.total(key, max_stat, 0) + 75).min(95);
                let v = (val + resist_penalty(sh, world)).clamp(-100, cap);
                if v >= cap {
                    color = 4;
                } else if v < 0 {
                    color = 1;
                }
                format_commas(v)
            }
            _ => format_commas(val),
        };
        let u16s: Vec<u16> = text_str.encode_utf16().collect();
        let mut font = FONT_STAT;
        let mut y = row.y + dy - 2;
        if row.max_w > 0 && text_width(fonts, font, &u16s) > row.max_w {
            font = FONT_LABEL;
            y += 1;
        }
        let lx = row.left_x + s.sx();
        let rx = row.right_x + s.sx();
        if row.left_x == 0 {
            let w = text_width(fonts, font, &u16s);
            draw_text(u16s, rx - w, y, font, color, out);
        } else if row.right_x == 0 {
            draw_text(u16s, lx, y, font, color, out);
        } else {
            draw_centered(u16s, (lx, rx), y, font, color, fonts, out);
        }
    }
}

pub(super) fn draw_hover_tip(sh: &super::Shared, ctx: &UiCtx, out: &mut dyn UiDrawSink) {
    if !sh.states.is_open(id::MERC_INV) || items::cursor_item(ctx.world).is_some() {
        return;
    }
    let Some((merc_key, _)) = merc_portrait::local_hireling(ctx.world) else {
        return;
    };
    let Some(tips) = sh.items.tips.as_ref() else {
        return;
    };
    let slots = equip_slots(sh);
    let Some(&loc) = SLOTS
        .iter()
        .find(|&&l| slot_rect(slots[usize::from(l)]).contains(sh.mouse))
    else {
        return;
    };
    let worn = merc_items(ctx.world, merc_key);
    let Some(it) = worn.iter().find(|i| i.body == loc) else {
        return;
    };
    let Some(bits) = crate::ui::item_tip_world::model_bits(tips, ctx.world, it.key) else {
        return;
    };
    let me = crate::ui::item_tip_world::WorldUnit::local(ctx.world)
        .map(|u| u.with_skills(sh.char_tables.desc.skills.as_deref()));
    let merc = crate::ui::item_tip_world::WorldUnit {
        world: ctx.world,
        key: merc_key,
        skills: sh.char_tables.desc.skills.as_deref(),
    };
    let mut tc = crate::ui::item_tip_world::hover_ctx(tips, ctx.world, me.as_ref(), it);
    tc.unit = Some(&merc);
    let lines = tips.tip_lines_of(&bits, &tc);
    if !lines.is_empty() {
        let s = sh.config.screen;
        let b = slots[usize::from(loc)];
        let anchor = crate::ui::item_tip::TipAnchor {
            x: b.left + b.w / 2,
            top: b.top,
            bottom: b.top + b.h,
        };
        crate::ui::item_tip::draw_tip_at(&lines, anchor, (s.w, s.h), sh.fonts.as_ref(), out);
    }
}

pub(super) struct MercInvUi {
    pub(super) sh: SharedRef,
    pub(super) close_down: Cell<bool>,
}

impl Panel for MercInvUi {
    fn id(&self) -> PanelId {
        PanelId(u16::from(id::MERC_INV))
    }

    fn rect(&self) -> Rect {
        self.sh.borrow().config.screen.left_side_rect()
    }

    fn ui_elements(&self, ctx: &UiCtx) -> Vec<UiElement> {
        let sh = self.sh.borrow();
        if merc_portrait::local_hireling(ctx.world).is_none() {
            return Vec::new();
        }
        let s = sh.config.screen;
        let slots = equip_slots(&sh);
        let mut out = vec![UiElement::new("merc_inv.close", close_rect(&s))];
        for &loc in &SLOTS {
            let r = slot_rect(slots[usize::from(loc)]);
            if r.w > 0 && r.h > 0 {
                out.push(UiElement::new(format!("merc_inv.slot({loc})"), r));
            }
        }
        out
    }

    fn draw(&self, ctx: &UiCtx, out: &mut dyn UiDrawSink) {
        let sh = self.sh.borrow();
        if ctx.world.expansion == 0 {
            return;
        }
        let Some((merc_key, class)) = merc_portrait::local_hireling(ctx.world) else {
            return;
        };
        let s = sh.config.screen;
        let files = &sh.tables.files;
        if let Some(bg) = files.id(NPC_INV_FILE) {
            for (frame, (x, y)) in s.quads(s.left_x0()).into_iter().enumerate() {
                out.push(cel(bg, frame as u32, x, y + s.panel_dy()));
            }
        }
        if let Some(btn) = files.id(CLOSE_FILE) {
            let frame = if self.close_down.get() { 11 } else { 10 };
            out.push(cel(
                btn,
                frame,
                s.sx() + 0x110,
                s.h + s.sy() - 0x3F + s.panel_dy(),
            ));
        }
        draw_stats(&sh, ctx.world, merc_key, class, ctx.strings, out);

        let slots = equip_slots(&sh);
        let worn = merc_items(ctx.world, merc_key);
        let has = |loc: u8| worn.iter().any(|i| i.body == loc);
        let empty_art: [(u8, &str, u32, i32, i32); 4] = [
            (3, "panel\\inv_armor", 0, 2, -2),
            (1, "panel\\inv_helm_glove", 1, 0, -1),
            (5, "panel\\inv_weapons", 0, 0, -2),
            (4, "panel\\inv_weapons", 0, 0, -2),
        ];
        for (loc, name, frame, dx, dy) in empty_art {
            if has(loc) {
                continue;
            }
            let b = slots[usize::from(loc)];
            if b.w > 0 && b.h > 0 {
                if let Some(f) = files.id(name) {
                    out.push(cel(f, frame, b.left + dx, b.top + b.h + dy));
                }
            }
        }
        for it in &worn {
            if !SLOTS.contains(&it.body) {
                continue;
            }
            let b = slots[usize::from(it.body)];
            if b.w <= 0 || b.h <= 0 {
                continue;
            }
            if let Some(a) = sh.items.art(files, it, (29, 29)) {
                let x = b.left + (b.w - a.w * 29) / 2;
                let y = b.top + (b.h - a.h * 29) / 2 + a.h * 29;
                out.push(UiDraw::Image(ImageRequest {
                    image: ImageRef {
                        file: a.file,
                        frame: 0,
                    },
                    at: Point::new(x, y),
                    clip: FRAME,
                    look: CelLook::PLAIN,
                    call: CelCall::Draw,
                }));
            }
        }
        if items::cursor_item(ctx.world).is_some() {
            if let Some(&loc) = SLOTS
                .iter()
                .find(|&&l| slot_rect(slots[usize::from(l)]).contains(sh.mouse))
            {
                let b = slots[usize::from(loc)];
                let ok = matches!(
                    merc_portrait::give_check(
                        ctx.world,
                        sh.items.tips.as_ref(),
                        sh.items.inv_tables.as_deref(),
                    ),
                    Some(Give::Equip)
                );
                out.push(UiDraw::Rect(RectRequest {
                    x0: b.left,
                    y0: b.top,
                    x1: b.left + b.w,
                    y1: b.top + b.h,
                    color: if ok { 0x62 } else { 0x0A },
                    mode: 1,
                }));
            }
        }
        if close_rect(&s).contains(sh.mouse) {
            if let Some(t) = ctx.strings.get_id(super::cube_ui::STR_CLOSE) {
                let at = Point::new(s.sx() + 0x120, s.h + s.sy() - 0x65 + s.panel_dy());
                super::hud_tips::push_popup(
                    t.to_vec(),
                    at,
                    0,
                    true,
                    (s.w, s.h),
                    sh.fonts.as_ref(),
                    out,
                );
            }
        }
    }

    fn hit(&self, _p: Point) -> Option<WidgetId> {
        None
    }

    fn event(&mut self, e: UiEvent, ctx: &UiCtx) -> UiResponse {
        let mut sh = self.sh.borrow_mut();
        let s = sh.config.screen;
        let panel_rect = s.left_side_rect();
        match e {
            UiEvent::CursorMoved(at) => {
                if self.close_down.get() && !close_rect(&s).contains(at) {
                    self.close_down.set(false);
                }
                UiResponse::Ignored
            }
            UiEvent::Press {
                button: PointerButton::Left,
                at,
            } if panel_rect.contains(at) => {
                if close_rect(&s).contains(at) {
                    self.close_down.set(true);
                    sh.outputs.push(PanelOutput::Sound(super::CLICK_SOUND_ID));
                }
                UiResponse::Consumed
            }
            UiEvent::Release {
                button: PointerButton::Left,
                at,
            } if panel_rect.contains(at) => {
                let was_close = self.close_down.replace(false);
                if was_close && close_rect(&s).contains(at) {
                    sh.outputs.push(PanelOutput::SetUi {
                        ui: id::MERC_INV,
                        mode: 2,
                        jump: false,
                    });
                    return UiResponse::Consumed;
                }
                let Some((merc_key, _)) = merc_portrait::local_hireling(ctx.world) else {
                    return UiResponse::Consumed;
                };
                let slots = equip_slots(&sh);
                let Some(&loc) = SLOTS
                    .iter()
                    .find(|&&l| slot_rect(slots[usize::from(l)]).contains(at))
                else {
                    return UiResponse::Consumed;
                };
                if items::cursor_item(ctx.world).is_some() {
                    match merc_portrait::give_check(
                        ctx.world,
                        sh.items.tips.as_ref(),
                        sh.items.inv_tables.as_deref(),
                    ) {
                        Some(Give::Equip) => {
                            sh.outputs
                                .push(PanelOutput::Intent(merc_portrait::give_message()));
                        }
                        Some(Give::Refused(speech)) => {
                            let mut msg = vec![0x3F];
                            msg.extend_from_slice(&speech.to_le_bytes());
                            sh.outputs.push(PanelOutput::Intent(ClientIntent(msg)));
                        }
                        _ => {}
                    }
                    return UiResponse::Consumed;
                }
                let worn = merc_items(ctx.world, merc_key);
                if worn.iter().any(|i| i.body == loc) {
                    sh.outputs
                        .push(PanelOutput::Intent(ClientIntent(vec![0x61, loc, 0])));
                }
                UiResponse::Consumed
            }
            UiEvent::Press { at, .. } | UiEvent::Release { at, .. } if panel_rect.contains(at) => {
                UiResponse::Consumed
            }
            _ => UiResponse::Ignored,
        }
    }
}
