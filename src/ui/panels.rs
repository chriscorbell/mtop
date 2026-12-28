//! Every panel except the process list.

use super::widgets::*;
use crate::app::{Action, App};
use crate::config::Panel;
use crate::fmt;
use crate::model::*;
use crate::term::buffer::{Buffer, Color, Rect, Style, width};
use crate::theme::Theme;

fn graph_of<'a>(
    app: &'a App,
    data: &'a crate::history::Series,
    max: f32,
    ramp: &'a crate::theme::Ramp,
) -> Graph<'a> {
    Graph { data, max, ramp, blocks: app.cfg.blocks, down: false }
}

/// A label on the left and a value on the right of one row.
fn pair(buf: &mut Buffer, r: Rect, row: u16, label: &str, value: &str, t: &Theme) {
    if row >= r.h {
        return;
    }
    let y = r.y + row;
    let x = r.right() - (width(value) as u16).min(r.w);
    buf.text_ellipsis(x, y, r.right() - x, value, t.text());
    buf.text_ellipsis(r.x, y, x.saturating_sub(r.x + 1), label, t.muted());
}

/// The first of several ways to say something that fits next to a label.
fn fitting(w: u16, label: &str, mut ways: Vec<String>) -> String {
    let at = ways.iter().position(|s| width(label) + 1 + width(s) <= w as usize);
    ways.swap_remove(at.unwrap_or(ways.len() - 1))
}

/// A label, a bar and a value on one row.
fn bar(
    buf: &mut Buffer,
    r: Rect,
    row: u16,
    label: &str,
    label_w: u16,
    value: &str,
    value_w: u16,
    frac: f32,
    ramp: &crate::theme::Ramp,
    t: &Theme,
) {
    if row >= r.h {
        return;
    }
    let y = r.y + row;
    buf.text(r.x, y, label_w, label, t.muted());
    buf.text_right(r.right(), y, value, t.text());
    let w = r.w.saturating_sub(label_w + value_w + 2);
    if w >= 8 {
        meter(buf, r.x + label_w + 1, y, w, frac, ramp.at(frac.max(0.25)), t);
    }
}

/// The height at which a panel shows everything but larger graphs.
pub fn wanted_height(app: &App, p: Panel, w: u16) -> u16 {
    let s = &app.snap;
    let rows = match p {
        Panel::Mem => 1 + if w >= 50 { 2 } else { 4 } + s.mem.read_bw.is_some() as u16,
        Panel::Power => {
            let facts = s.battery.is_some() as u16 * 2
                + !s.thermal.fans.is_empty() as u16
                + s.thermal.cpu.is_some() as u16;
            1 + if w >= 52 { 2 } else { 3 } + facts
        }
        Panel::Net => 5,
        Panel::Disk => volumes(s).len() as u16 * 2,
        Panel::Cpu | Panel::Gpu | Panel::Proc => 10,
    };
    rows + 2
}

pub fn cpu(app: &App, buf: &mut Buffer, r: Rect) {
    let (t, s) = (&app.theme, &app.snap);
    let c = &s.cpu;
    let mut right: Spans = vec![(format!("{:.0}%", c.total).into(), Style::fg(t.cpu.pct(c.total)).bold())];
    if let Some(temp) = s.thermal.cpu {
        right.push((
            format!("  {}", fmt::temp(temp, app.cfg.fahrenheit)).into(),
            Style::fg(t.temp.at((temp - 40.0) / 60.0)),
        ));
    }
    if let Some(w) = s.power.cpu {
        let approx = if s.power.cpu_estimated { "~" } else { "" };
        right.push((format!("  {approx}{} W", fmt::watts(w)).into(), t.muted()));
    }
    let bottom: Spans = vec![
        (format!("user {:.0}%  system {:.0}%", c.user, c.system).into(), t.muted()),
        (format!("  load {:.2} {:.2} {:.2}", c.load[0], c.load[1], c.load[2]).into(), t.muted()),
    ];
    let inner =
        frame(buf, r, t, Frame { title: "CPU", color: t.cpu.at(0.0), subtitle: vec![], right, bottom });
    if inner.is_empty() {
        return;
    }
    let cores_w = cores(app, buf, inner);
    let graph_w = inner.w.saturating_sub(if cores_w > 0 { cores_w + 2 } else { 0 });
    graph(buf, Rect { w: graph_w, ..inner }, t, graph_of(app, &app.hist.cpu, 100.0, &t.cpu));
}

/// Per-core graphs against the right edge, grouped by cluster. Returns the
/// width used, which is 0 when there's no room.
fn cores(app: &App, buf: &mut Buffer, r: Rect) -> u16 {
    let (t, s) = (&app.theme, &app.snap);
    let clusters = &s.host.clusters;
    if clusters.is_empty() || s.cpu.cores.is_empty() {
        return 0;
    }
    // Split clusters over columns, each under its own heading.
    struct Item {
        col: u16,
        row: u16,
        cluster: usize,
        core: Option<usize>,
    }
    let mut items: Vec<Item> = Vec::new();
    let (mut col, mut row) = (0u16, 0u16);
    for (i, c) in clusters.iter().enumerate() {
        let need = c.cores.len() as u16 + 1;
        if row > 0 && row + need > r.h {
            (col, row) = (col + 1, 0);
        }
        items.push(Item { col, row, cluster: i, core: None });
        row += 1;
        for core in &c.cores {
            if row >= r.h {
                (col, row) = (col + 1, 0);
            }
            items.push(Item { col, row, cluster: i, core: Some(*core) });
            row += 1;
        }
    }
    let cols = col + 1;
    let budget = (r.w as u32 * 62 / 100) as u16;
    // "12 ⣀⣀⣀⣀ 100%"
    let fixed = 2 + 1 + 1 + 4;
    let fits = |spark: u16| cols * (fixed + spark) + (cols - 1) * 2 <= budget;
    let Some(spark_w) = (3..=12).rev().find(|w| fits(*w)) else {
        return core_strips(app, buf, r, budget);
    };
    let w = fixed + spark_w;
    let total = cols * w + (cols - 1) * 2;
    let x0 = r.right() - total;
    for i in items {
        let (x, y) = (x0 + i.col * (w + 2), r.y + i.row);
        match i.core {
            None => {
                let clock = s.cpu.cluster_mhz.get(i.cluster).copied().unwrap_or(0);
                let left =
                    if clock > 0 { buf.text_right(x + w, y, &fmt::ghz(clock), t.text()) } else { x + w + 1 };
                let c = &clusters[i.cluster];
                let room = left.saturating_sub(x + 1);
                let names = [c.kind.clone(), format!("{} cores", c.letter()), c.letter().to_string()];
                let name = names.iter().find(|n| width(n) as u16 <= room);
                buf.text(x, y, room, name.map_or("", String::as_str), t.muted());
            }
            Some(n) => {
                let Some(core) = s.cpu.cores.get(n) else { continue };
                buf.text_right(x + 2, y, &n.to_string(), t.quiet());
                let h = app.hist.cores.get(n);
                spark(buf, x + 3, y, spark_w, |b| h?.back(b), t, &t.cpu, app.cfg.blocks);
                let style = if core.usage < 0.5 { t.quiet() } else { Style::fg(t.cpu.pct(core.usage)) };
                buf.text_right(x + w, y, &format!("{:.0}%", core.usage), style);
            }
        }
    }
    total
}

/// One line per cluster with a single bar for each core, for big chips in
/// small panels.
fn core_strips(app: &App, buf: &mut Buffer, r: Rect, budget: u16) -> u16 {
    let (t, s) = (&app.theme, &app.snap);
    let most = s.host.clusters.iter().map(|c| c.cores.len()).max().unwrap_or(0) as u16;
    // "P ▁▂▃▄▅▆ 100%"
    let w = 2 + most + 5;
    if w > budget {
        return 0;
    }
    let x0 = r.right() - w;
    for (i, c) in s.host.clusters.iter().enumerate().take(r.h as usize) {
        let y = r.y + i as u16;
        buf.text(x0, y, 1, &c.letter().to_string(), t.muted());
        let mut sum = 0.0;
        for (k, core) in c.cores.iter().enumerate() {
            let usage = s.cpu.cores.get(*core).map_or(0.0, |c| c.usage);
            sum += usage;
            let now = |back| (back == 0).then_some(usage);
            spark(buf, x0 + 2 + k as u16, y, 1, now, t, &t.cpu, true);
        }
        let avg = sum / c.cores.len().max(1) as f32;
        buf.text_right(x0 + w, y, &format!("{avg:.0}%"), Style::fg(t.cpu.pct(avg)));
    }
    w
}

pub fn gpu(app: &App, buf: &mut Buffer, r: Rect) {
    let (t, s) = (&app.theme, &app.snap);
    let g = &s.gpu;
    let mut right: Spans = Vec::new();
    if g.available {
        right.push((format!("{:.0}%", g.usage).into(), Style::fg(t.gpu.pct(g.usage)).bold()));
    }
    if let Some(temp) = s.thermal.gpu {
        right.push((
            format!("  {}", fmt::temp(temp, app.cfg.fahrenheit)).into(),
            Style::fg(t.temp.at((temp - 40.0) / 60.0)),
        ));
    }
    if let Some(w) = s.power.gpu {
        right.push((format!("  {} W", fmt::watts(w)).into(), t.muted()));
    }
    if g.mhz > 0 {
        right.push((format!("  {}", fmt::ghz(g.mhz)).into(), t.muted()));
    }
    let bottom: Spans = vec![(format!("render {:.0}%  tiler {:.0}%", g.renderer, g.tiler).into(), t.muted())];
    let inner =
        frame(buf, r, t, Frame { title: "GPU", color: t.gpu.at(1.0), subtitle: vec![], right, bottom });
    if inner.is_empty() {
        return;
    }
    if !g.available {
        buf.text(inner.x, inner.y, inner.w, "macOS isn't reporting a GPU here", t.muted());
        return;
    }
    // Rows under the graph, as long as the graph keeps three.
    let rows = inner.h.saturating_sub(3).min(2);
    let (top, rest) = inner.split_top(inner.h - rows);
    graph(buf, top, t, graph_of(app, &app.hist.gpu, 100.0, &t.gpu));
    let frac = pct(g.mem_used, s.mem.total) / 100.0;
    bar(buf, rest, 0, "Memory", 6, &fmt::mem(g.mem_used), 8, frac, &t.gpu, t);
    pair(buf, rest, 1, "Neural Engine", &ane_text(&s.ane), t);
}

fn ane_text(a: &Ane) -> String {
    let watts = a.watts.map(|w| format!("{} W", fmt::watts(w)));
    let traffic = a.bandwidth.map(|b| if b < 1e8 { "idle".into() } else { fmt::rate(b, false) });
    match (watts, traffic) {
        (Some(w), Some(b)) if b != "idle" => format!("{w}  {b}"),
        (Some(w), _) => w,
        (None, Some(b)) => b,
        (None, None) => "not reported".into(),
    }
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

/// Colored squares with a name and a value each, in as many columns as fit.
/// Returns the number of rows used.
fn legend(buf: &mut Buffer, r: Rect, items: &[(&str, String, Color)], min_w: u16, t: &Theme) -> u16 {
    let n = items.len() as u16;
    if n == 0 || r.is_empty() {
        return 0;
    }
    let cols = ((r.w + 3) / (min_w + 3)).clamp(1, n);
    let cell_w = (r.w - (cols - 1) * 3) / cols;
    for (i, (name, value, color)) in items.iter().enumerate() {
        let (cx, cy) = (i as u16 % cols, i as u16 / cols);
        if cy >= r.h {
            break;
        }
        let x = r.x + cx * (cell_w + 3);
        buf.set(x, r.y + cy, '■', Style::fg(*color));
        pair(buf, Rect::new(x + 2, r.y + cy, cell_w.saturating_sub(2), 1), 0, name, value, t);
    }
    n.div_ceil(cols).min(r.h)
}

pub fn memory(app: &App, buf: &mut Buffer, r: Rect) {
    let (t, m) = (&app.theme, &app.snap.mem);
    let used = m.used_pct();
    let right: Spans = vec![
        (format!("{used:.0}%").into(), Style::fg(t.mem.pct(used)).bold()),
        (format!("  {:.1} of {:.0} GB", gb(m.used), gb(m.total)).into(), t.muted()),
    ];
    let color = match m.pressure {
        Pressure::Normal => t.dim,
        Pressure::Warning => t.warn,
        Pressure::Critical => t.bad,
    };
    let mut bottom: Spans = vec![(format!("pressure {}", m.pressure.label()).into(), Style::fg(color))];
    if m.swap_total > 0 {
        bottom.push((format!("  swap {}", fmt::mem(m.swap_used)).into(), t.muted()));
        let moving = m.swap_in + m.swap_out;
        if moving > 0.0 {
            bottom.push((format!("  {}", fmt::rate(moving, false)).into(), Style::fg(t.warn)));
        }
    }
    let inner =
        frame(buf, r, t, Frame { title: "Memory", color: t.mem.at(0.0), subtitle: vec![], right, bottom });
    if inner.is_empty() {
        return;
    }
    let parts = [("App", m.app), ("Wired", m.wired), ("Compressed", m.compressed), ("Cached", m.cached)];
    let frac = |v: u64| pct(v, m.total) / 100.0;
    let bars: Vec<_> = parts.iter().zip(t.segments).map(|((_, v), c)| (frac(*v), c)).collect();
    segments(buf, inner.x, inner.y, inner.w, &bars, t);

    let (_, rest) = inner.split_top(1);
    let items: Vec<_> = parts.iter().zip(t.segments).map(|((n, v), c)| (*n, fmt::mem(*v), c)).collect();
    let used = legend(buf, rest, &items, if rest.w >= 90 { 19 } else { 21 }, t);
    let (_, mut rest) = rest.split_top(used);
    if let (Some(rd), Some(wr)) = (m.read_bw, m.write_bw)
        && rest.h >= 1
    {
        let bw = |b: f64| if b < 1e9 { "<1".into() } else { format!("~{:.0}", b / 1e9) };
        let (rd, wr) = (bw(rd), bw(wr));
        let long = format!("read {rd}  write {wr} GB/s");
        let value = if rest.w as usize >= width(&long) + 10 { long } else { format!("R {rd} W {wr} GB/s") };
        pair(buf, rest, 0, "Bandwidth", &value, t);
        rest = rest.split_top(1).1;
    }
    if rest.h >= 2 {
        graph(buf, rest, t, graph_of(app, &app.hist.mem, 100.0, &t.mem));
    }
}

pub fn power(app: &App, buf: &mut Buffer, r: Rect) {
    let (t, s) = (&app.theme, &app.snap);
    let p = &s.power;
    let mut right: Spans = Vec::new();
    if let Some(w) = p.system {
        right.push((format!("{} W", fmt::watts(w)).into(), Style::fg(t.power.at(0.0)).bold()));
    }
    let level = s.thermal.level;
    let color = match level {
        ThermalLevel::Nominal => t.dim,
        ThermalLevel::Fair => t.warn,
        _ => t.bad,
    };
    let bottom: Spans = vec![(format!("thermal {}", level.label()).into(), Style::fg(color))];
    let inner =
        frame(buf, r, t, Frame { title: "Power", color: t.power.at(0.0), subtitle: vec![], right, bottom });
    if inner.is_empty() {
        return;
    }

    let known =
        p.cpu.unwrap_or(0.0) + p.gpu.unwrap_or(0.0) + s.ane.watts.unwrap_or(0.0) + p.dram.unwrap_or(0.0);
    let rest = p.system.map(|w| (w - known).max(0.0));
    let named = [("CPU", p.cpu), ("GPU", p.gpu), ("ANE", s.ane.watts), ("DRAM", p.dram), ("Rest", rest)];
    let colors = [t.cpu.at(0.0), t.gpu.at(1.0), t.gpu.at(0.0), t.mem.at(0.0), t.faint];
    let rails: Vec<_> = named.into_iter().zip(colors).filter_map(|((n, w), c)| Some((n, w?, c))).collect();

    let mut facts: Vec<(&str, Vec<String>)> = Vec::new();
    if let Some(b) = &s.battery {
        facts.push(("Battery", battery_text(b)));
    }
    if !s.thermal.fans.is_empty() {
        let rpm: Vec<String> = s.thermal.fans.iter().map(|f| format!("{:.0}", f.rpm)).collect();
        let off = s.thermal.fans.iter().all(|f| f.rpm < 1.0);
        facts.push(("Fans", vec![if off { "off".into() } else { format!("{} rpm", rpm.join("  ")) }]));
    }
    let deg = |c: Option<f32>| c.map(|c| fmt::temp(c, app.cfg.fahrenheit));
    let hot: Vec<String> = [("CPU", s.thermal.cpu_max), ("GPU", s.thermal.gpu_max), ("SSD", s.thermal.ssd)]
        .into_iter()
        .filter_map(|(n, c)| Some(format!("{n} {}", deg(c)?)))
        .collect();
    if !hot.is_empty() {
        let mut ways = vec![hot.join("  ")];
        ways.extend((1..=hot.len()).rev().map(|n| hot[..n].join(" ").replace("°C", "°").replace("°F", "°")));
        facts.push(("Hottest", ways));
    }
    if let Some(b) = &s.battery {
        let health = format!("{:.0}%", b.health);
        facts.push(("Battery health", vec![format!("{health}  {} cycles", b.cycles), health]));
    }
    if let Some(w) = p.adapter.filter(|w| *w > 0.5) {
        let of =
            s.battery.as_ref().and_then(|b| b.adapter_watts).map_or(String::new(), |a| format!(" of {a}"));
        facts
            .push(("From charger", vec![format!("{}{of} W", fmt::watts(w)), format!("{} W", fmt::watts(w))]));
    }
    let facts: Vec<_> = facts.into_iter().map(|(n, ways)| (n, fitting(inner.w, n, ways))).collect();

    if rails.is_empty() {
        // A virtual machine, most likely.
        let body = inner.split_top(1).1;
        buf.text_ellipsis(inner.x, inner.y, inner.w, "Power isn't reported on this Mac", t.muted());
        for (row, (name, v)) in facts.iter().enumerate().take(body.h as usize) {
            pair(buf, body, row as u16, name, v, t);
        }
        return;
    }

    // One bar for everything, as long as the draw compares to its recent peak.
    let scale = nice_ceil(app.hist.power.max(600).max(p.system.unwrap_or(known)).max(5.0));
    let min_w = 14;
    let cols = ((inner.w + 3) / (min_w + 3)).clamp(1, rails.len().max(1) as u16);
    let rows = 1 + (rails.len() as u16).div_ceil(cols) + facts.len() as u16;
    let graph_h = if inner.h >= rows + 2 { inner.h - rows } else { 0 };
    let (top, body) = inner.split_top(graph_h);
    graph(buf, top, t, graph_of(app, &app.hist.power, scale, &t.power));
    let parts: Vec<_> = rails.iter().map(|(_, w, c)| (w / scale, *c)).collect();
    segments(buf, body.x, body.y, body.w, &parts, t);
    let body = body.split_top(1).1;
    let items: Vec<_> = rails
        .iter()
        .map(|(n, w, c)| {
            let about = if *n == "CPU" && p.cpu_estimated { "~" } else { "" };
            (*n, format!("{about}{} W", fmt::watts(*w)), *c)
        })
        .collect();
    let body = body.split_top(legend(buf, body, &items, min_w, t)).1;
    for (row, (name, v)) in facts.iter().enumerate().take(body.h as usize) {
        pair(buf, body, row as u16, name, v, t);
    }
}

/// Longest first.
fn battery_text(b: &Battery) -> Vec<String> {
    let left = |m: Option<u32>, what| m.map(|m| format!("{} {what}", fmt::duration(m as u64 * 60)));
    let (sign, left) = match b.state {
        BatteryState::Charging => ('+', left(b.minutes_left, "to full")),
        BatteryState::Discharging => ('-', left(b.minutes_left, "left")),
        BatteryState::Idle => return vec![format!("{:.0}% not charging", b.percent)],
    };
    let percent = format!("{:.0}%", b.percent);
    let flow = format!("{percent} {sign}{} W", fmt::watts(b.watts.abs()));
    match left {
        Some(l) => vec![format!("{flow}  {l}"), format!("{flow} {l}"), format!("{percent} {l}"), percent],
        None => vec![flow, percent],
    }
}

pub fn network(app: &mut App, buf: &mut Buffer, r: Rect) {
    let t = app.theme.clone();
    let snap = app.snap.clone();
    let Some(at) = app.net_index() else {
        let f = Frame {
            title: "Network",
            color: t.down.at(0.5),
            subtitle: vec![],
            right: vec![],
            bottom: vec![],
        };
        let inner = frame(buf, r, &t, f);
        buf.text(inner.x, inner.y, inner.w, "No active interfaces", t.muted());
        return;
    };
    let n = &snap.nets[at];
    let bits = app.cfg.bits;
    let name = if n.label.is_empty() || n.label == n.name {
        n.name.clone()
    } else {
        format!("{} {}", n.label, n.name)
    };
    let right: Spans = if snap.nets.len() > 1 {
        vec![("i ".into(), Style::fg(t.accent)), (name.into(), t.text())]
    } else {
        vec![(name.into(), t.text())]
    };
    let mut bottom: Spans = Vec::new();
    if let Some(a) = &n.addr {
        bottom.push((a.as_str().into(), t.muted()));
    }
    if !n.up {
        bottom.push(("  down".into(), Style::fg(t.warn)));
    }
    let inner =
        frame(buf, r, &t, Frame { title: "Network", color: t.down.at(0.5), subtitle: vec![], right, bottom });
    if snap.nets.len() > 1 {
        app.hits.push((Rect::new(r.x + r.w / 2, r.y, r.w - r.w / 2, 1), Action::NextNet(true)));
    }
    let Some(h) = app.hist.nets.get(&n.name) else { return };
    if inner.is_empty() {
        return;
    }

    // Other interfaces, when there's a whole screen to fill.
    let others = if inner.h >= 20 { (snap.nets.len() as u16 + 1).min(inner.h / 3) } else { 0 };
    let (inner, list) = inner.split_top(inner.h - others);
    let shown = others.saturating_sub(1) as usize;
    let name_w = snap.nets.iter().take(shown).map(|n| width(&n.name) as u16).max().unwrap_or(0).min(10);
    for (i, n) in snap.nets.iter().enumerate().take(shown) {
        let (y, end) = (list.y + 1 + i as u16, list.right());
        let style = if i == at { Style::fg(t.accent) } else { t.text() };
        buf.text_ellipsis(list.x, y, name_w, &n.name, style);
        let x = list.x + name_w + 1;
        let addr = n.addr.as_deref().unwrap_or("");
        if list.w >= 90 {
            buf.text_ellipsis(x, y, 18, &n.label, t.muted());
            buf.text_ellipsis(x + 19, y, 26, addr, t.muted());
            let rates = format!("↓ {}  ↑ {}", fmt::rate(n.rx, bits), fmt::rate(n.tx, bits));
            buf.text_right(end, y, &rates, t.text());
        } else {
            // The address tells interfaces apart best, and the label gets
            // whatever is left.
            let from = end - (width(addr) as u16).min(end.saturating_sub(x));
            buf.text_ellipsis(from, y, end - from, addr, t.muted());
            let room = (from + addr.is_empty() as u16).saturating_sub(x + 1);
            if room >= 4 {
                buf.text_ellipsis(x, y, room, &n.label, t.muted());
            }
        }
    }

    // Down grows up from the middle, up hangs below it, each on its own scale.
    let top_h = inner.h.div_ceil(2);
    let (top, bot) = inner.split_top(top_h);
    let one = |buf: &mut Buffer,
               r: Rect,
               data: &crate::history::Series,
               ramp,
               down,
               arrow: &str,
               now: f64,
               total: u64,
               peak: f64| {
        if r.is_empty() {
            return;
        }
        let y = if down { r.bottom() - 1 } else { r.y };
        // Text sits over the graph's quiet end, so give it its own row if we can.
        let area = match (r.h, down) {
            (1, _) => Rect { x: r.x + r.w / 2, w: r.w - r.w / 2, ..r },
            (_, false) => Rect { y: r.y + 1, h: r.h - 1, ..r },
            (_, true) => Rect { h: r.h - 1, ..r },
        };
        let scale = nice_ceil(data.max(area.w as usize * 2).max(10_000.0));
        graph(buf, area, &t, Graph { data, max: scale, ramp, blocks: app.cfg.blocks, down });
        let x = buf.text(r.x, y, 2, arrow, Style::fg(ramp.at(1.0)));
        let x = buf.text(x + 1, y, r.right().saturating_sub(x + 1), &fmt::rate(now, bits), t.text().bold());
        if r.h > 1 {
            let more = [
                format!("total {}  peak {}", fmt::storage(total), fmt::rate(peak, bits)),
                format!("total {}", fmt::storage(total)),
            ];
            if let Some(m) = more.iter().find(|m| x + 2 + width(m) as u16 <= r.right()) {
                buf.text_right(r.right(), y, m, t.muted());
            }
        }
    };
    one(buf, top, &h.rx, &t.down, false, "↓", n.rx, n.rx_total, h.rx_peak);
    one(buf, bot, &h.tx, &t.up, true, "↑", n.tx, n.tx_total, h.tx_peak);
}

/// Volumes with a name for display. Shares of one file server all report the
/// same size, so those become a single entry.
fn volumes(s: &Snapshot) -> Vec<(String, &Volume)> {
    let mut out: Vec<(String, &Volume, usize)> = Vec::new();
    for v in &s.volumes {
        let same = |o: &&mut (String, &Volume, usize)| {
            v.network && o.1.network && (o.1.total, o.1.free) == (v.total, v.free)
        };
        match out.iter_mut().find(same) {
            Some(o) => o.2 += 1,
            None => out.push((v.name.clone(), v, 0)),
        }
    }
    out.into_iter()
        .map(|(name, v, more)| (if more > 0 { format!("{name} and {more} more") } else { name }, v))
        .collect()
}

pub fn disks(app: &App, buf: &mut Buffer, r: Rect) {
    let (t, s) = (&app.theme, &app.snap);
    let read: f64 = s.disks.iter().map(|d| d.read).sum();
    let write: f64 = s.disks.iter().map(|d| d.write).sum();
    let ops: f64 = s.disks.iter().map(|d| d.read_ops + d.write_ops).sum();
    let right: Spans = vec![
        ("R ".into(), Style::fg(t.read)),
        (fmt::rate(read, false).into(), t.text()),
        ("  W ".into(), Style::fg(t.write)),
        (fmt::rate(write, false).into(), t.text()),
    ];
    let bottom: Spans = vec![(format!("{ops:.0} IOPS").into(), t.muted())];
    let inner = frame(buf, r, t, Frame { title: "Disks", color: t.read, subtitle: vec![], right, bottom });
    if inner.is_empty() {
        return;
    }
    // Two rows each when there's room, otherwise one.
    let volumes = volumes(s);
    let n = volumes.len() as u16;
    let tall = n * 2 <= inner.h;
    let mut y = inner.y;
    for (name, v) in &volumes {
        if y >= inner.bottom() {
            break;
        }
        let used = v.used_pct();
        let color = t.cpu.pct((used - 40.0) / 60.0 * 100.0);
        let short = format!("{} free", fmt::storage(v.free));
        if tall {
            let long = format!("{short} of {}", fmt::storage(v.total));
            let size = if width(&long) + 9 <= inner.w as usize { long } else { short };
            let x = buf.text_right(inner.right(), y, &size, t.muted());
            let room = x.saturating_sub(inner.x + 1);
            let end = buf.text_ellipsis(inner.x, y, room, name, t.text());
            if v.network && end + 9 < x {
                buf.text(end + 1, y, 8, "network", t.quiet());
            }
            meter(buf, inner.x, y + 1, inner.w, used / 100.0, color, t);
            y += 2;
        } else {
            let name_w = (inner.w / 3).clamp(6, 18);
            buf.text_ellipsis(inner.x, y, name_w, name, t.text());
            let x = buf.text_right(inner.right(), y, &short, t.muted());
            let from = inner.x + name_w + 1;
            meter(buf, from, y, x.saturating_sub(from + 1), used / 100.0, color, t);
            y += 1;
        }
    }
    // Throughput graphs side by side in the space below.
    let left = Rect::new(inner.x, y, inner.w, inner.bottom() - y);
    if left.h >= 3 && left.w >= 20 {
        let area = Rect { y: left.y + 1, h: left.h - 1, ..left };
        let (a, b) = area.split_left(area.w / 2 - 1);
        let b = Rect { x: b.x + 2, w: b.w - 2, ..b };
        for (r, data, color, name) in
            [(a, &app.hist.disk_read, t.read, "Read"), (b, &app.hist.disk_write, t.write, "Write")]
        {
            buf.text(r.x, left.y, r.w, name, Style::fg(color));
            let ramp = crate::theme::Ramp::flat(color);
            let scale = nice_ceil(data.max(r.w as usize * 2).max(100_000.0));
            graph(buf, r, t, graph_of(app, data, scale, &ramp));
        }
    }
}
