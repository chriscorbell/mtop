//! Help, options, and the dialogs that act on a process.

use super::widgets::*;
use crate::app::{Action, App, Overlay, Target};
use crate::config::SETTINGS;
use crate::control::SIGNALS;
use crate::term::buffer::{Buffer, Color, Rect, Style, width};
use crate::theme::Theme;

pub fn draw(app: &mut App, buf: &mut Buffer, area: Rect) {
    let t = app.theme.clone();
    // Fade what's behind and let a click there dismiss the dialog.
    for c in &mut buf.cells {
        let ink = if t.bg.is_default() { Color::hex(0) } else { t.bg };
        c.style.fg = c.style.fg.mix(ink, 0.6);
        if !c.style.bg.is_default() {
            c.style.bg = c.style.bg.mix(ink, 0.6);
        }
    }
    app.hits.clear();
    app.hits.push((area, Action::Close));
    match app.overlay.clone() {
        Overlay::None => {}
        Overlay::Help => help(app, buf, area, &t),
        Overlay::Options { at } => options(app, buf, area, at, &t),
        Overlay::Signal { target, at } => signals(app, buf, area, &target, at, &t),
        Overlay::Nice { target, value } => nice(app, buf, area, &target, value, &t),
    }
}

fn dialog(
    app: &mut App,
    buf: &mut Buffer,
    area: Rect,
    w: u16,
    h: u16,
    title: &str,
    hint: &str,
    t: &Theme,
) -> Rect {
    let r = area.centered(w, h);
    buf.fill(r, ' ', t.text().on(t.bg));
    let bottom = vec![(hint.to_string().into(), t.muted())];
    let inner = frame(buf, r, t, Frame { title, color: t.accent, subtitle: vec![], right: vec![], bottom });
    // Clicks inside the dialog must not close it.
    app.hits.push((r, Action::Nothing));
    inner
}

type Keys = &'static [(&'static str, &'static str)];

const HELP: [(&str, Keys); 3] = [
    (
        "Processes",
        &[
            ("↑ ↓ j k", "select"),
            ("enter", "details"),
            ("/ f", "filter"),
            ("← → h l", "sort by another column"),
            ("c", "by CPU, again for lazy"),
            ("g m w", "by GPU memory watts"),
            ("r", "reverse the order"),
            ("t", "tree view, space folds"),
            ("a", "arguments on or off"),
            ("u", "only my processes"),
            ("x X", "send TERM, or KILL"),
            ("n", "change the nice value"),
            ("b", "background band on or off"),
        ],
    ),
    (
        "Screen",
        &[
            ("1 – 7", "show or hide a panel"),
            ("z", "zoom the process list"),
            ("tab", "zoom the next panel"),
            ("i I", "next, previous interface"),
            ("- =", "update faster, slower"),
            ("p", "pause"),
            ("T", "next theme"),
            ("S", "save the screen as an SVG"),
            ("o", "options"),
            ("q", "quit"),
        ],
    ),
    (
        "Filter examples",
        &[
            ("chrome !helper", "names, arguments"),
            ("user:root", "one field"),
            ("cpu>10 mem>1g", "or gpu power net disk"),
        ],
    ),
];

fn help(app: &mut App, buf: &mut Buffer, area: Rect, t: &Theme) {
    let two = area.w >= 78;
    let lines = |s: &(&str, Keys)| s.1.len() as u16 + 2;
    let all: u16 = HELP.iter().map(lines).sum();
    let (w, h) = if two { (84, lines(&HELP[1]) + lines(&HELP[2]) + 1) } else { (46, all + 1) };
    let inner = dialog(app, buf, area, w, h, "Help", "esc to close", t);
    let col_w = if two { inner.w.div_ceil(2) } else { inner.w };
    let (mut x, mut y) = (inner.x, inner.y);
    for (i, (title, keys)) in HELP.iter().enumerate() {
        if two && i == 1 {
            (x, y) = (inner.x + col_w, inner.y);
        }
        let mut put = |x: u16, y: u16, s: &str, style| {
            if y < inner.bottom() {
                buf.text(x, y, inner.right().saturating_sub(x), s, style);
            }
        };
        put(x, y, title, Style::fg(t.fg).bold());
        let key_w = keys.iter().map(|(k, _)| width(k)).max().unwrap_or(0) as u16 + 2;
        for (k, (key, what)) in keys.iter().enumerate() {
            let y = y + 1 + k as u16;
            put(x, y, key, Style::fg(t.accent));
            put(x + key_w, y, what, t.muted());
        }
        y += keys.len() as u16 + 2;
    }
}

/// A list with one highlighted row. `draw_row` gets the row's rectangle.
fn list(
    app: &mut App,
    buf: &mut Buffer,
    r: Rect,
    len: usize,
    at: usize,
    t: &Theme,
    draw_row: impl Fn(&mut Buffer, usize, Rect, bool),
) {
    if r.is_empty() {
        return;
    }
    // The highlight reaches one cell past the text on both sides.
    let r = Rect { x: r.x - 1, w: r.w + 2, ..r };
    let page = (r.h as usize).max(1);
    let offset = (at + 1).saturating_sub(page);
    for i in offset..len.min(offset + page) {
        let row = Rect::new(r.x, r.y + (i - offset) as u16, r.w, 1);
        if i == at {
            buf.set_bg(row, t.sel_bg);
        }
        draw_row(buf, i, row.inset(1, 0), i == at);
        app.hits.push((row, Action::Row(i)));
    }
}

fn options(app: &mut App, buf: &mut Buffer, area: Rect, at: usize, t: &Theme) {
    let n = SETTINGS.len();
    let inner = dialog(app, buf, area, 58, n as u16 + 4, "Options", "← → change   esc done", t);
    let (rows, note) = inner.split_top(inner.h.saturating_sub(2));
    let values: Vec<String> = SETTINGS.iter().map(|s| s.display(&app.cfg)).collect();
    list(app, buf, rows, n, at, t, |buf, i, r, on| {
        let label = if on { Style::fg(t.sel_fg) } else { t.muted() };
        buf.text(r.x, r.y, r.w, SETTINGS[i].label, label);
        let style = if on { Style::fg(t.accent).bold() } else { t.text() };
        let shown = if on { format!("‹ {} ›", values[i]) } else { format!("{}  ", values[i]) };
        buf.text_right(r.right(), r.y, &shown, style);
    });
    if note.h == 2 {
        buf.text_ellipsis(note.x, note.y + 1, note.w, SETTINGS[at].help, t.quiet());
    }
}

fn signals(app: &mut App, buf: &mut Buffer, area: Rect, target: &Target, at: usize, t: &Theme) {
    let title = format!("Signal {} {}", target.name, target.pid);
    let w = (width(&title) as u16 + 8).max(52);
    let inner =
        dialog(app, buf, area, w, SIGNALS.len() as u16 + 2, &title, "enter to send   esc to cancel", t);
    list(app, buf, inner, SIGNALS.len(), at, t, |buf, i, r, on| {
        let (_, name, what) = SIGNALS[i];
        let color = if name == "KILL" { t.bad } else { t.accent };
        buf.text(r.x, r.y, 6, name, if on { Style::fg(color).bold() } else { Style::fg(color) });
        buf.text(r.x + 7, r.y, r.w.saturating_sub(7), what, if on { Style::fg(t.sel_fg) } else { t.muted() });
    });
}

fn nice(app: &mut App, buf: &mut Buffer, area: Rect, target: &Target, value: i32, t: &Theme) {
    let title = format!("Priority of {} {}", target.name, target.pid);
    let w = (width(&title) as u16 + 8).max(50);
    let inner = dialog(app, buf, area, w, 5, &title, "← → change   enter to apply", t);
    let text = match value {
        0 => "normal",
        1.. => "gives way to others",
        _ => "goes ahead of others, needs root",
    };
    let x = buf.text(inner.x, inner.y, inner.w, &format!("‹ {value:>3} › "), Style::fg(t.accent).bold());
    buf.text(x + 1, inner.y, inner.w, text, t.text());
    // Highest priority on the right.
    let frac = (20 - value) as f32 / 40.0;
    meter(buf, inner.x, inner.y + 2, inner.w, frac, t.power.at(frac), t);
}
