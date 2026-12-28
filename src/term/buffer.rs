//! An off-screen grid of styled characters.

use unicode_width::UnicodeWidthChar;

/// `0` is the terminal's default color, otherwise `0x01RRGGBB`.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash)]
pub struct Color(pub u32);

impl Color {
    pub const DEFAULT: Color = Color(0);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color(1 << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }

    pub const fn hex(v: u32) -> Color {
        Color(1 << 24 | (v & 0xff_ffff))
    }

    /// `#rrggbb`, or btop's `#gg` shorthand for a gray.
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.trim().strip_prefix('#')?;
        let v = u32::from_str_radix(h, 16).ok()?;
        match h.len() {
            6 => Some(Color::hex(v)),
            2 => Some(Color::hex(v << 16 | v << 8 | v)),
            _ => None,
        }
    }

    pub const fn is_default(self) -> bool {
        self.0 == 0
    }

    pub const fn channels(self) -> (u8, u8, u8) {
        ((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8)
    }

    pub fn mix(self, other: Color, t: f32) -> Color {
        if self.is_default() || other.is_default() {
            return if t < 0.5 { self } else { other };
        }
        let ((r0, g0, b0), (r1, g1, b1)) = (self.channels(), other.channels());
        let l = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u8;
        Color::rgb(l(r0, r1), l(g0, g1), l(b0, b1))
    }
}

pub const BOLD: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub attrs: u8,
}

impl Style {
    pub const fn fg(fg: Color) -> Style {
        Style { fg, bg: Color::DEFAULT, attrs: 0 }
    }
    pub const fn on(mut self, bg: Color) -> Style {
        self.bg = bg;
        self
    }
    pub const fn bold(mut self) -> Style {
        self.attrs |= BOLD;
        self
    }
}

/// The right half of a double-width character.
pub const WIDE_TAIL: char = '\0';

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Cell { ch: ' ', style: Style::default() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { x, y, w, h }
    }
    pub const fn right(&self) -> u16 {
        self.x + self.w
    }
    pub const fn bottom(&self) -> u16 {
        self.y + self.h
    }
    pub const fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
    pub const fn contains(&self, x: u16, y: u16) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    /// Shrink by `dx` columns and `dy` rows on every side.
    pub fn inset(&self, dx: u16, dy: u16) -> Rect {
        let (w, h) = (self.w.saturating_sub(dx * 2), self.h.saturating_sub(dy * 2));
        Rect::new(self.x + dx.min(self.w), self.y + dy.min(self.h), w, h)
    }
    pub fn split_top(&self, h: u16) -> (Rect, Rect) {
        let h = h.min(self.h);
        (Rect::new(self.x, self.y, self.w, h), Rect::new(self.x, self.y + h, self.w, self.h - h))
    }
    pub fn split_left(&self, w: u16) -> (Rect, Rect) {
        let w = w.min(self.w);
        (Rect::new(self.x, self.y, w, self.h), Rect::new(self.x + w, self.y, self.w - w, self.h))
    }
    pub fn centered(&self, w: u16, h: u16) -> Rect {
        let (w, h) = (w.min(self.w), h.min(self.h));
        Rect::new(self.x + (self.w - w) / 2, self.y + (self.h - h) / 2, w, h)
    }
}

pub struct Buffer {
    pub w: u16,
    pub h: u16,
    pub cells: Vec<Cell>,
}

impl Buffer {
    pub fn new(w: u16, h: u16) -> Buffer {
        Buffer { w, h, cells: vec![Cell::default(); w as usize * h as usize] }
    }

    pub fn area(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    pub fn resize(&mut self, w: u16, h: u16) {
        (self.w, self.h) = (w, h);
        self.cells.clear();
        self.cells.resize(w as usize * h as usize, Cell::default());
    }

    pub fn clear(&mut self, style: Style) {
        self.cells.fill(Cell { ch: ' ', style });
    }

    pub fn row(&self, y: u16) -> &[Cell] {
        let w = self.w as usize;
        &self.cells[y as usize * w..][..w]
    }

    pub fn at(&mut self, x: u16, y: u16) -> Option<&mut Cell> {
        if x >= self.w || y >= self.h {
            return None;
        }
        self.cells.get_mut(y as usize * self.w as usize + x as usize)
    }

    /// Set one narrow character, keeping the background when `style` has none.
    pub fn set(&mut self, x: u16, y: u16, ch: char, style: Style) {
        if let Some(c) = self.at(x, y) {
            let bg = if style.bg.is_default() { c.style.bg } else { style.bg };
            *c = Cell { ch, style: Style { bg, ..style } };
        }
    }

    /// Write text starting at `x`, using at most `max` columns. Returns the
    /// column after the last one written.
    pub fn text(&mut self, x: u16, y: u16, max: u16, s: &str, style: Style) -> u16 {
        let end = x.saturating_add(max).min(self.w);
        let mut x = x;
        for ch in s.chars() {
            // Control characters in process names must never reach the terminal.
            let ch = if ch.is_control() { '·' } else { ch };
            let cw = ch.width().unwrap_or(0) as u16;
            if cw == 0 {
                continue;
            }
            if x + cw > end {
                break;
            }
            self.set(x, y, ch, style);
            if cw == 2 {
                self.set(x + 1, y, WIDE_TAIL, style);
            }
            x += cw;
        }
        x
    }

    /// Like `text`, but marks text that doesn't fit with an ellipsis.
    pub fn text_ellipsis(&mut self, x: u16, y: u16, max: u16, s: &str, style: Style) -> u16 {
        if width(s) <= max as usize {
            return self.text(x, y, max, s, style);
        }
        if max == 0 {
            return x;
        }
        let end = self.text(x, y, max - 1, s, style);
        self.text(end, y, 1, "…", style)
    }

    /// Text whose last character lands on column `right - 1`.
    pub fn text_right(&mut self, right: u16, y: u16, s: &str, style: Style) -> u16 {
        let x = right.saturating_sub(width(s) as u16);
        self.text(x, y, right - x, s, style);
        x
    }

    pub fn fill(&mut self, r: Rect, ch: char, style: Style) {
        for y in r.y..r.bottom().min(self.h) {
            for x in r.x..r.right().min(self.w) {
                if let Some(c) = self.at(x, y) {
                    *c = Cell { ch, style };
                }
            }
        }
    }

    pub fn set_bg(&mut self, r: Rect, bg: Color) {
        for y in r.y..r.bottom().min(self.h) {
            for x in r.x..r.right().min(self.w) {
                if let Some(c) = self.at(x, y) {
                    c.style.bg = bg;
                }
            }
        }
    }

    /// Everything on one line, for tests.
    #[cfg(test)]
    pub fn line(&self, y: u16) -> String {
        self.row(y).iter().map(|c| c.ch).filter(|c| *c != WIDE_TAIL).collect()
    }
}

/// Columns `s` takes up on screen.
pub fn width(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(1)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(Color::parse("#ff8000"), Some(Color::rgb(255, 128, 0)));
        assert_eq!(Color::parse("#20"), Some(Color::rgb(32, 32, 32)));
        assert_eq!(Color::parse("red"), None);
        assert_eq!(Color::hex(0).mix(Color::hex(0xffffff), 0.5), Color::rgb(128, 128, 128));
    }

    #[test]
    fn clipping_and_wide_characters() {
        let mut b = Buffer::new(6, 1);
        assert_eq!(b.text(0, 0, 6, "日本語x", Style::default()), 6);
        assert_eq!(b.line(0), "日本語");
        b.clear(Style::default());
        // A wide character never gets cut in half.
        assert_eq!(b.text(1, 0, 4, "a日本", Style::default()), 4);
        b.clear(Style::default());
        b.text_ellipsis(0, 0, 4, "abcdefgh", Style::default());
        assert_eq!(b.line(0), "abc…  ");
        b.clear(Style::default());
        b.text_right(6, 0, "xy", Style::default());
        assert_eq!(b.line(0), "    xy");
        b.text(4, 0, 9, "\x1b[2J", Style::default());
        assert_eq!(b.line(0), "    ·[");
    }

    #[test]
    fn rects() {
        let r = Rect::new(2, 1, 10, 5);
        assert_eq!(r.inset(1, 1), Rect::new(3, 2, 8, 3));
        assert_eq!(r.split_left(4), (Rect::new(2, 1, 4, 5), Rect::new(6, 1, 6, 5)));
        assert_eq!(r.split_top(99).1.h, 0);
        assert!(Rect::new(0, 0, 1, 1).inset(3, 3).is_empty());
    }
}
