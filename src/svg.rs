//! Writes the screen as an SVG. Block and braille characters become shapes, so
//! the picture looks the same whatever fonts the viewer has.

use crate::term::buffer::{BOLD, Buffer, Cell, Color, WIDE_TAIL};
use crate::theme::Theme;
use std::collections::BTreeMap;
use std::fmt::Write;

const W: f32 = 8.4;
const H: f32 = 17.0;
const PAD: f32 = 12.0;

pub fn render(buf: &Buffer, t: &Theme) -> String {
    let bg = if t.bg.is_default() { Color::hex(0x0d1017) } else { t.bg };
    let ink = if t.fg.is_default() { Color::hex(0xd0d4dc) } else { t.fg };
    let (w, h) = (buf.w as f32 * W + PAD * 2.0, buf.h as f32 * H + PAD * 2.0);
    let mut s = String::with_capacity(buf.cells.len() * 24);
    let _ = write!(
        s,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\">\n\
         <style>text{{font:14px ui-monospace,SFMono-Regular,Menlo,\"JetBrains Mono\",\"DejaVu Sans Mono\",monospace;\
         white-space:pre}}.b{{font-weight:700}}</style>\n\
         <rect width=\"{w}\" height=\"{h}\" rx=\"10\" fill=\"{}\"/>\n<g transform=\"translate({PAD} {PAD})\">\n",
        hex(bg)
    );

    // Backgrounds, joined into runs.
    for y in 0..buf.h {
        let row = buf.row(y);
        for (x, n, c) in runs(row, |c| c.style.bg) {
            if !c.is_default() && c != bg {
                let _ = writeln!(
                    s,
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{H}\" fill=\"{}\"/>",
                    x as f32 * W,
                    y as f32 * H,
                    n as f32 * W,
                    hex(c)
                );
            }
        }
    }

    // Everything drawable as a shape, one path per color.
    let mut fills: BTreeMap<u32, String> = BTreeMap::new();
    let mut lines: BTreeMap<u32, String> = BTreeMap::new();
    for y in 0..buf.h {
        for (x, cell) in buf.row(y).iter().enumerate() {
            let c = if cell.style.fg.is_default() { ink } else { cell.style.fg };
            let (px, py) = (x as f32 * W, y as f32 * H);
            if let Some(d) = shape(cell.ch, px, py) {
                fills.entry(c.0).or_default().push_str(&d);
            } else if let Some(d) = line(cell.ch, px, py) {
                lines.entry(c.0).or_default().push_str(&d);
            }
        }
    }
    for (c, d) in &fills {
        let _ = writeln!(s, "<path fill=\"{}\" d=\"{d}\"/>", hex(Color(*c)));
    }
    for (c, d) in &lines {
        let _ =
            writeln!(s, "<path fill=\"none\" stroke=\"{}\" stroke-width=\"1.2\" d=\"{d}\"/>", hex(Color(*c)));
    }

    // Text, split at double spaces and style changes so columns stay put.
    for y in 0..buf.h {
        let row = buf.row(y);
        let mut x = 0;
        while x < row.len() {
            let style = row[x].style;
            let mut text = String::new();
            let (from, mut end) = (x, x);
            while x < row.len() && (row[x].style.fg, row[x].style.attrs) == (style.fg, style.attrs) {
                let ch = row[x].ch;
                let drawn = shape(ch, 0.0, 0.0).is_some() || line(ch, 0.0, 0.0).is_some();
                let gap = ch == ' ' && row.get(x + 1).is_none_or(|n| n.ch == ' ');
                if drawn || gap {
                    break;
                }
                if ch != WIDE_TAIL {
                    text.push(ch);
                }
                x += 1;
                end = x;
            }
            if text.trim().is_empty() {
                x = x.max(from + 1);
                continue;
            }
            let fg = if style.fg.is_default() { ink } else { style.fg };
            let class = if style.attrs & BOLD != 0 { " class=\"b\"" } else { "" };
            let _ = writeln!(
                s,
                "<text x=\"{:.1}\" y=\"{:.1}\" textLength=\"{:.1}\" lengthAdjust=\"spacingAndGlyphs\" fill=\"{}\"{class}>{}</text>",
                from as f32 * W,
                y as f32 * H + 12.6,
                (end - from) as f32 * W,
                hex(fg),
                escape(&text)
            );
        }
    }
    s.push_str("</g>\n</svg>\n");
    s
}

/// Consecutive cells with the same key, as (start, length, key).
fn runs<K: PartialEq + Copy>(row: &[Cell], key: impl Fn(&Cell) -> K) -> Vec<(usize, usize, K)> {
    let mut out: Vec<(usize, usize, K)> = Vec::new();
    for (x, c) in row.iter().enumerate() {
        let k = key(c);
        match out.last_mut() {
            Some((_, n, last)) if *last == k => *n += 1,
            _ => out.push((x, 1, k)),
        }
    }
    out
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> String {
    format!("M{x:.1} {y:.1}h{w:.2}v{h:.2}h-{w:.2}z")
}

/// Filled characters: blocks, eighths and braille.
fn shape(ch: char, x: f32, y: f32) -> Option<String> {
    let c = ch as u32;
    Some(match c {
        // ▁▂▃▄▅▆▇█ grow from the bottom.
        0x2581..=0x2588 => {
            let h = H * (c - 0x2580) as f32 / 8.0;
            rect(x, y + H - h, W, h)
        }
        // ▉▊▋▌▍▎▏ shrink toward the left.
        0x2589..=0x258f => rect(x, y, W * (0x2590 - c) as f32 / 8.0, H),
        0x2580 => rect(x, y, W, H / 2.0),
        0x2594 => rect(x, y, W, H / 8.0),
        0x2501 => rect(x, y + H / 2.0 - 1.6, W, 3.2),
        0x2578 => rect(x, y + H / 2.0 - 1.6, W / 2.0, 3.2),
        0x25a0 => rect(x + 0.8, y + 5.0, 6.8, 6.8),
        0x2801..=0x28ff => {
            let bits = c - 0x2800;
            // Dot order: 1 2 3 down the left, 4 5 6 down the right, then 7 8.
            const DOTS: [(f32, f32); 8] = [
                (0.0, 0.0),
                (0.0, 1.0),
                (0.0, 2.0),
                (1.0, 0.0),
                (1.0, 1.0),
                (1.0, 2.0),
                (0.0, 3.0),
                (1.0, 3.0),
            ];
            let mut d = String::new();
            for (i, (dx, dy)) in DOTS.iter().enumerate() {
                if bits >> i & 1 == 1 {
                    let (px, py) = (x + W * (0.25 + 0.5 * dx) - 1.35, y + H * (0.125 + 0.25 * dy) - 1.35);
                    d.push_str(&rect(px, py, 2.7, 2.7));
                }
            }
            d
        }
        0x2800 => String::new(),
        _ => return None,
    })
}

/// Box-drawing characters.
fn line(ch: char, x: f32, y: f32) -> Option<String> {
    let (cx, cy, r, b) = (x + W / 2.0, y + H / 2.0, x + W, y + H);
    let q = W / 2.0;
    Some(match ch {
        '─' => format!("M{x:.1} {cy:.1}H{r:.1}"),
        // Drawn as thin boxes by `shape`.
        '━' | '╸' => return None,
        '│' | '┃' => format!("M{cx:.1} {y:.1}V{b:.1}"),
        '╭' => format!("M{r:.1} {cy:.1}Q{cx:.1} {cy:.1} {cx:.1} {:.1}V{b:.1}", cy + q),
        '╮' => format!("M{x:.1} {cy:.1}Q{cx:.1} {cy:.1} {cx:.1} {:.1}V{b:.1}", cy + q),
        '╰' => format!("M{r:.1} {cy:.1}Q{cx:.1} {cy:.1} {cx:.1} {:.1}V{y:.1}", cy - q),
        '╯' => format!("M{x:.1} {cy:.1}Q{cx:.1} {cy:.1} {cx:.1} {:.1}V{y:.1}", cy - q),
        '├' => format!("M{cx:.1} {y:.1}V{b:.1}M{cx:.1} {cy:.1}H{r:.1}"),
        '└' => format!("M{cx:.1} {y:.1}V{cy:.1}H{r:.1}"),
        _ => return None,
    })
}

fn hex(c: Color) -> String {
    let (r, g, b) = c.channels();
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::buffer::Style;
    use crate::theme;

    #[test]
    fn draws_text_and_shapes() {
        let t = theme::builtin(theme::DARK).unwrap();
        let mut b = Buffer::new(12, 1);
        b.text(0, 0, 12, "a<b  ⣿█─", Style::fg(t.accent).bold());
        let s = render(&b, &t);
        assert!(s.contains(">a&lt;b</text>") && s.contains("class=\"b\""), "{s}");
        assert!(!s.contains('⣿') && !s.contains('█') && !s.contains('─'));
    }
}
