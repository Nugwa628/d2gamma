use std::collections::BTreeSet;

use super::SharedRef;
use crate::controls::Action;
use crate::ui::draw::{LineRequest, RectRequest, TextRequest, TextStyle, UiDraw, UiDrawSink};
use crate::ui::geom::{Point, Rect};
use crate::ui::layout::Screen;
use crate::ui::panel::{
    ActionId, ClientIntent, Panel, PanelId, UiCtx, UiEvent, UiResponse, WidgetId,
};
use crate::ui::panels::PanelOutput;
use crate::ui::states::id;
use crate::ui::text::TextOpts;
use crate::ui::ui_ids::UiElement;

const MAX_INPUT: usize = 200;
const MAX_HISTORY: usize = 32;
const FONT_PROMPT: u16 = 1;
const UP: u16 = 0xF026;
const DOWN: u16 = 0xF028;
const ENTER: u16 = 0x0D;
const ESC: u16 = 0x1B;
const BACKSPACE: u16 = 8;

#[derive(Default)]
pub(super) struct ChatPromptState {
    pub(super) input: String,
    pub(super) history: Vec<String>,
    pub(super) hist_idx: Option<usize>,
    pub(super) fresh: bool,
    pub(super) nopickup: bool,
    pub(super) fps_toggle: bool,
    pub(super) sound_chaos: bool,
    pub(super) ignore_persist: bool,
    pub(super) ignored: BTreeSet<String>,
    pub(super) filtered: BTreeSet<String>,
}

impl ChatPromptState {
    pub(super) fn is_filtered(&self, name: &[u8], text: &[u8]) -> bool {
        if !self.ignored.is_empty() {
            let n = String::from_utf8_lossy(name).to_ascii_lowercase();
            if self.ignored.contains(&n) {
                return true;
            }
        }
        if !self.filtered.is_empty() {
            let t = String::from_utf8_lossy(text).to_ascii_lowercase();
            if self.filtered.iter().any(|f| t.contains(f)) {
                return true;
            }
        }
        false
    }

    fn push_history(&mut self, line: String) {
        if self.history.last().map(String::as_str) != Some(line.as_str()) {
            self.history.push(line);
            if self.history.len() > MAX_HISTORY {
                self.history.remove(0);
            }
        }
        self.hist_idx = None;
    }

    fn history_up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next = match self.hist_idx {
            None => self.history.len() - 1,
            Some(i) => i.saturating_sub(1),
        };
        self.hist_idx = Some(next);
        self.input = self.history[next].clone();
    }

    fn history_down(&mut self) {
        let Some(i) = self.hist_idx else {
            return;
        };
        if i + 1 < self.history.len() {
            self.hist_idx = Some(i + 1);
            self.input = self.history[i + 1].clone();
        } else {
            self.hist_idx = None;
            self.input.clear();
        }
    }
}

pub(super) fn chat_packet(kind: u8, text: &str, target: &str) -> ClientIntent {
    let mut b = vec![0x15, kind, 0x00];
    b.extend(text.bytes().take(255).filter(|&c| c != 0));
    b.push(0);
    b.extend(target.bytes().take(15).filter(|&c| c != 0));
    b.extend([0, 0]);
    ClientIntent(b)
}

pub(super) fn overhead_packet(text: &str) -> ClientIntent {
    let mut b = vec![0x14, 0x00, 0x00];
    b.extend(text.bytes().take(255).filter(|&c| c != 0));
    b.extend([0, 0, 0]);
    ClientIntent(b)
}

fn first_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    }
}

fn push_local(sh: &mut super::Shared, msg: &str, color: u32, now: u32) {
    let w = sh.config.screen.w;
    let log_open = sh.states.is_open(super::msg_log_ui::UI_MESSAGE_LOG);
    let u16s: Vec<u16> = msg.encode_utf16().collect();
    let fonts = sh.fonts.clone();
    sh.messages
        .add(&u16s, color, now, w, log_open, fonts.as_ref());
}

pub(super) fn submit_line(sh: &mut super::Shared, raw: &str, now: u32) {
    let line = raw.trim();
    if line.is_empty() {
        return;
    }
    sh.chat_prompt.push_history(line.to_string());
    let lower = line.to_ascii_lowercase();
    if lower == "/fps" || lower == "/framerate" {
        sh.chat_prompt.fps_toggle = true;
        push_local(sh, "FPS display toggled", 3, now);
        return;
    }
    if lower == "/nopickup" {
        sh.chat_prompt.nopickup = !sh.chat_prompt.nopickup;
        let note = if sh.chat_prompt.nopickup {
            "Item pickup disabled"
        } else {
            "Item pickup enabled"
        };
        push_local(sh, note, 3, now);
        return;
    }
    if lower == "soundchaosdebug" {
        sh.chat_prompt.sound_chaos = !sh.chat_prompt.sound_chaos;
        sh.outputs.push(PanelOutput::Sound(0));
        push_local(sh, "Sound chaos debug toggled", 3, now);
        return;
    }
    if lower == "/ignorepersist" {
        sh.chat_prompt.ignore_persist = !sh.chat_prompt.ignore_persist;
        let note = if sh.chat_prompt.ignore_persist {
            "Ignore list persistence enabled"
        } else {
            "Ignore list persistence disabled"
        };
        push_local(sh, note, 3, now);
        return;
    }
    if lower.starts_with("/players")
        && !lower.as_bytes().get(8).is_some_and(u8::is_ascii_alphabetic)
    {
        let rest = line[8..].trim();
        let digits = rest
            .bytes()
            .take_while(u8::is_ascii_digit)
            .fold(0i32, |acc, b| {
                acc.saturating_mul(10).saturating_add(i32::from(b - b'0'))
            });
        let n = digits.clamp(1, 8);
        let cmd = format!("/players {n}");
        sh.outputs
            .push(PanelOutput::Intent(chat_packet(1, &cmd, "")));
        return;
    }
    if let Some(body) = line.strip_prefix('/') {
        let (cmd, rest) = first_word(body);
        match cmd.to_ascii_lowercase().as_str() {
            "ignore" | "squelch" => {
                let (name, _) = first_word(rest);
                if !name.is_empty() {
                    sh.chat_prompt.ignored.insert(name.to_ascii_lowercase());
                    push_local(sh, &format!("Ignoring {name}"), 3, now);
                }
                return;
            }
            "unignore" | "unsquelch" => {
                let (name, _) = first_word(rest);
                if !name.is_empty() {
                    sh.chat_prompt.ignored.remove(&name.to_ascii_lowercase());
                    push_local(sh, &format!("Unignoring {name}"), 3, now);
                }
                return;
            }
            "filtermsg" => {
                if !rest.is_empty() {
                    sh.chat_prompt.filtered.insert(rest.to_ascii_lowercase());
                    push_local(
                        sh,
                        &format!("Filtering messages containing '{rest}'"),
                        3,
                        now,
                    );
                }
                return;
            }
            "unfiltermsg" => {
                if !rest.is_empty() {
                    sh.chat_prompt.filtered.remove(&rest.to_ascii_lowercase());
                    push_local(sh, &format!("Stopped filtering '{rest}'"), 3, now);
                }
                return;
            }
            "msg" | "m" | "w" | "whisper" => {
                let (to, msg) = first_word(rest);
                if !to.is_empty() && !msg.is_empty() {
                    sh.outputs
                        .push(PanelOutput::Intent(chat_packet(2, msg, to)));
                } else {
                    push_local(sh, "Usage: /msg NAME TEXT", 1, now);
                }
                return;
            }
            _ => {}
        }
    }
    if let Some(body) = line.strip_prefix('!') {
        let msg = body.trim();
        if !msg.is_empty() {
            sh.outputs.push(PanelOutput::Intent(overhead_packet(msg)));
        }
        return;
    }
    sh.outputs
        .push(PanelOutput::Intent(chat_packet(1, line, "")));
}

fn prompt_rect(s: &Screen) -> Rect {
    let x = s.sx() + 40;
    let w = (s.w - 2 * s.sx() - 80).max(160) as u16;
    Rect::new(x, s.h - 102, w, 22)
}

pub(super) struct ChatPromptUi {
    pub(super) sh: SharedRef,
}

impl Panel for ChatPromptUi {
    fn id(&self) -> PanelId {
        PanelId(u16::from(id::CHAT))
    }

    fn rect(&self) -> Rect {
        prompt_rect(&self.sh.borrow().config.screen)
    }

    fn ui_elements(&self, _ctx: &UiCtx) -> Vec<UiElement> {
        vec![UiElement::new("chat_prompt.input", self.rect())]
    }

    fn draw(&self, _ctx: &UiCtx, out: &mut dyn UiDrawSink) {
        let sh = self.sh.borrow();
        let s = sh.config.screen;
        let r = prompt_rect(&s);
        let (x0, y0, x1, y1) = (r.x, r.y, r.x + i32::from(r.w), r.y + i32::from(r.h));
        out.push(UiDraw::Rect(RectRequest {
            x0,
            y0,
            x1,
            y1,
            color: 0,
            mode: 2,
        }));
        for (ax, ay, bx, by) in [
            (x0, y0, x1, y0),
            (x0, y1, x1, y1),
            (x0, y0, x0, y1),
            (x1, y0, x1, y1),
        ] {
            out.push(UiDraw::Line(LineRequest {
                x0: ax,
                y0: ay,
                x1: bx,
                y1: by,
                color: 0x14,
            }));
        }
        let line: Vec<u16> = format!("> {}_", sh.chat_prompt.input)
            .encode_utf16()
            .collect();
        out.push(UiDraw::Text(TextRequest {
            text: line,
            at: Point::new(x0 + 6, y1 - 5),
            style: TextStyle {
                font: FONT_PROMPT,
                color: 0,
            },
            opts: TextOpts::default(),
            clip: r,
        }));
    }

    fn hit(&self, _p: Point) -> Option<WidgetId> {
        None
    }

    fn event(&mut self, e: UiEvent, ctx: &UiCtx) -> UiResponse {
        match e {
            UiEvent::Char(u) => {
                let mut sh = self.sh.borrow_mut();
                match u {
                    ESC => {
                        sh.chat_prompt.input.clear();
                        sh.chat_prompt.hist_idx = None;
                        sh.chat_prompt.fresh = false;
                        sh.outputs.push(PanelOutput::SetUi {
                            ui: id::CHAT,
                            mode: 1,
                            jump: false,
                        });
                    }
                    ENTER if std::mem::take(&mut sh.chat_prompt.fresh) => {}
                    ENTER => {
                        let line = std::mem::take(&mut sh.chat_prompt.input);
                        let now = sh.ui_ms32(ctx.tick);
                        submit_line(&mut sh, &line, now);
                        sh.outputs.push(PanelOutput::SetUi {
                            ui: id::CHAT,
                            mode: 1,
                            jump: false,
                        });
                    }
                    BACKSPACE => {
                        sh.chat_prompt.fresh = false;
                        sh.chat_prompt.input.pop();
                    }
                    UP => {
                        sh.chat_prompt.fresh = false;
                        sh.chat_prompt.history_up();
                    }
                    DOWN => {
                        sh.chat_prompt.fresh = false;
                        sh.chat_prompt.history_down();
                    }
                    c if (0x20..0xF000).contains(&c) => {
                        sh.chat_prompt.fresh = false;
                        if let Some(ch) = char::from_u32(u32::from(c)) {
                            if sh.chat_prompt.input.chars().count() < MAX_INPUT {
                                sh.chat_prompt.input.push(ch);
                            }
                        }
                    }
                    _ => {}
                }
                UiResponse::Consumed
            }
            UiEvent::Action(a) if a == ActionId(Action::GameMenu.index() as u16) => {
                let mut sh = self.sh.borrow_mut();
                sh.chat_prompt.input.clear();
                sh.chat_prompt.hist_idx = None;
                sh.outputs.push(PanelOutput::SetUi {
                    ui: id::CHAT,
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
