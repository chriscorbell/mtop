//! Turns the difference between two buffers into escape sequences.

use super::buffer::{BOLD, Buffer, Cell, Color, Style, WIDE_TAIL};
use std::io::Write;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Depth {
    True,
    Ansi256,
    /// `NO_COLOR` is set.
    Mono,
}

impl Depth {
    pub fn detect() -> Depth {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        if !var("NO_COLOR").is_empty() {
            return Depth::Mono;
        }
        let color = var("COLORTERM");
        if color.contains("truecolor") || color.contains("24bit") || var("TERM").contains("direct") {
            return Depth::True;
        }
        // Many terminals support 24-bit color but only say so in COLORTERM,
        // which ssh and sudo drop.
        let term = var("TERM");
        if ["ghostty", "kitty", "alacritty", "wezterm", "foot"].iter().any(|t| term.contains(t)) {
            return Depth::True;
        }
        Depth::Ansi256
    }
}

pub struct Renderer {
    front: Buffer,
    out: Vec<u8>,
    depth: Depth,
    /// The front buffer doesn't match the screen, so repaint everything.
    dirty: bool,
}

/// Rewriting a few unchanged cells is cheaper than moving the cursor past them.
const MAX_GAP: usize = 4;

impl Renderer {
    pub fn new(depth: Depth) -> Renderer {
        Renderer { front: Buffer::new(0, 0), out: Vec::with_capacity(1 << 16), depth, dirty: true }
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// The bytes that turn what's on screen into `next`.
    pub fn frame(&mut self, next: &Buffer) -> &[u8] {
        self.out.clear();
        if self.front.w != next.w || self.front.h != next.h {
            self.front.resize(next.w, next.h);
            self.dirty = true;
        }
        if !self.dirty && self.front.cells == next.cells {
            return &self.out;
        }
        // Synchronized output: terminals that know it show the frame at once.
        self.out.extend_from_slice(b"\x1b[?2026h\x1b[0m");
        if self.dirty {
            self.out.extend_from_slice(b"\x1b[2J");
        }
        let mut pen = Style::default();
        for y in 0..next.h {
            self.row(next, y, &mut pen);
        }
        self.out.extend_from_slice(b"\x1b[0m\x1b[?2026l");
        self.front.cells.copy_from_slice(&next.cells);
        self.dirty = false;
        &self.out
    }

    fn row(&mut self, next: &Buffer, y: u16, pen: &mut Style) {
        let new = next.row(y);
        let start = y as usize * next.w as usize;
        let changed = |s: &Self, x: usize| s.dirty || s.front.cells[start + x] != new[x];
        let mut x = 0;
        // Where the terminal's cursor is on this row, if we know.
        let mut cursor = usize::MAX;
        while x < new.len() {
            if !changed(self, x) {
                x += 1;
                continue;
            }
            // Start on the left half of a wide character.
            if new[x].ch == WIDE_TAIL && x > 0 {
                x -= 1;
            }
            if cursor != x {
                let near = cursor < x && x - cursor <= MAX_GAP;
                if near && new[cursor..x].iter().all(|c| c.ch != WIDE_TAIL) {
                    for c in &new[cursor..x] {
                        self.cell(c, pen);
                    }
                } else {
                    let _ = write!(self.out, "\x1b[{};{}H", y + 1, x + 1);
                }
            }
            self.cell(&new[x], pen);
            x += 1;
            if x < new.len() && new[x].ch == WIDE_TAIL {
                x += 1;
            }
            cursor = x;
        }
    }

    fn cell(&mut self, c: &Cell, pen: &mut Style) {
        if c.style != *pen {
            self.style(c.style, *pen);
            *pen = c.style;
        }
        let ch = if c.ch == WIDE_TAIL { ' ' } else { c.ch };
        let mut utf8 = [0; 4];
        self.out.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
    }

    fn style(&mut self, to: Style, from: Style) {
        let mut from = from;
        let start = self.out.len();
        self.out.extend_from_slice(b"\x1b[");
        // Attributes can't be switched off one by one reliably, so reset.
        if from.attrs & !to.attrs != 0 {
            self.out.extend_from_slice(b"0;");
            from = Style::default();
        }
        if to.attrs & BOLD != 0 && from.attrs & BOLD == 0 {
            self.out.extend_from_slice(b"1;");
        }
        if to.fg != from.fg {
            self.color(to.fg, 38);
        }
        if to.bg != from.bg {
            self.color(to.bg, 48);
        }
        if self.out.last() == Some(&b';') {
            self.out.pop();
            self.out.push(b'm');
        } else {
            // Without color there may be nothing to say, and an empty sequence
            // would reset everything.
            self.out.truncate(start);
        }
    }

    fn color(&mut self, c: Color, base: u8) {
        let _ = match self.depth {
            Depth::Mono => Ok(()),
            _ if c.is_default() => write!(self.out, "{};", base + 1),
            Depth::True => {
                let (r, g, b) = c.channels();
                write!(self.out, "{base};2;{r};{g};{b};")
            }
            Depth::Ansi256 => write!(self.out, "{base};5;{};", ansi256(c)),
        };
    }
}

/// The closest color in the 256-color palette.
fn ansi256(c: Color) -> u8 {
    let (r, g, b) = c.channels();
    let step = |v: u8| match v {
        0..=47 => 0u8,
        48..=114 => 1,
        _ => (v - 35) / 40,
    };
    let level = |i: u8| if i == 0 { 0i32 } else { 55 + 40 * i as i32 };
    let dist = |x: (i32, i32, i32)| {
        let (dr, dg, db) = (x.0 - r as i32, x.1 - g as i32, x.2 - b as i32);
        dr * dr * 2 + dg * dg * 4 + db * db * 3
    };
    let (ri, gi, bi) = (step(r), step(g), step(b));
    let cube = dist((level(ri), level(gi), level(bi)));
    let avg = (r as i32 + g as i32 + b as i32) / 3;
    let gray_i = ((avg - 3) / 10).clamp(0, 23);
    let gray = 8 + 10 * gray_i;
    if dist((gray, gray, gray)) < cube { 232 + gray_i as u8 } else { 16 + 36 * ri + 6 * gi + bi }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(b: &[u8]) -> String {
        String::from_utf8_lossy(b).replace('\x1b', "^")
    }

    #[test]
    fn unchanged_frames_send_nothing() {
        let mut r = Renderer::new(Depth::True);
        let mut b = Buffer::new(10, 2);
        b.text(0, 0, 10, "hello", Style::fg(Color::rgb(1, 2, 3)));
        assert!(text(r.frame(&b)).contains("38;2;1;2;3m"));
        assert!(r.frame(&b).is_empty());
    }

    #[test]
    fn only_changes_are_sent() {
        let mut r = Renderer::new(Depth::True);
        let mut b = Buffer::new(40, 3);
        b.text(0, 1, 40, "the quick brown fox jumps over", Style::default());
        r.frame(&b);
        b.text(20, 1, 40, "J", Style::default());
        assert_eq!(text(r.frame(&b)), "^[?2026h^[0m^[2;21HJ^[0m^[?2026l");
        // Nearby changes share one cursor move.
        b.text(4, 1, 1, "Q", Style::default());
        b.text(7, 1, 1, "C", Style::default());
        assert_eq!(text(r.frame(&b)), "^[?2026h^[0m^[2;5HQuiC^[0m^[?2026l");
    }

    #[test]
    fn dropping_bold_resets_the_pen() {
        let mut r = Renderer::new(Depth::True);
        let mut b = Buffer::new(2, 1);
        b.set(0, 0, 'a', Style::fg(Color::rgb(9, 9, 9)).bold());
        b.set(1, 0, 'b', Style::fg(Color::rgb(9, 9, 9)));
        let s = text(r.frame(&b));
        assert!(s.contains("^[1;38;2;9;9;9ma^[0;38;2;9;9;9mb"), "{s}");
    }

    #[test]
    fn palette() {
        assert_eq!(ansi256(Color::rgb(0, 0, 0)), 16);
        assert_eq!(ansi256(Color::rgb(255, 255, 255)), 231);
        assert_eq!(ansi256(Color::rgb(255, 0, 0)), 196);
        assert_eq!(ansi256(Color::rgb(128, 128, 128)), 244);
    }
}
