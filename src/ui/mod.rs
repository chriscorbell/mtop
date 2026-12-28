//! Draws the app into a buffer.

mod layout;
mod overlay;
mod panels;
mod procs;
mod widgets;

use crate::app::{Action, App, Overlay};
use crate::config::{Clock, Panel};
use crate::fmt;
use crate::model::BatteryState;
use crate::term::buffer::{Buffer, Rect, Style, width};
use widgets::{Spans, draw_spans, fit_spans, spans_width};

pub fn draw(app: &mut App, buf: &mut Buffer) {
    buf.clear(app.theme.text().on(app.theme.bg));
    app.hits.clear();
    app.proc_area = Rect::default();
    let area = buf.area();
    if area.w < 24 || area.h < 5 {
        buf.text(0, 0, area.w, "mtop needs more room", app.theme.muted());
        return;
    }

    let l = layout::compute(area, &app.cfg.panels, app.zoom, &|p, w| panels::wanted_height(app, p, w));
    if !l.header.is_empty() {
        header(app, buf, l.header);
    }
    for (p, r) in &l.panels {
        // Clicking a panel's title fills the screen with it.
        app.hits.push((Rect::new(r.x, r.y, (r.w / 2).min(24), 1), Action::Zoom(*p)));
        match p {
            Panel::Cpu => panels::cpu(app, buf, *r),
            Panel::Gpu => panels::gpu(app, buf, *r),
            Panel::Mem => panels::memory(app, buf, *r),
            Panel::Power => panels::power(app, buf, *r),
            Panel::Net => panels::network(app, buf, *r),
            Panel::Disk => panels::disks(app, buf, *r),
            Panel::Proc => procs::draw(app, buf, *r),
        }
    }
    if !l.footer.is_empty() {
        footer(app, buf, l.footer);
    }
    if app.overlay != Overlay::None {
        overlay::draw(app, buf, area);
    }
}

fn header(app: &App, buf: &mut Buffer, r: Rect) {
    let (t, s) = (&app.theme, &app.snap);
    let h = &s.host;
    let sep = || ("  ".into(), t.quiet());

    let mut right: Vec<(String, Style)> = Vec::new();
    if app.paused {
        right.push(("PAUSED".into(), Style::fg(t.warn).bold()));
    }
    if app.cfg.clock != Clock::Off && s.wall > 0 {
        right.push((fmt::clock(s.wall, app.cfg.clock == Clock::H12), t.text()));
    }
    if let Some(b) = &s.battery {
        let color = match b.percent {
            _ if b.state == BatteryState::Charging => t.good,
            p if b.state == BatteryState::Idle || p > 30.0 => t.dim,
            p if p > 12.0 => t.warn,
            _ => t.bad,
        };
        let note = match b.state {
            BatteryState::Charging => " charging",
            BatteryState::Discharging => "",
            BatteryState::Idle => " AC",
        };
        right.push((format!("battery {:.0}%{note}", b.percent), Style::fg(color)));
    }
    if h.boot_time > 0 && s.wall > h.boot_time {
        right.push((format!("up {}", fmt::duration(s.wall - h.boot_time)), t.muted()));
    }
    if !h.os_version.is_empty() {
        right.push((format!("macOS {}", h.os_version), t.muted()));
    }

    let mut left: Spans =
        vec![(" mtop".into(), Style::fg(t.accent).bold()), sep(), (h.chip.as_str().into(), t.text().bold())];
    if h.core_count() > 0 {
        left.push((format!("  {} CPU", h.core_layout()).into(), t.muted()));
    }
    if h.gpu_cores > 0 {
        left.push((format!("  {}-core GPU", h.gpu_cores).into(), t.muted()));
    }
    if h.mem_total > 0 {
        left.push((format!("  {:.0} GB", h.mem_total as f64 / (1u64 << 30) as f64).into(), t.muted()));
    }
    // The clock and battery matter more than the machine's specs.
    let room = r.w.saturating_sub(1);
    while !right.is_empty() {
        let w: usize = right.iter().map(|(s, _)| width(s) + 2).sum();
        if w + 7 <= room as usize {
            break;
        }
        right.pop();
    }
    let mut x = r.right().saturating_sub(1);
    for (text, style) in &right {
        x = buf.text_right(x, r.y, text, *style).saturating_sub(2);
    }
    let left = fit_spans(left, x.saturating_sub(r.x + 1));
    draw_spans(buf, r.x, r.y, spans_width(&left), &left);
}

fn footer(app: &mut App, buf: &mut Buffer, r: Rect) {
    let t = app.theme.clone();
    if let Some(toast) = &app.toast {
        let color = if toast.bad { t.bad } else { t.accent };
        buf.text_ellipsis(r.x + 1, r.y, r.w.saturating_sub(2), &toast.text, Style::fg(color));
        return;
    }
    let every = format!("{} s", app.cfg.interval_ms as f64 / 1000.0);
    let every_x = buf.text_right(r.right().saturating_sub(1), r.y, &every, t.quiet());

    let mut hints: Vec<(&str, &str, Action)> = Vec::new();
    if app.editing {
        hints.push(("enter", "keep filter", Action::EditFilter));
        hints.push(("esc", "clear", Action::Close));
    } else {
        if app.details.is_some() || !app.filter_text.is_empty() || app.zoom.is_some() {
            hints.push(("esc", "back", Action::Close));
        }
        if app.selected.is_some() {
            hints.push(("enter", "details", Action::Details));
            hints.push(("x", "signal", Action::Signal(0)));
        }
        hints.extend([
            ("/", "filter", Action::EditFilter),
            ("t", if app.cfg.tree { "flat list" } else { "tree" }, Action::Tree),
            ("z", "zoom", Action::ZoomCycle),
            ("o", "options", Action::Options),
            ("?", "help", Action::Help),
            ("q", "quit", Action::Quit),
        ]);
    }
    let mut x = r.x + 1;
    for (key, label, action) in hints {
        let w = (width(key) + 1 + width(label)) as u16;
        if x + w + 2 > every_x {
            break;
        }
        let mid = buf.text(x, r.y, w, key, Style::fg(t.accent));
        buf.text(mid + 1, r.y, w, label, t.muted());
        app.hits.push((Rect::new(x, r.y, w, 1), action));
        x += w + 3;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::demo::Demo;
    use crate::model::Snapshot;
    use crate::source::Source;
    use crate::term::input::{Event, Key, Mouse};
    use std::sync::Arc;

    fn app(samples: usize) -> App {
        let mut d = Demo::new(Some(1.0));
        let mut app = App::new(Config::default(), Arc::new(Snapshot::empty(d.host())));
        app.demo = true;
        (0..samples).for_each(|_| app.update(Arc::new(d.sample())));
        app
    }

    #[test]
    fn every_size_draws() {
        let mut app = app(60);
        let mut buf = Buffer::new(1, 1);
        for w in (0..40).chain((40..300).step_by(9)) {
            for h in (0..30).chain((30..100).step_by(7)) {
                buf.resize(w, h);
                draw(&mut app, &mut buf);
            }
        }
    }

    #[test]
    fn a_machine_that_reports_nothing_draws() {
        let mut app = App::new(Config::default(), Arc::new(Snapshot::empty(Default::default())));
        let mut buf = Buffer::new(140, 45);
        draw(&mut app, &mut buf);
        app.update(Arc::new(Snapshot { dt: 1.0, ..Snapshot::empty(Default::default()) }));
        draw(&mut app, &mut buf);
    }

    /// Random keys, clicks and sizes must never panic or lose the terminal.
    #[test]
    fn random_input() {
        let mut d = Demo::new(Some(1.0));
        let mut app = app(20);
        let mut seed = 7u64;
        let mut rand = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut buf = Buffer::new(120, 40);
        for i in 0..6000 {
            let key = match rand(14) {
                0 => Key::Up,
                1 => Key::Down,
                2 => Key::Enter,
                3 => Key::Esc,
                4 => Key::Tab,
                5 => Key::PageDown,
                6 => Key::End,
                7 => Key::Backspace,
                // Printable ASCII.
                _ => Key::Char((b' ' + rand(95) as u8) as char),
            };
            let event = match rand(4) {
                0 => {
                    let m = [Mouse::Press, Mouse::ScrollUp, Mouse::ScrollDown][rand(3) as usize];
                    Event::Mouse(m, rand(buf.w as u64 + 5) as u16, rand(buf.h as u64 + 5) as u16)
                }
                _ => Event::Key(key),
            };
            app.event(event);
            if i % 5 == 0 {
                app.update(Arc::new(d.sample()));
            }
            if i % 97 == 0 {
                buf.resize(rand(220) as u16, rand(80) as u16);
            }
            draw(&mut app, &mut buf);
        }
    }

    #[test]
    fn the_important_things_are_on_screen() {
        let mut app = app(30);
        let mut buf = Buffer::new(80, 24);
        draw(&mut app, &mut buf);
        let text: String = (0..24).map(|y| buf.line(y) + "\n").collect();
        for want in ["mtop", "Apple M4 Pro", "CPU", "GPU", "Memory", "Power", "Network", "Processes", "PID"] {
            assert!(text.contains(want), "no {want} in\n{text}");
        }
    }
}
