//! Color themes: the built-in ones, and `.theme` files from btop.

use crate::term::buffer::{Color, Style};
use std::path::Path;

/// A gradient sampled at whole percents.
#[derive(Clone)]
pub struct Ramp([Color; 101]);

impl Ramp {
    fn new(stops: [Color; 3]) -> Ramp {
        Ramp(std::array::from_fn(|i| {
            let t = i as f32 / 50.0;
            if t <= 1.0 { stops[0].mix(stops[1], t) } else { stops[1].mix(stops[2], t - 1.0) }
        }))
    }

    /// Fades in from a darker shade of one color.
    pub fn flat(c: Color) -> Ramp {
        Ramp::new([c.mix(Color::hex(0), 0.25), c, c])
    }

    /// `t` runs from 0 to 1.
    pub fn at(&self, t: f32) -> Color {
        self.0[(t.clamp(0.0, 1.0) * 100.0).round() as usize]
    }

    pub fn pct(&self, p: f32) -> Color {
        self.at(p / 100.0)
    }
}

#[derive(Clone)]
pub struct Theme {
    pub bg: Color,
    pub fg: Color,
    pub dim: Color,
    pub faint: Color,
    pub border: Color,
    pub accent: Color,
    pub sel_bg: Color,
    pub sel_fg: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
    pub cpu: Ramp,
    pub gpu: Ramp,
    pub mem: Ramp,
    pub power: Ramp,
    pub down: Ramp,
    pub up: Ramp,
    pub temp: Ramp,
    /// App, wired, compressed, cached.
    pub segments: [Color; 4],
    pub read: Color,
    pub write: Color,
}

impl Theme {
    pub fn text(&self) -> Style {
        Style::fg(self.fg)
    }
    pub fn muted(&self) -> Style {
        Style::fg(self.dim)
    }
    pub fn quiet(&self) -> Style {
        Style::fg(self.faint)
    }

    /// Let the terminal's own background show through.
    pub fn transparent(mut self) -> Theme {
        self.bg = Color::DEFAULT;
        self
    }
}

/// What a built-in theme is made of; everything else is derived.
struct Palette {
    name: &'static str,
    bg: u32,
    fg: u32,
    dim: u32,
    faint: u32,
    border: u32,
    sel: u32,
    red: u32,
    orange: u32,
    yellow: u32,
    green: u32,
    cyan: u32,
    blue: u32,
    purple: u32,
    pink: u32,
}

macro_rules! palettes {
    ($($name:literal: $bg:literal $fg:literal $dim:literal $faint:literal $border:literal $sel:literal
       | $red:literal $orange:literal $yellow:literal $green:literal
         $cyan:literal $blue:literal $purple:literal $pink:literal;)*) => {
        &[$(Palette {
            name: $name, bg: $bg, fg: $fg, dim: $dim, faint: $faint, border: $border, sel: $sel,
            red: $red, orange: $orange, yellow: $yellow, green: $green,
            cyan: $cyan, blue: $blue, purple: $purple, pink: $pink,
        }),*]
    };
}

const PALETTES: &[Palette] = palettes! {
    "mtop-dark": 0x0b0d12 0xe6e9f0 0x929aad 0x5b6377 0x2a303d 0x1d2432
        | 0xf4556b 0xff9457 0xf7c65b 0x4ade9b 0x3dd6c6 0x5b9dff 0xa27bff 0xf76fc0;
    "mtop-light": 0xfbfbfd 0x1d2130 0x5c6477 0x959caf 0xd3d8e2 0xe4eaf8
        | 0xd92c48 0xd9661f 0xb98300 0x0f9d63 0x0b9a94 0x2563eb 0x7c3aed 0xc82a8d;
    "catppuccin-mocha": 0x1e1e2e 0xcdd6f4 0xa6adc8 0x6c7086 0x45475a 0x313244
        | 0xf38ba8 0xfab387 0xf9e2af 0xa6e3a1 0x94e2d5 0x89b4fa 0xcba6f7 0xf5c2e7;
    "catppuccin-latte": 0xeff1f5 0x4c4f69 0x6c6f85 0x9ca0b0 0xbcc0cc 0xdce0e8
        | 0xd20f39 0xfe640b 0xdf8e1d 0x40a02b 0x179299 0x1e66f5 0x8839ef 0xea76cb;
    "tokyo-night": 0x1a1b26 0xc0caf5 0x9aa5ce 0x565f89 0x3b4261 0x283457
        | 0xf7768e 0xff9e64 0xe0af68 0x9ece6a 0x7dcfff 0x7aa2f7 0xbb9af7 0xff75a0;
    "gruvbox-dark": 0x282828 0xebdbb2 0xa89984 0x7c6f64 0x504945 0x3c3836
        | 0xfb4934 0xfe8019 0xfabd2f 0xb8bb26 0x8ec07c 0x83a598 0xd3869b 0xe8a0b4;
    "nord": 0x2e3440 0xeceff4 0xaeb7c7 0x6b7690 0x434c5e 0x3b4252
        | 0xbf616a 0xd08770 0xebcb8b 0xa3be8c 0x8fbcbb 0x81a1c1 0xb48ead 0xc9a3c1;
    "dracula": 0x282a36 0xf8f8f2 0xb0b4cc 0x6272a4 0x44475a 0x3a3d4f
        | 0xff5555 0xffb86c 0xf1fa8c 0x50fa7b 0x8be9fd 0x7fb2ff 0xbd93f9 0xff79c6;
    "rose-pine": 0x191724 0xe0def4 0x908caa 0x6e6a86 0x403d52 0x26233a
        | 0xeb6f92 0xea9a97 0xf6c177 0x95b1ac 0x9ccfd8 0x5b9fc0 0xc4a7e7 0xebbcba;
    "one-dark": 0x282c34 0xabb2bf 0x8b93a1 0x5c6370 0x3e4451 0x333842
        | 0xe06c75 0xd19a66 0xe5c07b 0x98c379 0x56b6c2 0x61afef 0xc678dd 0xe77fbd;
};

pub const DARK: &str = "mtop-dark";
pub const LIGHT: &str = "mtop-light";
/// Match the terminal's background.
pub const AUTO: &str = "auto";

impl From<&Palette> for Theme {
    fn from(p: &Palette) -> Theme {
        let c = Color::hex;
        let mid = |a: u32, b: u32| c(a).mix(c(b), 0.5);
        Theme {
            bg: c(p.bg),
            fg: c(p.fg),
            dim: c(p.dim),
            faint: c(p.faint),
            border: c(p.border),
            accent: c(p.cyan),
            sel_bg: c(p.sel),
            sel_fg: c(p.fg),
            good: c(p.green),
            warn: c(p.yellow),
            bad: c(p.red),
            cpu: Ramp::new([c(p.cyan), c(p.yellow), c(p.red)]),
            gpu: Ramp::new([c(p.purple), mid(p.purple, p.pink), c(p.pink)]),
            mem: Ramp::new([c(p.blue), mid(p.blue, p.cyan), c(p.cyan)]),
            power: Ramp::new([c(p.yellow), c(p.orange), c(p.red)]),
            down: Ramp::new([c(p.blue), mid(p.blue, p.cyan), c(p.cyan)]),
            up: Ramp::new([c(p.pink), mid(p.pink, p.purple), c(p.purple)]),
            temp: Ramp::new([c(p.green), c(p.yellow), c(p.red)]),
            segments: [c(p.blue), c(p.purple), c(p.orange), c(p.cyan).mix(c(p.bg), 0.45)],
            read: c(p.green),
            write: c(p.orange),
        }
    }
}

pub fn builtin(name: &str) -> Option<Theme> {
    PALETTES.iter().find(|p| p.name == name).map(Theme::from)
}

/// Every theme the user can pick: built-in, then `*.theme` files in `dir`.
pub fn names(dir: Option<&Path>) -> Vec<String> {
    let mut out = vec![AUTO.to_string()];
    out.extend(PALETTES.iter().map(|p| p.name.to_string()));
    let mut files: Vec<String> = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".theme")?.to_string()))
        .filter(|n| !out.contains(n))
        .collect();
    files.sort();
    out.extend(files);
    out
}

/// Look a theme up by name. `light` decides what `auto` means.
pub fn load(name: &str, dir: Option<&Path>, light: bool) -> Option<Theme> {
    if name == AUTO {
        return builtin(if light { LIGHT } else { DARK });
    }
    builtin(name).or_else(|| {
        // Names come from the config file; don't let one leave the directory.
        if name.contains('/') {
            return None;
        }
        let text = std::fs::read_to_string(dir?.join(format!("{name}.theme"))).ok()?;
        Some(from_btop(&text))
    })
}

/// Lines like `theme[cpu_start]="#4897d4"`. Missing entries keep our defaults.
fn from_btop(text: &str) -> Theme {
    let get = |key: &str| -> Option<Color> {
        text.lines().find_map(|l| {
            let (k, v) = l.trim().strip_prefix("theme[")?.split_once("]=")?;
            if k != key {
                return None;
            }
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'');
            // "R G B" in decimal is the other spelling btop accepts.
            Color::parse(v).or_else(|| {
                let mut n = v.split_whitespace().map(|n| n.parse().ok());
                Some(Color::rgb(n.next()??, n.next()??, n.next()??))
            })
        })
    };
    let base = builtin(DARK).expect("default theme");
    let ramp = |name: &str, fallback: &Ramp| -> Ramp {
        let Some(start) = get(&format!("{name}_start")) else { return fallback.clone() };
        let end = get(&format!("{name}_end")).unwrap_or(start);
        let mid = get(&format!("{name}_mid")).unwrap_or(start.mix(end, 0.5));
        Ramp::new([start, mid, end])
    };
    let bg = get("main_bg").unwrap_or(Color::DEFAULT);
    let fg = get("main_fg").unwrap_or(base.fg);
    let ink = if bg.is_default() { base.bg } else { bg };
    let faint = get("inactive_fg").unwrap_or(fg.mix(ink, 0.6));
    let (cpu, mem) = (ramp("cpu", &base.cpu), ramp("used", &base.mem));
    let (gpu, cached) = (ramp("process", &base.gpu), ramp("cached", &base.mem));
    Theme {
        bg,
        fg,
        dim: fg.mix(ink, 0.35),
        faint,
        border: get("div_line").unwrap_or(faint),
        accent: get("hi_fg").unwrap_or(base.accent),
        sel_bg: get("selected_bg").unwrap_or(base.sel_bg),
        sel_fg: get("selected_fg").unwrap_or(fg),
        good: cpu.at(0.0),
        warn: cpu.at(0.5),
        bad: cpu.at(1.0),
        power: ramp("temp", &base.power),
        down: ramp("download", &base.down),
        up: ramp("upload", &base.up),
        temp: ramp("temp", &base.temp),
        segments: [mem.at(0.5), gpu.at(0.5), ramp("available", &base.power).at(0.5), cached.at(0.5)],
        read: ramp("free", &base.temp).at(0.5),
        write: mem.at(1.0),
        cpu,
        gpu,
        mem,
    }
}

/// Whether text on this background should be dark.
pub fn is_light(bg: Color) -> bool {
    let (r, g, b) = bg.channels();
    r as u32 * 299 + g as u32 * 587 + b as u32 * 114 > 140_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramps_hit_their_stops() {
        let (a, b, c) = (Color::hex(0), Color::hex(0x808080), Color::hex(0xffffff));
        let r = Ramp::new([a, b, c]);
        assert_eq!((r.at(0.0), r.at(0.5), r.at(1.0)), (a, b, c));
        assert_eq!(r.at(7.0), c);
        assert_eq!(r.at(f32::NAN), a);
    }

    #[test]
    fn btop_theme() {
        let t = from_btop(
            "# comment\ntheme[main_bg]=\"#00\"\ntheme[main_fg]=\"200 201 202\"\ntheme[cpu_start]=\"#112233\"\ntheme[cpu_end]=\"#445566\"\n",
        );
        assert_eq!(t.bg, Color::rgb(0, 0, 0));
        assert_eq!(t.fg, Color::rgb(200, 201, 202));
        assert_eq!(t.cpu.at(0.0), Color::hex(0x112233));
        assert_eq!(t.cpu.at(1.0), Color::hex(0x445566));
    }

    #[test]
    fn lookup() {
        assert!(names(None).iter().all(|n| load(n, None, false).is_some()));
        assert!(load("../../etc/passwd", Some(Path::new("/tmp")), false).is_none());
        assert!(is_light(Color::hex(0xfbfbfd)) && !is_light(Color::hex(0x0b0d12)));
    }

    /// WCAG contrast, so no theme ships text that's hard to read.
    #[test]
    fn body_text_is_readable() {
        let lum = |c: Color| {
            let f = |v: u8| {
                let v = v as f64 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            let (r, g, b) = c.channels();
            0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
        };
        let contrast = |a: Color, b: Color| {
            let (a, b) = (lum(a), lum(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for p in PALETTES {
            let t = Theme::from(p);
            assert!(contrast(t.fg, t.bg) >= 6.0, "{} fg {:.1}", p.name, contrast(t.fg, t.bg));
            assert!(contrast(t.dim, t.bg) >= 4.0, "{} dim {:.1}", p.name, contrast(t.dim, t.bg));
            assert!(contrast(t.sel_fg, t.sel_bg) >= 4.5, "{} sel", p.name);
        }
    }
}
