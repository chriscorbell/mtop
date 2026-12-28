//! Settings: a flat `key = value` file (a subset of TOML) and the table that
//! drives both that file and the options menu.

use crate::model::Host;
use crate::theme;
use std::fmt::Write as _;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Cpu,
    Gpu,
    Mem,
    Power,
    Net,
    Disk,
    Proc,
}

impl Panel {
    pub const ALL: [Panel; 7] =
        [Panel::Cpu, Panel::Gpu, Panel::Mem, Panel::Power, Panel::Net, Panel::Disk, Panel::Proc];

    pub fn key(self) -> &'static str {
        match self {
            Panel::Cpu => "cpu",
            Panel::Gpu => "gpu",
            Panel::Mem => "memory",
            Panel::Power => "power",
            Panel::Net => "network",
            Panel::Disk => "disks",
            Panel::Proc => "processes",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    /// What it uses right now.
    Cpu,
    /// What it has used on average since it started, which moves around less.
    CpuLazy,
    Gpu,
    Mem,
    Power,
    Net,
    Disk,
    Threads,
    Time,
    Pid,
    Name,
    User,
}

impl Sort {
    pub const ALL: [Sort; 12] = [
        Sort::Cpu,
        Sort::CpuLazy,
        Sort::Gpu,
        Sort::Mem,
        Sort::Power,
        Sort::Net,
        Sort::Disk,
        Sort::Threads,
        Sort::Time,
        Sort::Pid,
        Sort::Name,
        Sort::User,
    ];

    pub fn key(self) -> &'static str {
        match self {
            // The names btop uses.
            Sort::Cpu => "cpu direct",
            Sort::CpuLazy => "cpu lazy",
            Sort::Gpu => "gpu",
            Sort::Mem => "memory",
            Sort::Power => "power",
            Sort::Net => "network",
            Sort::Disk => "disk",
            Sort::Threads => "threads",
            Sort::Time => "time",
            Sort::Pid => "pid",
            Sort::Name => "name",
            Sort::User => "user",
        }
    }

    /// Accepts the start of a name too, so "cpu" and "mem" work.
    pub fn find(name: &str) -> Option<Sort> {
        let name = name.replace('-', " ");
        let named = |s: &Sort| s.key() == name;
        let short = |s: &Sort| name.len() > 2 && s.key().starts_with(&name);
        Sort::ALL.into_iter().find(named).or_else(|| Sort::ALL.into_iter().find(short))
    }

    /// The column that shows what this sorts by.
    pub fn column(self) -> Sort {
        if self == Sort::CpuLazy { Sort::Cpu } else { self }
    }

    /// Text columns read best A to Z, numbers largest first.
    pub fn descends(self) -> bool {
        !matches!(self, Sort::Pid | Sort::Name | Sort::User)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Clock {
    H24,
    H12,
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub theme: String,
    pub transparent: bool,
    pub interval_ms: u64,
    pub blocks: bool,
    pub sparklines: bool,
    pub fahrenheit: bool,
    pub clock: Clock,
    pub bits: bool,
    pub cpu_of_machine: bool,
    pub show_args: bool,
    pub tree: bool,
    pub only_mine: bool,
    pub mouse: bool,
    pub sort: Sort,
    pub reverse: bool,
    pub panels: Vec<Panel>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme: theme::AUTO.into(),
            transparent: false,
            interval_ms: 1000,
            blocks: false,
            sparklines: true,
            fahrenheit: false,
            clock: Clock::H24,
            bits: false,
            // Like btop, for this and the order.
            cpu_of_machine: true,
            show_args: true,
            tree: false,
            only_mine: false,
            mouse: true,
            sort: Sort::CpuLazy,
            reverse: false,
            panels: Panel::ALL.to_vec(),
        }
    }
}

/// What the keys and the options menu step through, in milliseconds. The file
/// and the command line can go up to `MAX_INTERVAL`.
const INTERVAL_STEP: u64 = 100;
const LONGEST_STEP: u64 = 2000;
pub const MIN_INTERVAL: u64 = 100;
pub const MAX_INTERVAL: u64 = 60_000;

/// How a setting is read, written and stepped through in the options menu.
pub struct Setting {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    kind: Kind,
}

type Flag = fn(&mut Config) -> &mut bool;

enum Kind {
    Theme,
    Interval,
    Bool(Flag),
    /// A bool whose two states have names: off, then on.
    Either(Flag, &'static str, &'static str),
    Clock,
}

const fn setting(key: &'static str, label: &'static str, help: &'static str, kind: Kind) -> Setting {
    Setting { key, label, help, kind }
}

pub static SETTINGS: &[Setting] = &[
    setting("theme", "Theme", "Auto follows the terminal. btop themes work too", Kind::Theme),
    setting(
        "transparent",
        "Transparent background",
        "Use the terminal's own background",
        Kind::Bool(|c| &mut c.transparent),
    ),
    setting("interval_ms", "Update every", "Also on - and =", Kind::Interval),
    setting(
        "graph",
        "Graph style",
        "Blocks suit fonts without braille",
        Kind::Either(|c| &mut c.blocks, "braille", "blocks"),
    ),
    setting(
        "sparklines",
        "Process sparklines",
        "Recent CPU use beside each process",
        Kind::Bool(|c| &mut c.sparklines),
    ),
    setting("temperature", "Temperature", "", Kind::Either(|c| &mut c.fahrenheit, "celsius", "fahrenheit")),
    setting("clock", "Clock", "", Kind::Clock),
    setting("network_units", "Network units", "", Kind::Either(|c| &mut c.bits, "bytes", "bits")),
    setting(
        "cpu_percent",
        "Process CPU %",
        "Of one core like top, or of the whole machine like btop",
        Kind::Either(|c| &mut c.cpu_of_machine, "core", "machine"),
    ),
    setting(
        "show_args",
        "Command arguments",
        "Show arguments after process names",
        Kind::Bool(|c| &mut c.show_args),
    ),
    setting("tree", "Process tree", "Group processes under their parents", Kind::Bool(|c| &mut c.tree)),
    setting("only_mine", "Only my processes", "", Kind::Bool(|c| &mut c.only_mine)),
    setting("mouse", "Mouse", "Takes effect the next time mtop starts", Kind::Bool(|c| &mut c.mouse)),
];

impl Setting {
    pub fn value(&self, c: &Config) -> String {
        // The accessors hand out `&mut`, so read through a copy.
        let get = |f: Flag| *f(&mut c.clone());
        match self.kind {
            Kind::Theme => c.theme.clone(),
            Kind::Interval => c.interval_ms.to_string(),
            Kind::Bool(f) => get(f).to_string(),
            Kind::Either(f, off, on) => if get(f) { on } else { off }.into(),
            Kind::Clock => match c.clock {
                Clock::H24 => "24h",
                Clock::H12 => "12h",
                Clock::Off => "off",
            }
            .into(),
        }
    }

    /// For the menu.
    pub fn display(&self, c: &Config) -> String {
        match self.kind {
            Kind::Interval => format!("{} s", c.interval_ms as f64 / 1000.0),
            Kind::Bool(_) => if self.value(c) == "true" { "on" } else { "off" }.into(),
            _ => self.value(c),
        }
    }

    fn set(&self, c: &mut Config, v: &str) -> Result<(), String> {
        let bad = || Err(format!("{}: can't use \"{v}\"", self.key));
        match self.kind {
            Kind::Theme => c.theme = v.into(),
            Kind::Interval => match v.parse::<u64>() {
                Ok(ms) => c.interval_ms = ms.clamp(MIN_INTERVAL, MAX_INTERVAL),
                Err(_) => return bad(),
            },
            Kind::Bool(f) => match v {
                "true" => *f(c) = true,
                "false" => *f(c) = false,
                _ => return bad(),
            },
            Kind::Either(f, off, on) => match v {
                _ if v == off => *f(c) = false,
                _ if v == on => *f(c) = true,
                _ => return bad(),
            },
            Kind::Clock => match v {
                "24h" => c.clock = Clock::H24,
                "12h" => c.clock = Clock::H12,
                "off" => c.clock = Clock::Off,
                _ => return bad(),
            },
        }
        Ok(())
    }

    /// Move to the next or previous value.
    pub fn step(&self, c: &mut Config, forward: bool, themes: &[String]) {
        let cycle = |len: usize, at: usize| if forward { (at + 1) % len } else { (at + len - 1) % len };
        match self.kind {
            Kind::Theme => {
                let at = themes.iter().position(|t| *t == c.theme).unwrap_or(0);
                if !themes.is_empty() {
                    c.theme = themes[cycle(themes.len(), at)].clone();
                }
            }
            Kind::Interval => c.interval_ms = step_interval(c.interval_ms, forward),
            Kind::Bool(f) | Kind::Either(f, _, _) => {
                let v = f(c);
                *v = !*v;
            }
            Kind::Clock => {
                const ALL: [Clock; 3] = [Clock::H24, Clock::H12, Clock::Off];
                let at = ALL.iter().position(|k| *k == c.clock).unwrap_or(0);
                c.clock = ALL[cycle(3, at)];
            }
        }
    }
}

/// The next multiple of 100 ms, stopping at either end like btop does. Longer
/// intervals can only come from the file, so those aren't cut short by `=`.
pub fn step_interval(ms: u64, longer: bool) -> u64 {
    if longer {
        ((ms / INTERVAL_STEP + 1) * INTERVAL_STEP).min(LONGEST_STEP.max(ms))
    } else {
        (ms.saturating_sub(1) / INTERVAL_STEP * INTERVAL_STEP).clamp(MIN_INTERVAL, LONGEST_STEP)
    }
}

impl Config {
    /// How many cores make up 100% when showing what a process uses.
    pub fn cores(&self, host: &Host) -> f32 {
        if self.cpu_of_machine { host.core_count().max(1) as f32 } else { 1.0 }
    }

    /// Read settings from text, collecting complaints about lines that make no
    /// sense instead of giving up.
    pub fn parse(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let mut problems = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = strip_comment(line).trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                problems.push(format!("line {}: expected key = value", n + 1));
                continue;
            };
            let (key, value) = (key.trim(), value.trim().trim_matches('"'));
            let result = match key {
                "sort" => match Sort::find(value) {
                    Some(s) => {
                        c.sort = s;
                        Ok(())
                    }
                    None => Err(format!("sort: no column called \"{value}\"")),
                },
                "reverse" => {
                    c.reverse = value == "true";
                    Ok(())
                }
                "panels" => {
                    let names: Vec<&str> = value
                        .trim_matches(['[', ']'])
                        .split(',')
                        .map(|s| s.trim().trim_matches('"'))
                        .collect();
                    c.panels = Panel::ALL.into_iter().filter(|p| names.contains(&p.key())).collect();
                    match names.iter().find(|n| !n.is_empty() && Panel::ALL.iter().all(|p| p.key() != **n)) {
                        Some(n) => Err(format!("panels: no panel called \"{n}\"")),
                        None => Ok(()),
                    }
                }
                _ => match SETTINGS.iter().find(|s| s.key == key) {
                    Some(s) => s.set(&mut c, value),
                    None => Err(format!("unknown setting \"{key}\"")),
                },
            };
            if let Err(e) = result {
                problems.push(format!("line {}: {e}", n + 1));
            }
        }
        if c.panels.is_empty() {
            c.panels = Panel::ALL.to_vec();
        }
        (c, problems)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from(
            "# mtop settings. mtop rewrites this file when you change something in the app.\n\n",
        );
        let mut line = |help: &str, key: &str, value: String| {
            if !help.is_empty() {
                let _ = writeln!(out, "# {help}");
            }
            let bare =
                value.starts_with('[') || value.parse::<u64>().is_ok() || value == "true" || value == "false";
            let _ = if bare {
                writeln!(out, "{key} = {value}\n")
            } else {
                writeln!(out, "{key} = \"{value}\"\n")
            };
        };
        for s in SETTINGS {
            line(s.help, s.key, s.value(self));
        }
        line("Lazy is the average since a process started", "sort", self.sort.key().into());
        line("Flip that column's usual direction", "reverse", self.reverse.to_string());
        let panels: Vec<String> = self.panels.iter().map(|p| format!("\"{}\"", p.key())).collect();
        line("Panels to show", "panels", format!("[{}]", panels.join(", ")));
        out
    }

    pub fn load() -> (Config, Vec<String>) {
        match file().and_then(|f| std::fs::read_to_string(f).ok()) {
            Some(text) => Config::parse(&text),
            None => (Config::default(), Vec::new()),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = file() else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Write beside the file and rename, so a crash can't leave half of it.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(tmp, path)
    }
}

fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

fn dir() -> Option<PathBuf> {
    let set = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    set("MTOP_CONFIG_DIR")
        .or_else(|| Some(set("XDG_CONFIG_HOME")?.join("mtop")))
        .or_else(|| Some(set("HOME")?.join(".config/mtop")))
}

pub fn file() -> Option<PathBuf> {
    Some(dir()?.join("config.toml"))
}

pub fn theme_dir() -> Option<PathBuf> {
    Some(dir()?.join("themes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut c = Config {
            theme: "nord".into(),
            interval_ms: 2000,
            sort: Sort::Gpu,
            reverse: true,
            panels: vec![Panel::Cpu, Panel::Proc],
            clock: Clock::H12,
            ..Config::default()
        };
        // Flip every switch, so a setting that isn't saved shows up here.
        for s in SETTINGS.iter().filter(|s| matches!(s.kind, Kind::Bool(_) | Kind::Either(..))) {
            s.step(&mut c, true, &[]);
        }
        let (back, problems) = Config::parse(&c.to_text());
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(back, c);
    }

    #[test]
    fn bad_lines_are_reported_and_skipped() {
        let (c, problems) = Config::parse(
            "interval_ms = fast\ntree = true # yes\nnonsense\nfoo = 1\nsort = \"size\"\npanels = [\"cpu\", \"x\"]",
        );
        assert!(c.tree);
        assert_eq!(c.interval_ms, 1000);
        assert_eq!(c.panels, [Panel::Cpu]);
        assert_eq!(problems.len(), 5, "{problems:?}");
    }

    #[test]
    fn sort_names() {
        for (name, sort) in [
            ("cpu", Some(Sort::Cpu)),
            ("cpu lazy", Some(Sort::CpuLazy)),
            ("cpu-lazy", Some(Sort::CpuLazy)),
            ("mem", Some(Sort::Mem)),
            ("pid", Some(Sort::Pid)),
            ("p", None),
            ("size", None),
        ] {
            assert_eq!(Sort::find(name), sort, "{name}");
        }
        assert!(Sort::ALL.iter().all(|s| Sort::find(s.key()) == Some(*s)));
    }

    #[test]
    fn stepping() {
        for (ms, shorter, longer) in [
            (100, 100, 200),
            (250, 200, 300),
            (1000, 900, 1100),
            (1900, 1800, 2000),
            (2000, 1900, 2000),
            // Set by hand.
            (5000, 2000, 5000),
        ] {
            assert_eq!((step_interval(ms, false), step_interval(ms, true)), (shorter, longer), "{ms}");
        }
        let mut c = Config::default();
        let themes = theme::names(None);
        let s = SETTINGS.iter().find(|s| s.key == "theme").unwrap();
        s.step(&mut c, false, &themes);
        assert_eq!(&c.theme, themes.last().unwrap());
        s.step(&mut c, true, &themes);
        assert_eq!(c.theme, "auto");
    }
}
