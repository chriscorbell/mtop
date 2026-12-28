//! Drawing primitives shared by the panels.

use crate::history::Series;
use crate::term::buffer::{Buffer, Color, Rect, Style, width};
use crate::theme::{Ramp, Theme};

/// Styled text fragments, drawn one after another.
pub type Spans<'a> = Vec<(std::borrow::Cow<'a, str>, Style)>;

pub fn spans_width(spans: &Spans) -> u16 {
    spans.iter().map(|(s, _)| width(s) as u16).sum()
}

pub fn draw_spans(buf: &mut Buffer, x: u16, y: u16, max: u16, spans: &Spans) -> u16 {
    let end = x + max;
    let mut x = x;
    for (s, style) in spans {
        x = buf.text(x, y, end.saturating_sub(x), s, *style);
    }
    x
}

/// Drop trailing fragments until the rest fits in `max` columns.
pub fn fit_spans(mut spans: Spans, max: u16) -> Spans {
    while spans_width(&spans) > max && !spans.is_empty() {
        spans.pop();
    }
    spans
}

pub struct Frame<'a> {
    pub title: &'a str,
    pub color: Color,
    /// Shown after the title.
    pub subtitle: Spans<'a>,
    /// Most important first; what doesn't fit is dropped from the end.
    pub right: Spans<'a>,
    pub bottom: Spans<'a>,
}

/// A rounded box. Returns the space inside it.
pub fn frame(buf: &mut Buffer, r: Rect, t: &Theme, f: Frame) -> Rect {
    if r.w < 4 || r.h < 2 {
        return Rect::default();
    }
    let line = Style::fg(t.border);
    let (x1, y1) = (r.right() - 1, r.bottom() - 1);
    for x in r.x + 1..x1 {
        buf.set(x, r.y, '─', line);
        buf.set(x, y1, '─', line);
    }
    for y in r.y + 1..y1 {
        buf.set(r.x, y, '│', line);
        buf.set(x1, y, '│', line);
    }
    for (x, y, c) in [(r.x, r.y, '╭'), (x1, r.y, '╮'), (r.x, y1, '╰'), (x1, y1, '╯')] {
        buf.set(x, y, c, line);
    }

    // Labels start right after the corner, in line with the padded content.
    let room = r.w.saturating_sub(4);
    let mut left = r.x + 1;
    if room as usize >= width(f.title) {
        buf.set(left, r.y, ' ', line);
        left = buf.text(left + 1, r.y, room, f.title, Style::fg(f.color).bold());
        buf.set(left, r.y, ' ', line);
        left += 1;
    }
    let mut space = x1.saturating_sub(left + 3);
    let right = fit_spans(f.right, space);
    let w = spans_width(&right);
    if w > 0 {
        let x = x1 - 1 - w;
        buf.set(x - 1, r.y, ' ', line);
        draw_spans(buf, x, r.y, w, &right);
        buf.set(x + w, r.y, ' ', line);
        space = space.saturating_sub(w + 2);
    }
    let subtitle = fit_spans(f.subtitle, space.saturating_sub(1));
    if !subtitle.is_empty() {
        let x = draw_spans(buf, left, r.y, space, &subtitle);
        buf.set(x, r.y, ' ', line);
    }
    let bottom = fit_spans(f.bottom, room);
    let w = spans_width(&bottom);
    if w > 0 && r.h > 2 {
        buf.set(r.x + 1, y1, ' ', line);
        draw_spans(buf, r.x + 2, y1, w, &bottom);
        buf.set(r.x + 2 + w, y1, ' ', line);
    }
    r.inset(if r.w >= 24 { 2 } else { 1 }, 1)
}

/// Dots filled from the bottom, for the left and right half of a braille cell.
const LEFT_UP: [u8; 5] = [0, 0x40, 0x44, 0x46, 0x47];
const RIGHT_UP: [u8; 5] = [0, 0x80, 0xa0, 0xb0, 0xb8];
/// The same from the top.
const LEFT_DOWN: [u8; 5] = [0, 0x01, 0x03, 0x07, 0x47];
const RIGHT_DOWN: [u8; 5] = [0, 0x08, 0x18, 0x38, 0xb8];
const BLOCKS_UP: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub struct Graph<'a> {
    pub data: &'a Series,
    /// The value that fills the graph.
    pub max: f32,
    pub ramp: &'a Ramp,
    pub blocks: bool,
    /// Hang down from the top edge.
    pub down: bool,
}

/// A filled history graph with the newest value at the right edge.
pub fn graph(buf: &mut Buffer, r: Rect, t: &Theme, g: Graph) {
    if r.is_empty() {
        return;
    }
    let levels = r.h as u32 * if g.blocks { 8 } else { 4 };
    let level = |back: usize| -> Option<u32> {
        let v = g.data.back(back)?;
        let f = if g.max > 0.0 { (v / g.max).clamp(0.0, 1.0) } else { 0.0 };
        // Keep a baseline under the graph wherever there is history.
        Some(((f * levels as f32).round() as u32).max(1))
    };
    let per_cell = if g.blocks { 1 } else { 2 };
    for col in 0..r.w {
        let back = (r.w - 1 - col) as usize * per_cell;
        let (left, right) =
            if g.blocks { (level(back), level(back)) } else { (level(back + 1), level(back)) };
        let (Some(right), left) = (right, left.unwrap_or(0)) else { continue };
        for row in 0..r.h {
            // Rows counted away from the baseline.
            let from_base = if g.down { row } else { r.h - 1 - row } as u32;
            let part = |v: u32, unit: u32| v.saturating_sub(from_base * unit).min(unit) as usize;
            let ch = if g.blocks {
                let n = part(right, 8);
                if g.down {
                    // No glyphs hang from the top in eighths; halves will do.
                    [' ', '▔', '▔', '▀', '▀', '▀', '█', '█', '█'][n]
                } else {
                    BLOCKS_UP[n]
                }
            } else {
                let (l, rt) = (part(left, 4), part(right, 4));
                let bits = if g.down { LEFT_DOWN[l] | RIGHT_DOWN[rt] } else { LEFT_UP[l] | RIGHT_UP[rt] };
                braille(bits)
            };
            if ch == ' ' || ch == '\u{2800}' {
                continue;
            }
            let quiet = from_base == 0 && left <= 1 && right <= 1;
            let color = if quiet {
                t.border.mix(g.ramp.at(0.0), 0.45)
            } else {
                g.ramp.at((from_base as f32 + 0.5) / r.h as f32)
            };
            buf.set(r.x + col, r.y + row, ch, Style::fg(color));
        }
    }
}

fn braille(bits: u8) -> char {
    char::from_u32(0x2800 + bits as u32).unwrap_or(' ')
}

/// A one-row graph of values from 0 to 100, colored by value.
pub fn spark(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    value: impl Fn(usize) -> Option<f32>,
    t: &Theme,
    ramp: &Ramp,
    blocks: bool,
) {
    for col in 0..w {
        let back = (w - 1 - col) as usize;
        if blocks {
            let Some(v) = value(back) else { continue };
            let n = (v / 100.0 * 8.0).ceil().clamp(1.0, 8.0) as usize;
            let color = if v < 1.0 { t.border } else { ramp.pct(v) };
            buf.set(x + col, y, BLOCKS_UP[n], Style::fg(color));
            continue;
        }
        let Some(b) = value(back * 2) else { continue };
        let a = value(back * 2 + 1).unwrap_or(0.0);
        let dots = |v: f32| (v / 100.0 * 4.0).ceil().clamp(1.0, 4.0) as usize;
        let peak = a.max(b);
        let color = if peak < 1.0 { t.border } else { ramp.pct(peak) };
        buf.set(x + col, y, braille(LEFT_UP[dots(a)] | RIGHT_UP[dots(b)]), Style::fg(color));
    }
}

const EIGHTHS: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

fn track(t: &Theme) -> Color {
    if t.bg.is_default() { t.border } else { t.border.mix(t.bg, 0.25) }
}

/// A thin horizontal bar, in half-cell steps.
pub fn meter(buf: &mut Buffer, x: u16, y: u16, w: u16, frac: f32, color: Color, t: &Theme) {
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    let halves = (frac * w as f32 * 2.0).round() as u16;
    // Anything above zero shows at least a sliver.
    let halves = if frac > 0.0 { halves.max(1) } else { 0 };
    for col in 0..w {
        let (ch, c) = match halves.saturating_sub(col * 2) {
            0 => ('━', track(t)),
            1 => ('╸', color),
            _ => ('━', color),
        };
        buf.set(x + col, y, ch, Style::fg(c));
    }
}

/// A bar made of consecutive colored parts, given as fractions of its width.
pub fn segments(buf: &mut Buffer, x: u16, y: u16, w: u16, parts: &[(f32, Color)], t: &Theme) {
    let total = w as u32 * 8;
    // The end of each part in eighths, rounding the running sum so that errors
    // don't add up.
    let mut sum = 0.0;
    let ends: Vec<(u32, Color)> = parts
        .iter()
        .map(|(f, c)| {
            sum += if f.is_finite() { f.max(0.0) } else { 0.0 };
            // Any part at all is at least a sliver.
            let floor = if sum > 0.0 { 1 } else { 0 };
            (((sum.min(1.0) * total as f32).round() as u32).max(floor), *c)
        })
        .collect();
    let track = track(t);
    let color_at = |e: u32| ends.iter().find(|(end, _)| e < *end).map_or(track, |(_, c)| *c);
    for col in 0..w as u32 {
        let (from, to) = (col * 8, col * 8 + 8);
        let left = color_at(from);
        // One cell can show a single boundary; use the first one inside it.
        let cut = ends.iter().map(|(e, _)| *e).find(|e| *e > from && *e < to);
        let (ch, style) = match cut {
            Some(e) => (EIGHTHS[(e - from) as usize], Style::fg(left).on(color_at(e))),
            None => ('█', Style::fg(left)),
        };
        buf.set(x + col as u16, y, ch, style);
    }
}

/// A round number at or above `v`, so that graph scales don't jitter.
pub fn nice_ceil(v: f32) -> f32 {
    if v <= 0.0 {
        return 1.0;
    }
    let mag = 10f32.powf(v.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].into_iter().find(|s| v <= s * mag * 1.0001).unwrap_or(10.0);
    step * mag
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;

    fn theme() -> Theme {
        theme::builtin(theme::DARK).unwrap()
    }
    fn series(v: &[f32]) -> Series {
        let mut s = Series::default();
        v.iter().for_each(|v| s.push(*v));
        s
    }

    #[test]
    fn graph_shapes() {
        let (t, mut b) = (theme(), Buffer::new(3, 2));
        let data = series(&[0.0, 50.0, 100.0, 100.0]);
        let g = |down, blocks| Graph { data: &data, max: 100.0, ramp: &t.cpu, blocks, down };
        graph(&mut b, Rect::new(0, 0, 3, 2), &t, g(false, false));
        assert_eq!((b.line(0).as_str(), b.line(1).as_str()), ("  ⣿", " ⣸⣿"));
        b.clear(Style::default());
        graph(&mut b, Rect::new(0, 0, 3, 2), &t, g(true, false));
        assert_eq!((b.line(0).as_str(), b.line(1).as_str()), (" ⢹⣿", "  ⣿"));
        b.clear(Style::default());
        graph(&mut b, Rect::new(0, 0, 3, 2), &t, g(false, true));
        assert_eq!((b.line(0).as_str(), b.line(1).as_str()), (" ██", "███"));
    }

    #[test]
    fn bars() {
        let (t, mut b) = (theme(), Buffer::new(4, 1));
        meter(&mut b, 0, 0, 4, 0.5, t.good, &t);
        assert!(b.row(0)[1].style.fg == t.good && b.row(0)[2].style.fg != t.good);
        for (frac, line) in [(0.0, "━━━━"), (0.001, "╸━━━"), (0.4, "━╸━━"), (7.0, "━━━━"), (f32::NAN, "━━━━")]
        {
            meter(&mut b, 0, 0, 4, frac, t.good, &t);
            assert_eq!(b.line(0), line);
        }
        let one = |b: &mut Buffer, f| segments(b, 0, 0, 4, &[(f, t.good)], &t);
        one(&mut b, 0.40625);
        assert_eq!(b.row(0)[1].ch, '▋');
        one(&mut b, 0.0001);
        assert_eq!(b.row(0)[0].ch, '▏');
        // Overflow and nonsense stay inside the bar.
        segments(&mut b, 0, 0, 4, &[(0.8, t.good), (0.9, t.bad), (f32::NAN, t.warn)], &t);
        assert_eq!((b.row(0)[3].style.fg, b.row(0)[3].style.bg), (t.good, t.bad));
    }

    #[test]
    fn nice_scales() {
        for (v, n) in [(0.0, 1.0), (1.0, 1.0), (1.2, 2.0), (43.0, 50.0), (51.0, 100.0), (730.0, 1000.0)] {
            assert!((nice_ceil(v) - n).abs() < n * 0.001, "{v} -> {}", nice_ceil(v));
        }
    }

    #[test]
    fn frame_labels_never_collide() {
        let t = theme();
        for w in 0..60 {
            let mut b = Buffer::new(60, 4);
            let f = Frame {
                title: "Memory",
                color: t.accent,
                subtitle: vec![("sub".into(), Style::default())],
                right: vec![("31.2 GB".into(), t.text()), (" / 48 GB".into(), t.muted())],
                bottom: vec![("swap 0 B".into(), t.muted())],
            };
            frame(&mut b, Rect::new(0, 0, w, 4), &t, f);
            let top = b.line(0);
            assert!(!top.contains("sub31") && !top.contains("Memory31"), "{w}: {top}");
            if w >= 4 {
                assert_eq!(top.trim_end().chars().last(), Some('╮'));
            }
        }
    }
}
