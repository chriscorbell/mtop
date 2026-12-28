//! The process table and the details of one process.

use super::widgets::*;
use crate::app::{Action, App};
use crate::config::Sort;
use crate::fmt::{self, Base};
use crate::model::{Proc, SPARK};
use crate::table::Row;
use crate::term::buffer::{Buffer, Rect, Style, width};
use crate::theme::Theme;

struct Column {
    sort: Sort,
    title: &'static str,
    w: u16,
}

const fn col(sort: Sort, title: &'static str, w: u16) -> Column {
    Column { sort, title, w }
}

/// In display order. `Name` takes whatever width is left.
const COLUMNS: [Column; 11] = [
    col(Sort::Pid, "PID", 6),
    col(Sort::Name, "Process", 0),
    col(Sort::User, "User", 10),
    col(Sort::Threads, "Thr", 4),
    col(Sort::Time, "Time", 8),
    col(Sort::Cpu, "CPU%", 5),
    col(Sort::Gpu, "GPU%", 5),
    col(Sort::Mem, "Memory", 6),
    col(Sort::Power, "Watts", 5),
    col(Sort::Net, "Net/s", 6),
    col(Sort::Disk, "Disk/s", 6),
];

/// Columns worth giving up name space for, in order of importance, with the
/// name width that must remain.
const PRIORITY: [(Sort, u16); 10] = [
    (Sort::Cpu, 0),
    (Sort::Mem, 8),
    (Sort::Pid, 12),
    (Sort::Gpu, 14),
    (Sort::Power, 16),
    (Sort::Net, 20),
    (Sort::User, 24),
    (Sort::Disk, 26),
    (Sort::Threads, 34),
    (Sort::Time, 40),
];

const SPARK_W: u16 = 5;

struct Plan {
    /// Column and its x range.
    cols: Vec<(&'static Column, u16, u16)>,
    spark: Option<u16>,
}

fn plan(r: Rect, sort: Sort, sparklines: bool) -> Plan {
    let mut chosen = vec![Sort::Name];
    let mut left = r.w;
    let width_of = |s: Sort| COLUMNS.iter().find(|c| c.sort == s).map_or(0, |c| c.w);
    // The sorted column always shows, or its order would make no sense.
    let first = PRIORITY.iter().filter(|(s, _)| *s == sort).map(|(s, _)| (*s, 0));
    let others = PRIORITY.iter().filter(|(s, _)| *s != sort).copied();
    let mut spark = false;
    for (s, keep) in first.chain(others) {
        let need = width_of(s) + 1;
        if left < need + keep {
            continue;
        }
        chosen.push(s);
        left -= need;
        if s == Sort::Power && sparklines && left >= SPARK_W + 1 + 18 {
            spark = true;
            left -= SPARK_W + 1;
        }
    }
    let mut cols = Vec::new();
    let (mut x, mut spark_x) = (r.x, None);
    for c in COLUMNS.iter().filter(|c| chosen.contains(&c.sort)) {
        if c.sort == Sort::Cpu && spark {
            spark_x = Some(x);
            x += SPARK_W + 1;
        }
        let w = if c.sort == Sort::Name { left } else { c.w };
        cols.push((c, x, w));
        x += w + 1;
    }
    Plan { cols, spark: spark_x }
}

pub fn draw(app: &mut App, buf: &mut Buffer, r: Rect) {
    let t = app.theme.clone();
    let shown = app.rows.iter().filter(|r| !r.context).count();
    let total = app.snap.procs.len();
    let count = if shown == total { format!("{total}") } else { format!("{shown} of {total}") };
    let mut subtitle: Spans = vec![(count.into(), t.text())];
    if app.cfg.only_mine {
        subtitle.push(("  only mine".into(), Style::fg(t.accent)));
    }
    let running: u32 = app.snap.procs.iter().map(|p| p.threads).sum();
    subtitle.push((format!("  {running} threads").into(), t.muted()));
    let mut bottom: Spans = Vec::new();
    if app.editing || !app.filter_text.is_empty() {
        let max = r.w.saturating_sub(12) as usize;
        // Keep the end in view while typing.
        let skip = app.filter_text.chars().count().saturating_sub(max);
        let tail: String = app.filter_text.chars().skip(skip).collect();
        bottom.push(("/ ".into(), Style::fg(t.accent).bold()));
        bottom.push((tail.into(), t.text()));
        if app.editing {
            bottom.push(("▏".into(), Style::fg(t.accent)));
        }
    }
    let right = sorter(app, r, &t);
    let inner = frame(buf, r, &t, Frame { title: "Processes", color: t.accent, subtitle, right, bottom });
    if inner.h < 2 {
        return;
    }

    let want = if app.details.is_some() { (inner.h * 45 / 100).clamp(6, 14) } else { 0 };
    let (top, table) = inner.split_top(if inner.h >= want + 4 { want } else { 0 });
    if !top.is_empty() {
        details(app, buf, top);
    }

    let (head, body) = table.split_top(1);
    let list_w = body.w.saturating_sub(1);
    let sort = app.cfg.sort.column();
    let p = plan(Rect { w: list_w, ..body }, sort, app.cfg.sparklines);
    for (c, x, w) in &p.cols {
        let active = c.sort == sort;
        let style = if active { Style::fg(t.accent).bold() } else { t.muted() };
        let arrow = if c.sort.descends() != app.cfg.reverse { "▾" } else { "▴" };
        let label = if active { format!("{}{arrow}", c.title) } else { c.title.to_string() };
        if matches!(c.sort, Sort::Name | Sort::User) {
            buf.text(*x, head.y, *w, &label, style);
        } else {
            // The arrow may use the gap before the column.
            buf.text_right(x + w, head.y, &label, style);
        }
        let click = if active { Action::Reverse } else { Action::SortBy(c.sort) };
        app.hits.push((Rect::new(*x, head.y, *w, 1), click));
    }

    app.proc_area = r;
    if app.page != body.h as usize {
        app.page = body.h as usize;
        app.scroll();
    }
    if app.rows.is_empty() {
        let text = match () {
            _ if !app.ready => "Reading the process list…",
            _ if !app.filter.is_empty() => "Nothing matches that filter",
            _ => "No processes to show",
        };
        buf.text(body.x, body.y, body.w, text, t.muted());
        return;
    }
    let snap = app.snap.clone();
    let end = (app.offset + body.h as usize).min(app.rows.len());
    for (i, row) in app.rows[app.offset..end].iter().enumerate() {
        let y = body.y + i as u16;
        let line = Rect::new(body.x, y, list_w, 1);
        let selected = app.selected == Some(row.pid);
        if selected {
            buf.set_bg(Rect::new(r.x + 1, y, r.w - 2, 1), t.sel_bg);
        }
        draw_row(app, buf, &p, row, &snap.procs[row.index], y, selected, &t);
        app.hits.push((line, Action::Select(row.pid)));
    }
    scrollbar(buf, Rect::new(body.right() - 1, body.y, 1, body.h), app.offset, app.rows.len(), &t);
}

/// Shows what the list is sorted by, with arrows to change it like btop has.
/// Meant for the right end of the title line.
fn sorter<'a>(app: &mut App, r: Rect, t: &Theme) -> Spans<'a> {
    // As wide as the longest name, so the arrows hold still while you click.
    let name = format!(" {:^10} ", app.cfg.sort.key());
    let arrow = Style::fg(t.accent).bold();
    let mut out: Spans = vec![("←".into(), arrow), (name.into(), t.text().bold()), ("→".into(), arrow)];
    if r.w < 32 {
        return Vec::new();
    }
    let x = r.right() - 2 - spans_width(&out);
    app.hits.push((Rect::new(x, r.y, 4, 1), Action::SortNext(false)));
    app.hits.push((Rect::new(r.right() - 6, r.y, 4, 1), Action::SortNext(true)));
    if r.w >= 48 {
        let on = app.cfg.reverse;
        let rest = if on { Style::fg(t.accent) } else { t.muted() };
        out.splice(0..0, [("r".into(), arrow), ("everse".into(), rest), ("  ".into(), rest)]);
        app.hits.push((Rect::new(x - 9, r.y, 7, 1), Action::Reverse));
    }
    out
}

fn scrollbar(buf: &mut Buffer, r: Rect, offset: usize, total: usize, t: &Theme) {
    let page = r.h as usize;
    if total <= page || r.h < 3 {
        return;
    }
    let len = (page * page / total).max(1);
    let at = (offset * (page - len)).div_ceil(total - page).min(page - len);
    for i in 0..r.h {
        let on = (at..at + len).contains(&(i as usize));
        buf.set(r.x, r.y + i, if on { '┃' } else { '│' }, Style::fg(if on { t.faint } else { t.border }));
    }
}

fn draw_row(
    app: &App,
    buf: &mut Buffer,
    plan: &Plan,
    row: &Row,
    p: &Proc,
    y: u16,
    selected: bool,
    t: &Theme,
) {
    let l = &row.load;
    let text = match () {
        _ if selected => Style::fg(t.sel_fg),
        _ if row.context => t.quiet(),
        _ => t.text(),
    };
    let quiet = if selected { t.muted() } else { t.quiet() };
    let cores = app.cfg.cores(&app.snap.host);
    for (c, x, w) in &plan.cols {
        let right = x + w;
        match c.sort {
            Sort::Pid => {
                buf.text_right(right, y, &p.pid.to_string(), quiet);
            }
            Sort::Name => name_cell(app, buf, *x, y, *w, row, p, text, quiet, t),
            Sort::User => {
                let style = if p.info.uid == app.snap.host.uid { t.muted() } else { quiet };
                buf.text_ellipsis(*x, y, *w, &p.info.user, style);
            }
            Sort::Threads => {
                let v = if l.threads == 0 { "·".into() } else { l.threads.to_string() };
                buf.text_right(right, y, &v, quiet);
            }
            Sort::Time => {
                let v = if l.time == 0.0 { "·".into() } else { fmt::cpu_time(l.time) };
                buf.text_right(right, y, &v, quiet);
            }
            Sort::Cpu | Sort::CpuLazy => {
                let shown = l.cpu / cores;
                // The color is about how busy a core is, in either unit.
                let style = if shown < 0.05 { quiet } else { heat(l.cpu, t.cpu.pct(l.cpu), quiet) };
                let x = buf.text_right(right, y, &fmt::percent(shown), style);
                if p.estimated && !row.collapsed && shown >= 0.05 {
                    buf.text_right(x, y, "~", quiet);
                }
            }
            Sort::Gpu => {
                if l.gpu >= 0.05 {
                    buf.text_right(right, y, &fmt::percent(l.gpu), heat(l.gpu, t.gpu.pct(l.gpu), quiet));
                }
            }
            Sort::Mem => {
                // Color by share of the machine; a quarter of it is a lot.
                let share = crate::model::pct(l.mem, app.snap.mem.total);
                let style = if share < 1.0 { text } else { Style::fg(t.mem.pct(share * 4.0)) };
                let v = if l.mem == 0 { "·".into() } else { fmt::short(l.mem as f64, Base::Memory) };
                buf.text_right(right, y, &v, if l.mem == 0 { quiet } else { style });
            }
            Sort::Power => {
                let (v, style) = match l.watts {
                    None => ("·".into(), quiet),
                    Some(w) if w < 0.005 => (String::new(), quiet),
                    Some(w) => (fmt::watts(w), heat(w * 10.0, t.power.at(w / 10.0), quiet)),
                };
                buf.text_right(right, y, &v, style);
            }
            Sort::Net => {
                buf.text_right(right, y, &fmt::rate_cell(l.net), Style::fg(t.down.at(0.6)));
            }
            Sort::Disk => {
                buf.text_right(right, y, &fmt::rate_cell(l.disk), Style::fg(t.read));
            }
        }
    }
    if let Some(x) = plan.spark {
        let value = |back: usize| (back < SPARK).then(|| p.spark[SPARK - 1 - back] as f32);
        spark(buf, x, y, SPARK_W, value, t, &t.cpu, app.cfg.blocks);
    }
}

fn heat(v: f32, color: crate::term::buffer::Color, quiet: Style) -> Style {
    if v < 0.5 { quiet } else { Style::fg(color) }
}

fn name_cell(
    app: &App,
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    row: &Row,
    p: &Proc,
    text: Style,
    quiet: Style,
    t: &Theme,
) {
    let end = x + w;
    let mut x = x;
    if app.cfg.tree {
        // Deep trees would push names out of view, so cap the indent.
        let depth = row.depth.min(w / 4);
        for d in 1..depth {
            if row.guides >> d & 1 == 1 {
                buf.set(x + (d - 1) * 2, y, '│', Style::fg(t.border));
            }
        }
        if depth > 0 {
            x += (depth - 1) * 2;
            buf.text(x, y, end - x, if row.last { "└ " } else { "├ " }, Style::fg(t.border));
            x += 2;
        }
        if row.has_children {
            buf.text(x, y, end - x, if row.collapsed { "▸ " } else { "▾ " }, Style::fg(t.accent));
            x += 2;
        }
    }
    let room = end.saturating_sub(x);
    let mut x = buf.text_ellipsis(x, y, room, &p.info.name, text);
    if p.info.translated && x + 7 < end {
        x = buf.text(x + 1, y, 6, "intel", Style::fg(t.warn));
    }
    if app.cfg.show_args && x + 6 < end {
        // What was typed after the program's own name.
        let args = arguments(&p.info.args, &p.info.path);
        buf.text_ellipsis(x + 2, y, end - x - 2, args, quiet);
    }
}

/// The command line without its first word, which repeats the program name.
/// Paths like ".../Google Chrome" contain spaces, so match the path first.
fn arguments<'a>(args: &'a str, path: &str) -> &'a str {
    if !path.is_empty()
        && let Some(rest) = args.strip_prefix(path)
    {
        return rest.trim_start();
    }
    args.split_once(' ').map_or("", |(_, rest)| rest.trim_start())
}

fn details(app: &App, buf: &mut Buffer, r: Rect) {
    let (t, s) = (&app.theme, &app.snap);
    let Some(p) = app.details.and_then(|pid| s.procs.iter().find(|p| p.pid == pid)) else { return };
    let (r, rule) = r.split_top(r.h - 1);
    for x in rule.x..rule.right() {
        buf.set(x, rule.y, '─', Style::fg(t.border));
    }

    // Heading, command, then facts on the left and graphs on the right.
    let mut x = buf.text_ellipsis(r.x, r.y, r.w, &p.info.name, Style::fg(t.accent).bold());
    let parent = s
        .procs
        .iter()
        .find(|q| q.pid == p.ppid)
        .map_or(String::new(), |q| format!("  from {} {}", q.info.name, q.pid));
    let bits = [
        format!("  {}", p.pid),
        format!("  {}", p.state.label()),
        if crate::control::in_background(p.pid) { "  background".into() } else { String::new() },
        if p.info.translated { "  Intel, via Rosetta".into() } else { String::new() },
        parent,
    ];
    for b in &bits {
        if x + width(b) as u16 <= r.right() {
            x = buf.text(x, r.y, r.right() - x, b, t.muted());
        }
    }
    let command = if p.info.args.is_empty() { &p.info.path } else { &p.info.args };
    buf.text_ellipsis(r.x, r.y + 1, r.w, command, t.quiet());

    let body = Rect::new(r.x, r.y + 2, r.w, r.h.saturating_sub(2));
    let graphs_w = if body.w >= 72 { body.w * 38 / 100 } else { 0 };
    let (left, right) = body.split_left(body.w - graphs_w);
    let left = Rect { w: left.w.saturating_sub(if graphs_w > 0 { 2 } else { 0 }), ..left };

    if p.limited {
        let note = if p.estimated {
            "An estimate: macOS counts it together with its helpers."
        } else {
            "Another user's process. sudo mtop shows more."
        };
        buf.text_ellipsis(left.x, left.y, left.w, note, t.quiet());
    }
    let left = if p.limited { left.split_top(1).1 } else { left };
    let some = |cond: bool, name: &'static str, v: String| cond.then_some((name, v));
    let since = s.wall.saturating_sub(p.info.start / 1_000_000);
    let facts: Vec<(&str, String)> = [
        some(true, "CPU", format!("{}%", fmt::percent(p.cpu / app.cfg.cores(&s.host)))),
        some(true, "Memory", fmt::mem(p.mem)),
        some(p.watts.is_some(), "Power", format!("{} W", fmt::watts(p.watts.unwrap_or(0.0)))),
        some(!p.limited, "Memory peak", fmt::mem(p.mem_peak)),
        some(true, "GPU", format!("{}%", fmt::percent(p.gpu))),
        some(!p.limited, "Threads", p.threads.to_string()),
        some(p.cpu_time > 0.0, "CPU time", fmt::cpu_time(p.cpu_time)),
        some(p.info.start > 0, "Running for", fmt::duration(since)),
        some(p.gpu_watts >= 0.005, "GPU power", format!("{} W", fmt::watts(p.gpu_watts))),
        some(p.ane_watts >= 0.005, "Neural power", format!("{} W", fmt::watts(p.ane_watts))),
        some(p.disk_read_total > 0, "Disk read", fmt::storage(p.disk_read_total)),
        some(p.disk_write_total > 0, "Disk written", fmt::storage(p.disk_write_total)),
        some(
            p.fast_core_pct.is_some(),
            fast_core_label(app),
            format!("{:.0}%", p.fast_core_pct.unwrap_or(0.0)),
        ),
        some(p.ipc.is_some(), "Instr/cycle", format!("{:.2}", p.ipc.unwrap_or(0.0))),
        some(true, "User", p.info.user.clone()),
        some(true, "Nice", p.nice.to_string()),
        some(p.energy_j > 0.0, "CPU energy", energy(p.energy_j)),
        some(p.neural > 0, "Neural memory", fmt::mem(p.neural)),
        some(!p.limited, "Resident", fmt::mem(p.rss)),
    ]
    .into_iter()
    .flatten()
    .collect();
    let conns: Vec<_> = s.conns.iter().filter(|c| c.pid == p.pid).collect();
    let facts_h = (facts.len() as u16).div_ceil(2).min(left.h);
    let half = left.w.saturating_sub(3) / 2;
    for (i, (name, v)) in facts.iter().enumerate() {
        let (cx, cy) = (i as u16 % 2, i as u16 / 2);
        if cy >= facts_h {
            break;
        }
        let (x, y) = (left.x + cx * (half + 3), left.y + cy);
        let vx = buf.text_right(x + half, y, v, t.text());
        buf.text(x, y, vx.saturating_sub(x + 1), name, t.muted());
    }
    // Open connections, busiest first, in any rows left over.
    let mut conns = conns;
    conns.sort_by_key(|c| std::cmp::Reverse(c.rx + c.tx));
    let rest = left.split_top(facts_h).1;
    for (i, c) in conns.iter().take(rest.h as usize).enumerate() {
        let y = rest.y + i as u16;
        let total = format!(
            "↓{} ↑{}",
            fmt::short(c.rx as f64, Base::Storage),
            fmt::short(c.tx as f64, Base::Storage)
        );
        let x = buf.text_right(rest.right(), y, &total, t.muted());
        let x0 = buf.text(rest.x, y, 4, c.proto, t.quiet());
        buf.text_ellipsis(x0 + 1, y, x.saturating_sub(x0 + 2), &c.remote, t.text());
    }

    let Some(h) = app.hist.proc.as_ref().filter(|h| h.pid == p.pid) else { return };
    if right.is_empty() || right.h < 2 {
        return;
    }
    let graph_at = |buf: &mut Buffer, r: Rect, name: &str, data, scale: f32, ramp, label: String| {
        buf.text(r.x, r.y, r.w, name, t.muted());
        buf.text_right(r.right(), r.y, &label, t.quiet());
        let area = Rect { y: r.y + 1, h: r.h - 1, ..r };
        graph(buf, area, t, Graph { data, max: scale, ramp, blocks: app.cfg.blocks, down: false });
    };
    let n = right.w as usize * 2;
    // Rounded in the unit it's shown in.
    let cores = app.cfg.cores(&app.snap.host);
    let cpu_top = nice_ceil((h.cpu.max(n).max(10.0) / cores).max(1.0));
    let split = right.h >= 6;
    let (a, b) = right.split_top(if split { right.h / 2 } else { right.h });
    graph_at(buf, a, "CPU", &h.cpu, cpu_top * cores, &t.cpu, format!("0 to {cpu_top:.0}%"));
    if split {
        if h.gpu.max(n) > 0.5 {
            let scale = nice_ceil(h.gpu.max(n).max(10.0));
            graph_at(buf, b, "GPU", &h.gpu, scale, &t.gpu, format!("0 to {scale:.0}%"));
        } else {
            let peak = h.mem.max(n);
            graph_at(
                buf,
                b,
                "Memory",
                &h.mem,
                peak * 1.25,
                &t.mem,
                format!("highest {}", fmt::mem(peak as u64)),
            );
        }
    }
}

fn fast_core_label(app: &App) -> &'static str {
    match app.snap.host.clusters.iter().max_by_key(|c| c.max_mhz).map(|c| c.letter()) {
        Some('S') => "Super cores",
        _ => "P cores",
    }
}

/// Joules mean little to most people; watt-hours are what batteries hold.
fn energy(joules: f64) -> String {
    let wh = joules / 3600.0;
    if wh >= 1.0 { format!("{wh:.1} Wh") } else { format!("{:.0} mWh", wh * 1000.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_adapt_and_never_overflow() {
        for w in 10..220 {
            for sort in Sort::ALL {
                let sort = sort.column();
                let p = plan(Rect::new(3, 0, w, 10), sort, true);
                let (_, x, cw) = p.cols.last().unwrap();
                assert!(x + cw <= 3 + w + 1, "{w} {sort:?}");
                let has = |s: Sort| p.cols.iter().any(|(c, _, _)| c.sort == s);
                assert!(has(Sort::Name));
                assert!(w < 20 || has(sort), "{w} {sort:?}");
            }
        }
        let wide = plan(Rect::new(0, 0, 160, 10), Sort::Cpu, true);
        assert_eq!(wide.cols.len(), COLUMNS.len());
        assert!(wide.spark.is_some());
    }

    #[test]
    fn argument_text() {
        assert_eq!(arguments("/A B/C --x 1", "/A B/C"), "--x 1");
        assert_eq!(arguments("node server.js", "/usr/bin/node"), "server.js");
        assert_eq!(arguments("top", ""), "");
    }
}
