use std::cell::{Cell, RefCell};

use super::SharedRef;
use crate::bridge::items::{self, mode, ItemView};
use crate::ui::draw::{
    CelCall, CelLook, ImageRef, ImageRequest, RectRequest, Remap, UiDraw, UiDrawSink,
};
use crate::ui::geom::{Point, Rect, FRAME};
use crate::ui::layout::Screen;
use crate::ui::messages::chat::RecipeScroll;
use crate::ui::messages::hire::SOUND_STONE;
use crate::ui::panel::{ClientIntent, Panel, PanelId, UiCtx, UiEvent, UiResponse, WidgetId};
use crate::ui::panels::scroll::{
    base_close, base_frames, base_rect, read_scroll, scroll_draw, stones, ScrollDraw, SymbolClock,
};
use crate::ui::panels::{text, PanelOutput};
use crate::ui::states::id;
use crate::ui::ui_ids::UiElement;
use crate::ui::PointerButton;

const SCROIN_FILE: &str = "menu\\scroin";
const SCROIN2_FILE: &str = "menu\\scroin2";
const SCROIN3_FILE: &str = "menu\\scroin3";
const RECIPE_FILE: &str = "menu\\recipescroll";
const CLOSE_FILE: &str = "panel\\buysellbtn";

pub(super) fn scroll_files() -> [String; 4] {
    [
        SCROIN_FILE.to_string(),
        SCROIN2_FILE.to_string(),
        SCROIN3_FILE.to_string(),
        RECIPE_FILE.to_string(),
    ]
}

pub(super) fn is_quest_scroll(code: [u8; 4]) -> bool {
    matches!(&code, b"bks " | b"bkd " | b"tr1 " | b"trs ")
}

#[derive(Default)]
pub(super) struct ScrollState {
    pub(super) code: Option<[u8; 4]>,
    pub(super) waiting: bool,
    pub(super) slots: [u16; 5],
    pub(super) clock: Cell<SymbolClock>,
    pub(super) pending_sounds: RefCell<Vec<i32>>,
    pub(super) recipe: RecipeScroll,
}

impl ScrollState {
    pub(super) fn open_item(&mut self, code: [u8; 4], guid: u32) -> Vec<PanelOutput> {
        self.code = Some(code);
        let r = read_scroll(&code, Some(guid));
        self.waiting = r.flag;
        self.clock.set(SymbolClock::default());
        let mut out = vec![PanelOutput::SetUi {
            ui: id::INI_SCROLL,
            mode: 2,
            jump: false,
        }];
        if let Some(id_val) = r.send_3e {
            let mut msg = vec![0x3E];
            msg.extend_from_slice(&id_val.to_le_bytes());
            out.push(PanelOutput::Intent(ClientIntent(msg)));
        }
        out
    }

    pub(super) fn apply_code4(&mut self, bytes: &[u8; 12]) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            *slot = u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]);
        }
        self.waiting = false;
        self.clock.set(SymbolClock::default());
    }

    pub(super) fn take_sounds(&self) -> Vec<i32> {
        std::mem::take(&mut *self.pending_sounds.borrow_mut())
    }
}

pub(super) fn try_open_quest_scroll(
    sh: &mut super::Shared,
    world: &crate::bridge::world::ClientWorld,
    under: Option<&ItemView>,
) -> bool {
    if sh.items.identify_pending() || items::cursor_item(world).is_some() {
        return false;
    }
    let Some(it) = under else {
        return false;
    };
    if it.mode != mode::STORED {
        return false;
    }
    let Some(code) = it.code.filter(|&c| is_quest_scroll(c)) else {
        return false;
    };
    sh.items.clear_hover();
    sh.input_reset = true;
    let out = sh.scroll.open_item(code, it.key.guid);
    sh.outputs.extend(out);
    true
}

fn cel(file: u32, frame: u32, at: Point, look: CelLook) -> UiDraw {
    UiDraw::Image(ImageRequest {
        image: ImageRef { file, frame },
        at,
        clip: FRAME,
        look,
        call: CelCall::Draw,
    })
}

fn left_half(s: &Screen) -> Rect {
    Rect::new(0, 0, s.left_end().max(0) as u16, (s.h - 48).max(0) as u16)
}

fn close_rect(s: &Screen) -> Rect {
    let p = base_close(s);
    Rect::new(p.x, p.y - 31, 32, 32)
}

pub(super) struct QuestScrollUi {
    pub(super) sh: SharedRef,
}

impl Panel for QuestScrollUi {
    fn id(&self) -> PanelId {
        PanelId(u16::from(id::INI_SCROLL))
    }

    fn rect(&self) -> Rect {
        left_half(&self.sh.borrow().config.screen)
    }

    fn ui_elements(&self, _ctx: &UiCtx) -> Vec<UiElement> {
        let s = self.sh.borrow().config.screen;
        vec![UiElement::new("quest_scroll.close", close_rect(&s))]
    }

    fn draw(&self, ctx: &UiCtx, out: &mut dyn UiDrawSink) {
        let sh = self.sh.borrow();
        let Some(code) = sh.scroll.code else {
            return;
        };
        let code3 = if &code == b"trs " {
            *b"tr1"
        } else {
            [code[0], code[1], code[2]]
        };
        let draw_kind = scroll_draw(true, &code3, sh.scroll.waiting);
        if draw_kind == ScrollDraw::Nothing {
            return;
        }
        let s = sh.config.screen;
        let (x0, y0, x1, y1) = base_rect(&s);
        out.push(UiDraw::Rect(RectRequest {
            x0,
            y0,
            x1,
            y1,
            color: 0,
            mode: 5,
        }));
        let files = &sh.tables.files;
        if let Some(bg) = files.id(SCROIN_FILE) {
            for (frame, at) in base_frames(&s).into_iter().enumerate() {
                out.push(cel(bg, frame as u32, at, CelLook::PLAIN));
            }
        }
        if let Some(btn) = files.id(CLOSE_FILE) {
            out.push(cel(btn, 10, base_close(&s), CelLook::PLAIN));
        }
        if draw_kind != ScrollDraw::BaseAndSymbols {
            return;
        }
        let mut clock = sh.scroll.clock.get();
        let prev_n = clock.n;
        clock.tick(sh.ui_ms32(ctx.tick));
        sh.scroll.clock.set(clock);
        let stepped = clock.n != prev_n;
        let Ok(list) = stones(clock.n, &sh.scroll.slots, &s) else {
            return;
        };
        let f2 = files.id(SCROIN2_FILE);
        let f3 = files.id(SCROIN3_FILE);
        for st in list {
            if stepped && st.click {
                sh.scroll.pending_sounds.borrow_mut().push(SOUND_STONE);
            }
            if let Some(id2) = f2 {
                out.push(cel(
                    id2,
                    st.stone as u32,
                    Point::new(st.pos1.0, st.pos1.1),
                    CelLook {
                        mode: st.mode,
                        remap: Remap::None,
                    },
                ));
            }
            if let Some(id3) = f3 {
                out.push(cel(
                    id3,
                    st.frame3,
                    Point::new(st.pos2.0, st.pos2.1),
                    CelLook {
                        mode: 3,
                        remap: Remap::None,
                    },
                ));
            }
        }
    }

    fn hit(&self, _p: Point) -> Option<WidgetId> {
        None
    }

    fn event(&mut self, e: UiEvent, _ctx: &UiCtx) -> UiResponse {
        match e {
            UiEvent::Press {
                button: PointerButton::Left,
                at,
            } if self.rect().contains(at) => {
                let mut sh = self.sh.borrow_mut();
                sh.input_reset = true;
                sh.outputs.push(PanelOutput::SetUi {
                    ui: id::INI_SCROLL,
                    mode: 1,
                    jump: false,
                });
                UiResponse::Consumed
            }
            UiEvent::Press { at, .. } | UiEvent::Release { at, .. } if self.rect().contains(at) => {
                UiResponse::Consumed
            }
            _ => UiResponse::Ignored,
        }
    }
}

pub(super) struct RecipeScrollUi {
    pub(super) sh: SharedRef,
}

impl Panel for RecipeScrollUi {
    fn id(&self) -> PanelId {
        PanelId(u16::from(id::RECIPE_SCROLL))
    }

    fn rect(&self) -> Rect {
        left_half(&self.sh.borrow().config.screen)
    }

    fn ui_elements(&self, _ctx: &UiCtx) -> Vec<UiElement> {
        vec![UiElement::new("recipe_scroll.close", self.rect())]
    }

    fn draw(&self, _ctx: &UiCtx, out: &mut dyn UiDrawSink) {
        let sh = self.sh.borrow();
        let s = sh.config.screen;
        let Some(d) = sh
            .scroll
            .recipe
            .draw(s.sx(), s.sy(), s.h, sh.env().exp, true)
        else {
            return;
        };
        if let Some(file) = sh.tables.files.id(RECIPE_FILE) {
            for (frame, x, y) in d.cels {
                out.push(cel(file, frame, Point::new(x, y), CelLook::PLAIN));
            }
        }
        if !d.text.text.is_empty() {
            out.push(text(
                d.text.text,
                d.text.x,
                d.text.y,
                d.font,
                d.text.color as u16,
            ));
        }
    }

    fn hit(&self, _p: Point) -> Option<WidgetId> {
        None
    }

    fn event(&mut self, e: UiEvent, _ctx: &UiCtx) -> UiResponse {
        match e {
            UiEvent::Press {
                button: PointerButton::Left,
                at,
            } if self.rect().contains(at) => {
                let mut sh = self.sh.borrow_mut();
                sh.input_reset = true;
                sh.outputs.push(PanelOutput::SetUi {
                    ui: id::RECIPE_SCROLL,
                    mode: 1,
                    jump: false,
                });
                UiResponse::Consumed
            }
            UiEvent::Press { at, .. } | UiEvent::Release { at, .. } if self.rect().contains(at) => {
                UiResponse::Consumed
            }
            _ => UiResponse::Ignored,
        }
    }
}
