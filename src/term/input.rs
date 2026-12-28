//! Decodes the byte stream a terminal sends into events.

use super::buffer::Color;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Ctrl(char),
    F(u8),
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Backspace,
    Enter,
    Tab,
    BackTab,
    Esc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mouse {
    Press,
    ScrollUp,
    ScrollDown,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Event {
    Key(Key),
    /// Zero-based column and row.
    Mouse(Mouse, u16, u16),
    Paste(String),
    /// The terminal's background color, in reply to an OSC 11 query.
    Background(Color),
}

#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
}

enum Step {
    /// Consumed this many bytes.
    Took(usize, Option<Event>),
    NeedMore,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<Event>) {
        self.buf.extend_from_slice(bytes);
        let mut at = 0;
        while at < self.buf.len() {
            match step(&self.buf[at..]) {
                Step::Took(n, e) => {
                    out.extend(e);
                    at += n;
                }
                Step::NeedMore => break,
            }
        }
        self.buf.drain(..at);
        // Garbage that never completes must not grow without bound.
        if self.buf.len() > 1 << 20 {
            self.buf.clear();
        }
    }

    /// Something is buffered that may or may not be the start of a sequence.
    pub fn pending(&self) -> bool {
        !self.buf.is_empty()
    }

    /// No more bytes followed, so a lone ESC was the Escape key.
    pub fn flush(&mut self, out: &mut Vec<Event>) {
        if self.buf.first() == Some(&0x1b) {
            out.push(Event::Key(Key::Esc));
            let rest = self.buf.split_off(1);
            self.buf.clear();
            if !rest.is_empty() && !matches!(rest[0], b'[' | b']' | b'O') {
                self.feed(&rest, out);
            }
        } else {
            self.buf.clear();
        }
    }
}

fn step(b: &[u8]) -> Step {
    let key = |n, k| Step::Took(n, Some(Event::Key(k)));
    match b[0] {
        0x1b => escape(b),
        b'\r' | b'\n' => key(1, Key::Enter),
        b'\t' => key(1, Key::Tab),
        0x7f | 0x08 => key(1, Key::Backspace),
        c @ 1..=26 => key(1, Key::Ctrl((c - 1 + b'a') as char)),
        0..=31 => Step::Took(1, None),
        c => {
            let n = match c {
                0..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => return Step::Took(1, None),
            };
            if b.len() < n {
                return Step::NeedMore;
            }
            match std::str::from_utf8(&b[..n]) {
                Ok(s) => key(n, Key::Char(s.chars().next().unwrap_or(' '))),
                Err(_) => Step::Took(1, None),
            }
        }
    }
}

fn escape(b: &[u8]) -> Step {
    match b.get(1) {
        None => Step::NeedMore,
        Some(b'[') => csi(b),
        Some(b']') => osc(b),
        Some(b'O') => match b.get(2) {
            None => Step::NeedMore,
            Some(c) => Step::Took(3, letter_key(*c).map(Event::Key)),
        },
        // Two escapes in a row are two presses, and Alt+key counts as the key.
        Some(0x1b) => Step::Took(1, Some(Event::Key(Key::Esc))),
        Some(_) => Step::Took(1, None),
    }
}

fn letter_key(c: u8) -> Option<Key> {
    Some(match c {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        b'P' => Key::F(1),
        b'Q' => Key::F(2),
        b'R' => Key::F(3),
        b'S' => Key::F(4),
        b'Z' => Key::BackTab,
        _ => return None,
    })
}

fn csi(b: &[u8]) -> Step {
    // Parameters, then one final byte in @ through ~.
    let Some(end) = b[2..].iter().position(|c| (0x40..=0x7e).contains(c)).map(|i| i + 2) else {
        return Step::NeedMore;
    };
    let (body, last, len) = (&b[2..end], b[end], end + 1);
    if body.first() == Some(&b'<') {
        return Step::Took(len, mouse(&body[1..], last));
    }
    let first = std::str::from_utf8(body).ok().and_then(|s| s.split(';').next()?.parse::<u32>().ok());
    if last != b'~' {
        return Step::Took(len, letter_key(last).map(Event::Key));
    }
    let key = match first {
        Some(1 | 7) => Key::Home,
        Some(2) => Key::Insert,
        Some(3) => Key::Delete,
        Some(4 | 8) => Key::End,
        Some(5) => Key::PageUp,
        Some(6) => Key::PageDown,
        Some(n @ 11..=15) => Key::F(n as u8 - 10),
        Some(n @ 17..=21) => Key::F(n as u8 - 11),
        Some(n @ 23..=24) => Key::F(n as u8 - 12),
        Some(200) => {
            const END: &[u8] = b"\x1b[201~";
            let rest = &b[len..];
            return match rest.windows(END.len()).position(|w| w == END) {
                Some(n) => {
                    let text = String::from_utf8_lossy(&rest[..n]).into_owned();
                    Step::Took(len + n + END.len(), Some(Event::Paste(text)))
                }
                None => Step::NeedMore,
            };
        }
        _ => return Step::Took(len, None),
    };
    Step::Took(len, Some(Event::Key(key)))
}

/// SGR mouse report: `button;column;row`, then `M` for press or `m` for release.
fn mouse(body: &[u8], last: u8) -> Option<Event> {
    let mut f = std::str::from_utf8(body).ok()?.split(';').map(str::parse::<u16>);
    let (button, x, y) = (f.next()?.ok()?, f.next()?.ok()?, f.next()?.ok()?);
    let kind = match button {
        0 if last == b'M' => Mouse::Press,
        64 => Mouse::ScrollUp,
        65 => Mouse::ScrollDown,
        _ => return None,
    };
    Some(Event::Mouse(kind, x.checked_sub(1)?, y.checked_sub(1)?))
}

/// `ESC ] ... BEL` or `ESC ] ... ESC \`.
fn osc(b: &[u8]) -> Step {
    let bel = b.iter().position(|c| *c == 7).map(|i| (i, i + 1));
    let st = b[2..].windows(2).position(|w| w == b"\x1b\\").map(|i| (i + 2, i + 4));
    let Some((end, len)) = bel.into_iter().chain(st).min() else { return Step::NeedMore };
    let reply = std::str::from_utf8(&b[2..end]).ok().and_then(|s| s.strip_prefix("11;rgb:")).and_then(|s| {
        // Each channel is 1 to 4 hex digits; the first two are enough.
        let mut ch = s.split('/').map(|c| u8::from_str_radix(c.get(..2)?, 16).ok());
        Some(Color::rgb(ch.next()??, ch.next()??, ch.next()??))
    });
    Step::Took(len, reply.map(Event::Background))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(b: &[u8]) -> Vec<Event> {
        let (mut p, mut out) = (Parser::default(), Vec::new());
        p.feed(b, &mut out);
        p.flush(&mut out);
        out
    }
    fn keys(k: &[Key]) -> Vec<Event> {
        k.iter().map(|k| Event::Key(*k)).collect()
    }

    #[test]
    fn plain_and_special_keys() {
        assert_eq!(parse("aé\r\t".as_bytes()), keys(&[Key::Char('a'), Key::Char('é'), Key::Enter, Key::Tab]));
        assert_eq!(parse(b"\x03\x7f"), keys(&[Key::Ctrl('c'), Key::Backspace]));
        assert_eq!(
            parse(b"\x1b[A\x1bOB\x1b[5~\x1b[Z"),
            keys(&[Key::Up, Key::Down, Key::PageUp, Key::BackTab])
        );
        assert_eq!(parse(b"\x1b[15~\x1b[24~\x1bOP"), keys(&[Key::F(5), Key::F(12), Key::F(1)]));
        assert_eq!(parse(b"\x1b[1;5C"), keys(&[Key::Right]));
    }

    #[test]
    fn lone_escape() {
        assert_eq!(parse(b"\x1b"), keys(&[Key::Esc]));
        assert_eq!(parse(b"\x1bx"), keys(&[Key::Char('x')]));
    }

    #[test]
    fn split_sequences() {
        let (mut p, mut out) = (Parser::default(), Vec::new());
        p.feed(b"\x1b[", &mut out);
        assert!(out.is_empty() && p.pending());
        p.feed(b"B", &mut out);
        assert_eq!(out, keys(&[Key::Down]));
        assert!(!p.pending());
    }

    #[test]
    fn mouse_reports() {
        assert_eq!(parse(b"\x1b[<0;10;5M"), [Event::Mouse(Mouse::Press, 9, 4)]);
        assert_eq!(parse(b"\x1b[<65;1;1M"), [Event::Mouse(Mouse::ScrollDown, 0, 0)]);
        assert!(parse(b"\x1b[<0;10;5m").is_empty());
        assert!(parse(b"\x1b[<0;0;0M").is_empty());
    }

    #[test]
    fn paste_and_background() {
        assert_eq!(parse(b"\x1b[200~a\x1b[Ab\x1b[201~"), [Event::Paste("a\x1b[Ab".into())]);
        assert_eq!(
            parse(b"\x1b]11;rgb:1e1e/2020/ffff\x07"),
            [Event::Background(Color::rgb(0x1e, 0x20, 0xff))]
        );
        assert_eq!(parse(b"\x1b]11;rgb:00/00/00\x1b\\q").len(), 2);
    }

    #[test]
    fn garbage_never_panics() {
        for seed in 0u32..4000 {
            let mut x = seed.wrapping_mul(2654435761) | 1;
            let bytes: Vec<u8> = (0..24)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    if x & 3 == 0 { b"\x1b[]<;~M0"[(x >> 8) as usize % 8] } else { (x >> 16) as u8 }
                })
                .collect();
            parse(&bytes);
        }
    }
}
