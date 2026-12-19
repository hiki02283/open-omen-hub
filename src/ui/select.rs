//! Searchable drop-down list, drawn over the page.

use super::app::{MenuKind, State};
use super::core::*;
use super::gfx::*;
use super::{pages, t};
use crate::config::*;

pub struct Select {
    kind: MenuKind,
    /// The button the list belongs to.
    anchor: Rect,
    query: String,
    /// Highlighted row among those that match.
    hot: Option<usize>,
    scroll: f32,
    /// The click that opened the list must not close it again.
    fresh: bool,
}

impl Select {
    pub fn new(kind: MenuKind, anchor: Rect) -> Self {
        Self {
            kind,
            anchor,
            query: String::new(),
            hot: None,
            scroll: 0.0,
            fresh: true,
        }
    }
}

struct Item {
    label: String,
    note: String,
    on: bool,
}

const ROW: f32 = 34.0;
const PAD: f32 = 6.0;
const SEARCH: f32 = 42.0;
const MAX_ROWS: f32 = 8.0;

pub fn show(ui: &mut Ui, s: &mut State) {
    let Some(mut sel) = s.select.take() else {
        return;
    };
    let items = items(s, sel.kind);
    let searchable = items.len() > 4;

    let typed: String = std::mem::take(&mut ui.input.text);
    if searchable {
        let before = sel.query.len();
        sel.query
            .extend(typed.chars().filter(|c| !c.is_control()).take(40));
        if ui.input.key == Some(Key::Back) {
            sel.query.pop();
        }
        if sel.query.len() != before {
            sel.hot = None;
            sel.scroll = 0.0;
        }
    }
    let wanted = fold(sel.query.trim());
    let found: Vec<(usize, &Item)> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| fold(&i.label).contains(&wanted) || fold(&i.note).contains(&wanted))
        .collect();
    let n = found.len();
    let mut hot = sel
        .hot
        .filter(|h| *h < n)
        .or_else(|| found.iter().position(|(_, i)| i.on))
        .unwrap_or(0);

    // Below the button, or above it when there is no room.
    let head = if searchable { SEARCH } else { 0.0 };
    let rows = (items.len() as f32).min(MAX_ROWS);
    let h = head + rows * ROW + 2.0 * PAD;
    let a = sel.anchor;
    let up = a.bottom() + 6.0 + h > ui.c.size.1 - 8.0;
    let w = a.w.max(250.0);
    let y = if up {
        (a.y - 6.0 - h).max(8.0)
    } else {
        a.bottom() + 6.0
    };
    let b = rect(a.right() - w, y, w, h);
    let list = rect(b.x + PAD, b.y + PAD + head, b.w - 2.0 * PAD, rows * ROW);

    let p = ui.p;
    for (i, alpha) in [0.10, 0.08, 0.06].into_iter().enumerate() {
        let d = 2.0 + 3.0 * i as f32;
        let shade = rect(b.x - d, b.y - d + 3.0, b.w + 2.0 * d, b.h + 2.0 * d);
        ui.c.fill(shade, 10.0 + d, rgb(0).alpha(alpha));
    }
    ui.c.fill(b, 10.0, p.surface);
    ui.c.border(b, 10.0, 1.0, p.line);
    ui.c.border(a, 6.0, 1.5, p.accent);

    if searchable {
        let f = rect(
            b.x + PAD + 2.0,
            b.y + PAD + 2.0,
            b.w - 2.0 * PAD - 4.0,
            34.0,
        );
        ui.c.fill(f, 6.0, p.bg);
        ui.c.border(f, 6.0, 1.5, p.accent);
        let icon = rect(f.x + 6.0, f.y, 22.0, f.h);
        ui.c.text(icon, "\u{E721}", Style::new(12.0, p.muted).icon());
        let text = rect(f.x + 34.0, f.y, f.w - 42.0, f.h);
        let st = Style::new(13.0, p.text);
        if sel.query.is_empty() {
            ui.c.text(text, t("Ara…", "Search…"), Style::new(13.0, p.muted));
        } else {
            ui.c.text(text, &sel.query, st);
        }
        let x = text.x + ui.c.measure(&sel.query, st, 999.0).0.min(text.w) + 1.0;
        ui.c.line((x, f.y + 9.0), (x, f.bottom() - 9.0), 1.0, p.text);
    }

    // Keyboard: arrows move, Enter takes the highlighted row.
    let mut picked = None;
    let mut moved = false;
    match ui.input.key.take() {
        Some(Key::Down) if n > 0 => (hot, moved) = ((hot + 1) % n, true),
        Some(Key::Up) if n > 0 => (hot, moved) = ((hot + n - 1) % n, true),
        Some(Key::Enter) => picked = found.get(hot).map(|f| f.0),
        // Without a search box the space bar selects as well.
        Some(Key::Activate) if !searchable => picked = found.get(hot).map(|f| f.0),
        _ => {}
    }
    let limit = (n as f32 * ROW - list.h).max(0.0);
    if moved || sel.fresh {
        let top = hot as f32 * ROW;
        sel.scroll = sel.scroll.clamp((top + ROW - list.h).max(0.0), top);
    }
    sel.scroll = (sel.scroll - ui.input.wheel * 2.0 * ROW).clamp(0.0, limit);

    ui.push_clip(list);
    for (row, (index, item)) in found.iter().enumerate() {
        let r = rect(list.x, list.y + row as f32 * ROW - sel.scroll, list.w, ROW);
        if r.bottom() < list.y || r.y > list.bottom() {
            continue;
        }
        let wid = id("select-row", *index);
        let (hover, clicked) = ui.hit(wid, r);
        if hover && !moved {
            hot = row;
        }
        if clicked {
            picked = Some(*index);
        }
        let cell = r.inset(0.0, 1.0);
        if item.on {
            ui.c.fill(cell, 6.0, p.accent);
        } else if hot == row {
            ui.c.fill(cell, 6.0, p.raised);
        }
        let (fg, dim) = if item.on {
            (p.on_accent, p.on_accent)
        } else {
            (p.text, p.muted)
        };
        let st = Style::new(13.0, fg);
        let label = rect(cell.x + 10.0, cell.y, cell.w - 70.0, cell.h);
        ui.c.text(label, &item.label, if item.on { st.bold() } else { st });
        let note = rect(cell.right() - 80.0, cell.y, 70.0, cell.h);
        ui.c.text(note, &item.note, Style::new(11.5, dim).right());
    }
    ui.pop_clip();
    if n == 0 {
        let m = t("Sonuç yok", "No matches");
        ui.c.text(
            rect(list.x, list.y, list.w, ROW),
            m,
            Style::new(13.0, p.muted).center(),
        );
    }
    if limit > 0.0 {
        let k = list.h / (n as f32 * ROW);
        let bar = rect(b.right() - 5.0, list.y + sel.scroll * k, 3.0, list.h * k);
        ui.c.fill(bar, 1.5, p.muted.alpha(0.6));
    }

    if let Some(i) = picked {
        choose(s, sel.kind, i, &items);
        ui.animating = true;
        return;
    }
    let outside = (ui.input.pressed || ui.input.right) && !ui.hovered(b);
    if outside && !sel.fresh {
        ui.animating = true;
        return;
    }
    sel.hot = Some(hot);
    sel.fresh = false;
    s.select = Some(sel);
}

/// Lower case, with the Turkish i's treated alike.
fn fold(s: &str) -> String {
    s.chars()
        .map(|c| {
            if matches!(c, 'İ' | 'I' | 'ı') {
                'i'
            } else {
                c
            }
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn items(s: &State, kind: MenuKind) -> Vec<Item> {
    let c = &s.cfg;
    let plain = |label: &str, on: bool| Item {
        label: label.to_owned(),
        note: String::new(),
        on,
    };
    let names = |sel: &str| {
        c.programs
            .iter()
            .map(|p| plain(&p.name, p.name == sel))
            .collect()
    };
    let list = |l: &[&str], sel: usize| -> Vec<Item> {
        l.iter()
            .enumerate()
            .map(|(i, s)| plain(s, i == sel))
            .collect()
    };
    match kind {
        MenuKind::DefaultProgram => names(&c.default_program),
        MenuKind::BatteryProgram => {
            let mut v = vec![plain(
                t("Değiştirme", "No change"),
                c.battery_program.is_empty(),
            )];
            let rest: Vec<Item> = names(&c.battery_program);
            v.extend(rest);
            v
        }
        MenuKind::StartupGpu => list(&pages::gpu_labels(), c.startup_gpu_power as usize),
        MenuKind::Theme => list(&pages::theme_labels(), c.theme as usize),
        MenuKind::KeyAction => list(&pages::key_labels(), c.key_action as usize),
    }
}

fn choose(s: &mut State, kind: MenuKind, i: usize, items: &[Item]) {
    match kind {
        MenuKind::DefaultProgram => s.cfg.default_program = items[i].label.clone(),
        MenuKind::BatteryProgram if i == 0 => s.cfg.battery_program.clear(),
        MenuKind::BatteryProgram => s.cfg.battery_program = items[i].label.clone(),
        MenuKind::StartupGpu => s.cfg.startup_gpu_power = pages::GPU_LEVELS[i],
        MenuKind::Theme => s.cfg.theme = [Theme::Auto, Theme::Dark, Theme::Light][i],
        MenuKind::KeyAction => {
            s.cfg.key_action = [
                KeyAction::Panel,
                KeyAction::Window,
                KeyAction::Cycle,
                KeyAction::Command,
                KeyAction::None,
            ][i];
        }
    }
    s.save();
}

#[cfg(test)]
mod tests {
    use super::fold;
    #[test]
    fn folding() {
        assert!(fold("Dİzüstü IŞIK ısı").contains("dizüstü işik isi"));
    }
}
