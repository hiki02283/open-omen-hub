//! Immediate-mode widgets. A page is a function that draws itself each frame
//! and reads back what the user did; there is no retained widget tree.

use std::collections::HashMap;
use std::time::Instant;

use super::gfx::*;
use crate::config::Theme;
use crate::os;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color,
    pub surface: Color,
    pub raised: Color,
    pub line: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub on_accent: Color,
    /// Second data series (the GPU); the CPU uses the accent.
    pub cool: Color,
    pub danger: Color,
}
pub const DARK: Palette = Palette {
    dark: true,
    bg: rgb(0x14161A),
    surface: rgb(0x1C1F24),
    raised: rgb(0x2A2E35),
    line: rgb(0x30353D),
    text: rgb(0xEDECE8),
    muted: rgb(0xA3A8B0),
    accent: rgb(0xFF8A3D),
    on_accent: rgb(0x1C1006),
    cool: rgb(0x62B9DA),
    danger: rgb(0xFF6B5E),
};
pub const LIGHT: Palette = Palette {
    dark: false,
    bg: rgb(0xF3F2EF),
    surface: rgb(0xFFFFFF),
    raised: rgb(0xE6E4DF),
    line: rgb(0xD6D3CC),
    text: rgb(0x1A1C20),
    muted: rgb(0x555A63),
    accent: rgb(0xC2500C),
    on_accent: rgb(0xFFFFFF),
    cool: rgb(0x16749B),
    danger: rgb(0xC02C20),
};
impl Palette {
    pub fn pick(t: Theme) -> Self {
        match t {
            Theme::Dark => DARK,
            Theme::Light => LIGHT,
            Theme::Auto if os::apps_use_light() => LIGHT,
            Theme::Auto => DARK,
        }
    }
    /// Text colour for a temperature: plain, then warm, then alarming.
    pub fn heat(&self, t: u8) -> Color {
        match t {
            90.. => self.danger,
            80.. => self.accent,
            _ => self.text,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Tab,
    BackTab,
    Activate,
    Left,
    Right,
    Up,
    Down,
    Delete,
    Back,
    Escape,
    Enter,
}

#[derive(Debug, Default)]
pub struct Input {
    pub x: f32,
    pub y: f32,
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub double: bool,
    pub right: bool,
    pub wheel: f32,
    pub key: Option<Key>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
}

pub type Id = u64;
/// Stable widget id from a name and an index.
pub fn id(name: &str, i: usize) -> Id {
    let mut h = 0xcbf29ce484222325u64 ^ i as u64;
    for b in name.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    h.wrapping_mul(0x100000001b3) | 1
}

pub struct Ui {
    pub c: Canvas,
    pub p: Palette,
    pub input: Input,
    pub cursor: Cursor,
    /// Widget that has the mouse captured.
    pub active: Id,
    pub focus: Id,
    /// Draw the focus ring; only after the keyboard was used.
    pub show_focus: bool,
    order: Vec<(Id, Rect)>,
    hits: Vec<Rect>,
    anim: HashMap<Id, f32>,
    smooth: bool,
    last: Instant,
    dt: f32,
    pub animating: bool,
    clip: Option<Rect>,
    /// Rectangle the keyboard focus moved to, so that a page can scroll to it.
    pub reveal: Option<Rect>,
}

impl Ui {
    pub fn new(c: Canvas, p: Palette) -> Self {
        Self {
            c,
            p,
            input: Input {
                x: -1.0,
                y: -1.0,
                ..Default::default()
            },
            cursor: Cursor::Arrow,
            active: 0,
            focus: 0,
            show_focus: false,
            order: Vec::new(),
            hits: Vec::new(),
            anim: HashMap::new(),
            smooth: os::animations_enabled(),
            last: Instant::now(),
            dt: 0.0,
            animating: false,
            clip: None,
            reveal: None,
        }
    }

    pub fn begin(&mut self) {
        let now = Instant::now();
        // After an idle period, animate from a fresh start.
        self.dt = if self.animating {
            (now - self.last).as_secs_f32().min(0.05)
        } else {
            0.016
        };
        self.last = now;
        self.animating = false;
        self.cursor = Cursor::Arrow;
        self.hits.clear();
        self.reveal = None;
        if let Some(k @ (Key::Tab | Key::BackTab)) = self.input.key {
            self.move_focus(k == Key::BackTab);
            self.input.key = None;
        }
        if self.input.pressed {
            self.show_focus = false;
        }
        self.order.clear();
        self.c.begin(self.p.bg);
    }
    pub fn end(&mut self) -> windows::core::Result<()> {
        if !self.input.down {
            self.active = 0;
        }
        self.input = Input {
            x: self.input.x,
            y: self.input.y,
            down: self.input.down,
            ..Default::default()
        };
        self.c.end()
    }

    fn move_focus(&mut self, back: bool) {
        self.show_focus = true;
        if self.order.is_empty() {
            return;
        }
        let n = self.order.len();
        let i = match self.order.iter().position(|(i, _)| *i == self.focus) {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if back => n - 1,
            None => 0,
        };
        self.focus = self.order[i].0;
        self.reveal = Some(self.order[i].1);
    }

    /// Whether moving the mouse changes what would be highlighted.
    pub fn hover_changed(&self, x: f32, y: f32) -> bool {
        let at = |x, y| self.hits.iter().rposition(|r| r.contains(x, y));
        self.active != 0 || at(x, y) != at(self.input.x, self.input.y)
    }

    /// Eases a value towards `target`; keeps frames coming until it arrives.
    pub fn ease(&mut self, id: Id, target: f32, speed: f32) -> f32 {
        let smooth = self.smooth;
        let v = self.anim.entry(id).or_insert(target);
        if !smooth || (*v - target).abs() < 0.004 * target.abs().max(1.0) {
            *v = target;
        } else {
            *v += (target - *v) * (1.0 - (-self.dt * speed).exp());
            self.animating = true;
        }
        *v
    }

    pub fn push_clip(&mut self, r: Rect) {
        self.c.clip(r);
        self.clip = Some(r);
    }
    pub fn pop_clip(&mut self) {
        self.c.unclip();
        self.clip = None;
    }

    pub fn hovered(&self, r: Rect) -> bool {
        let (x, y) = (self.input.x, self.input.y);
        r.contains(x, y) && self.clip.is_none_or(|c| c.contains(x, y))
    }

    /// Core of every clickable widget. Returns (hovered, clicked).
    pub fn hit(&mut self, id: Id, r: Rect) -> (bool, bool) {
        self.hits.push(r);
        self.order.push((id, r));
        let hover = self.hovered(r) && (self.active == 0 || self.active == id);
        if hover {
            self.cursor = Cursor::Hand;
            if self.input.pressed {
                self.active = id;
                self.focus = id;
            }
        }
        let mut clicked = hover && self.input.released && self.active == id;
        if self.focus == id && matches!(self.input.key, Some(Key::Activate | Key::Enter)) {
            self.input.key = None;
            clicked = true;
        }
        (hover, clicked)
    }
    pub fn focus_ring(&mut self, id: Id, r: Rect, radius: f32) {
        if self.show_focus && self.focus == id {
            self.c
                .border(r.inset(-3.0, -3.0), radius + 3.0, 2.0, self.p.text);
        }
    }

    // --- Widgets -----------------------------------------------------------

    pub fn button(&mut self, id: Id, r: Rect, label: &str, primary: bool) -> bool {
        let (hover, clicked) = self.hit(id, r);
        let h = self.ease(id, hover as u8 as f32, 18.0);
        let p = self.p;
        let (bg, fg) = if primary {
            (p.accent.mix(p.text, h * 0.18), p.on_accent)
        } else {
            (p.raised.mix(p.text, h * 0.10), p.text)
        };
        self.c.fill(r, 6.0, bg);
        self.c.text(
            r.inset(8.0, 0.0),
            label,
            Style::new(13.0, fg).bold().center(),
        );
        self.focus_ring(id, r, 6.0);
        clicked
    }

    /// A borderless icon button.
    pub fn icon_button(&mut self, id: Id, r: Rect, glyph: &str) -> bool {
        let (hover, clicked) = self.hit(id, r);
        let h = self.ease(id, hover as u8 as f32, 18.0);
        self.c.fill(r, 6.0, self.p.raised.alpha(h));
        let color = self.p.muted.mix(self.p.text, h);
        self.c.text(r, glyph, Style::new(15.0, color).icon());
        self.focus_ring(id, r, 6.0);
        clicked
    }

    /// Row of mutually exclusive choices. Returns the one just clicked.
    pub fn segmented(
        &mut self,
        name: &str,
        r: Rect,
        items: &[&str],
        sel: Option<usize>,
    ) -> Option<usize> {
        let p = self.p;
        self.c.fill(r, 8.0, p.raised.alpha(0.75));
        let n = items.len();
        let inner = r.inset(3.0, 3.0);
        if let Some(s) = sel.filter(|s| *s < n) {
            let target = inner.col(s, n, 2.0);
            let x = self.ease(id(name, 1000), target.x, 22.0);
            let knob = rect(x, target.y, target.w, target.h);
            self.c.fill(knob, 6.0, p.accent);
        }
        let mut out = None;
        for (i, label) in items.iter().enumerate() {
            let cell = inner.col(i, n, 2.0);
            let wid = id(name, i);
            let (hover, clicked) = self.hit(wid, cell);
            let on = sel == Some(i);
            let h = self.ease(wid, (hover && !on) as u8 as f32, 18.0);
            self.c.fill(cell, 6.0, p.text.alpha(0.07 * h));
            let fg = if on {
                p.on_accent
            } else {
                p.muted.mix(p.text, 0.45 + 0.55 * h)
            };
            self.c.text(
                cell.inset(4.0, 0.0),
                label,
                Style::new(13.0, fg).bold().center(),
            );
            self.focus_ring(wid, cell, 6.0);
            if clicked && !on {
                out = Some(i);
            }
        }
        // Arrow keys move within the group.
        if let Some(i) = (0..n).find(|i| self.focus == id(name, *i)) {
            let step = match self.input.key {
                Some(Key::Right) if i + 1 < n => i + 1,
                Some(Key::Left) if i > 0 => i - 1,
                _ => return out,
            };
            self.input.key = None;
            self.focus = id(name, step);
            self.animating = true;
        }
        out
    }

    pub fn toggle(&mut self, wid: Id, r: Rect, on: bool) -> bool {
        let (hover, clicked) = self.hit(wid, r);
        self.switch(wid, r, on, hover);
        self.focus_ring(wid, r, r.h / 2.0);
        clicked
    }
    fn switch(&mut self, wid: Id, r: Rect, on: bool, hover: bool) {
        let p = self.p;
        let t = self.ease(wid ^ 0x55, on as u8 as f32, 20.0);
        let off = p.raised.mix(p.text, if hover { 0.22 } else { 0.12 });
        self.c.fill(r, r.h / 2.0, off.mix(p.accent, t));
        let k = r.h / 2.0;
        let knob = if p.dark {
            p.text.mix(p.on_accent, t)
        } else {
            p.surface
        };
        self.c
            .circle(r.x + k + (r.w - r.h) * t, r.cy(), k - 4.0, knob);
    }

    /// Settings row with a caption, an optional note and a switch.
    pub fn toggle_row(&mut self, name: &str, r: Rect, label: &str, note: &str, on: bool) -> bool {
        let wid = id(name, 0);
        let (hover, clicked) = self.hit(wid, r);
        self.row_text(r, label, note, 70.0);
        self.switch(
            wid,
            rect(r.right() - 42.0, r.cy() - 11.0, 42.0, 22.0),
            on,
            hover,
        );
        self.focus_ring(wid, r.inset(-6.0, 0.0), 6.0);
        clicked
    }
    /// Settings row with the current value and a chevron; opens a menu.
    pub fn choice_row(
        &mut self,
        name: &str,
        r: Rect,
        label: &str,
        note: &str,
        value: &str,
    ) -> bool {
        self.row_text(r, label, note, 230.0);
        let b = rect(r.right() - 210.0, r.cy() - 16.0, 210.0, 32.0);
        self.dropdown(id(name, 0), b, value)
    }
    pub fn dropdown(&mut self, wid: Id, b: Rect, value: &str) -> bool {
        let (hover, clicked) = self.hit(wid, b);
        let h = self.ease(wid, hover as u8 as f32, 18.0);
        let p = self.p;
        self.c.fill(b, 6.0, p.raised.mix(p.text, h * 0.10));
        self.c.text(
            rect(b.x + 12.0, b.y, b.w - 40.0, b.h),
            value,
            Style::new(13.0, p.text),
        );
        let chevron = rect(b.right() - 30.0, b.y, 24.0, b.h);
        self.c
            .text(chevron, "\u{E70D}", Style::new(10.0, p.muted).icon());
        self.focus_ring(wid, b, 6.0);
        clicked
    }
    /// Settings row with a number and minus/plus buttons. Returns the change.
    pub fn stepper_row(
        &mut self,
        name: &str,
        r: Rect,
        label: &str,
        note: &str,
        value: &str,
    ) -> i32 {
        self.row_text(r, label, note, 170.0);
        let b = rect(r.right() - 150.0, r.cy() - 16.0, 150.0, 32.0);
        let (a, z) = (
            rect(b.x, b.y, 34.0, b.h),
            rect(b.right() - 34.0, b.y, 34.0, b.h),
        );
        self.c
            .text(b, value, Style::new(13.0, self.p.text).bold().center());
        let down = self.step_button(id(name, 1), a, "\u{E738}");
        let up = self.step_button(id(name, 2), z, "\u{E710}");
        up as i32 - down as i32
    }
    fn step_button(&mut self, wid: Id, r: Rect, glyph: &str) -> bool {
        self.c.fill(r, 6.0, self.p.raised);
        let (hover, clicked) = self.hit(wid, r);
        let h = self.ease(wid, hover as u8 as f32, 18.0);
        self.c.fill(r, 6.0, self.p.text.alpha(0.10 * h));
        self.c.text(r, glyph, Style::new(11.0, self.p.text).icon());
        self.focus_ring(wid, r, 6.0);
        clicked
    }
    pub fn row_text(&mut self, r: Rect, label: &str, note: &str, reserve: f32) {
        let w = r.w - reserve;
        let p = self.p;
        if note.is_empty() {
            self.c
                .text(rect(r.x, r.y, w, r.h), label, Style::new(14.0, p.text));
        } else {
            self.c.text(
                rect(r.x, r.cy() - 20.0, w, 20.0),
                label,
                Style::new(14.0, p.text),
            );
            self.c
                .text(rect(r.x, r.cy(), w, 18.0), note, Style::new(12.0, p.muted));
        }
    }

    /// Horizontal slider over `lo..=hi`. Returns the new value while dragged.
    pub fn slider(
        &mut self,
        wid: Id,
        r: Rect,
        v: f32,
        lo: f32,
        hi: f32,
        color: Color,
    ) -> Option<f32> {
        let (hover, _) = self.hit(wid, r);
        let p = self.p;
        let k = 9.0;
        let span = r.w - 2.0 * k;
        let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        let x = r.x + k + span * t;
        self.c
            .fill(rect(r.x, r.cy() - 3.0, r.w, 6.0), 3.0, p.raised);
        self.c
            .fill(rect(r.x, r.cy() - 3.0, x - r.x, 6.0), 3.0, color);
        let g = self.ease(wid, (hover || self.active == wid) as u8 as f32, 18.0);
        self.c.circle(x, r.cy(), k + g, color);
        self.c.circle(x, r.cy(), 3.5 + g, p.bg);
        self.focus_ring(wid, r, 9.0);
        if self.active == wid && self.input.down {
            let n = lo + ((self.input.x - r.x - k) / span).clamp(0.0, 1.0) * (hi - lo);
            return (n.round() != v).then(|| n.round());
        }
        let step = match self.input.key {
            Some(Key::Left | Key::Down) if self.focus == wid => -1.0,
            Some(Key::Right | Key::Up) if self.focus == wid => 1.0,
            _ => return None,
        };
        self.input.key = None;
        Some((v + step).clamp(lo, hi))
    }

    /// Single-line text box with the caret at the end. Returns true on a change.
    pub fn text_field(
        &mut self,
        wid: Id,
        r: Rect,
        value: &mut String,
        hint: &str,
        max: usize,
    ) -> bool {
        self.hit(wid, r);
        if self.hovered(r) {
            self.cursor = Cursor::Text;
        }
        let p = self.p;
        let focused = self.focus == wid;
        self.c.fill(r, 6.0, p.bg);
        let edge = if focused {
            p.accent
        } else {
            p.muted.alpha(0.6)
        };
        self.c.border(r, 6.0, if focused { 1.5 } else { 1.0 }, edge);
        let mut changed = false;
        if focused {
            for ch in std::mem::take(&mut self.input.text).chars() {
                if value.chars().count() < max && !ch.is_control() {
                    value.push(ch);
                    changed = true;
                }
            }
            if self.input.key == Some(Key::Back) {
                self.input.key = None;
                changed |= value.pop().is_some();
            }
        }
        let inner = r.inset(10.0, 0.0);
        let style = Style::new(13.0, p.text);
        // Long values scroll so that the caret stays in view.
        let w = self.c.measure(value, style, f32::MAX).0;
        let shift = (w - inner.w + 2.0).max(0.0) * focused as u8 as f32;
        self.c.clip(inner);
        if value.is_empty() && !focused {
            self.c.text(inner, hint, Style::new(13.0, p.muted));
        } else {
            let wide = if focused { w + 20.0 } else { inner.w };
            self.c
                .text(rect(inner.x - shift, inner.y, wide, inner.h), value, style);
        }
        if focused {
            let x = inner.x - shift + w + 1.0;
            self.c
                .line((x, r.y + 8.0), (x, r.bottom() - 8.0), 1.0, p.text);
        }
        self.c.unclip();
        changed
    }
}
