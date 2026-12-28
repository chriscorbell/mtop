//! Command line arguments.

use crate::config::{INTERVALS, Panel, Sort, theme_dir};
use crate::theme;
use std::path::PathBuf;

const HELP: &str = "\
mtop, a system monitor for Apple Silicon

Usage: mtop [options]

  -i, --interval SECONDS   time between updates, 0.1 to 60 (default 1)
  -t, --theme NAME         color theme, or \"list\" to see them all
  -f, --filter TEXT        start with a process filter, such as \"cpu>10 user:root\"
  -s, --sort COLUMN        cpu, gpu, memory, power, network, disk, threads, time, pid, name, user
      --tree               start in the tree view
      --panels LIST        panels to show, such as cpu,memory,processes
      --no-mouse           leave the mouse to the terminal

  -j, --json               print readings as JSON, one object per line, instead of the screen
  -n, --count N            stop after N readings (default 1 with --json, where 0 means never)
      --svg FILE           save the screen as an SVG after N readings (default 5)
      --size WxH           screen size for --svg (default 160x48)
      --keys KEYS          keys to press before --svg, such as \"t/cargo<enter>\"
      --bench              print how long each kind of reading takes

      --demo               show a made-up Mac
  -h, --help
  -V, --version

Press ? inside mtop for the keys. Settings live in ~/.config/mtop/config.toml.
Run it with sudo to see the details of processes that belong to other users.
";

#[derive(Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Screen,
    Json,
    Svg(PathBuf),
    Bench,
}

#[derive(Debug, Default)]
pub struct Args {
    pub mode: Mode,
    pub interval_ms: Option<u64>,
    pub theme: Option<String>,
    pub filter: Option<String>,
    pub sort: Option<Sort>,
    pub tree: bool,
    pub panels: Option<Vec<Panel>>,
    pub no_mouse: bool,
    pub count: Option<usize>,
    pub size: Option<(u16, u16)>,
    pub keys: Option<String>,
    pub demo: bool,
}

#[derive(Debug)]
pub enum Command {
    Run(Args),
    Print(String),
}

pub fn parse(args: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut out = Args::default();
    let mut args = args;
    while let Some(arg) = args.next() {
        // Accept both `--key value` and `--key=value`.
        let (key, mut inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (arg, None),
        };
        let mut value =
            |what: &str| inline.take().or_else(|| args.next()).ok_or_else(|| format!("{key} needs {what}"));
        match key.as_str() {
            "-h" | "--help" => return Ok(Command::Print(HELP.into())),
            "-V" | "--version" => {
                return Ok(Command::Print(concat!("mtop ", env!("CARGO_PKG_VERSION"), "\n").into()));
            }
            "-i" | "--interval" => {
                let v = value("a number of seconds")?;
                let secs: f64 = v
                    .trim_end_matches('s')
                    .parse()
                    .map_err(|_| format!("\"{v}\" isn't a number of seconds"))?;
                if !(0.1..=60.0).contains(&secs) {
                    return Err("the interval must be between 0.1 and 60 seconds".into());
                }
                out.interval_ms = Some((secs * 1000.0) as u64);
            }
            "-t" | "--theme" => {
                let v = value("a theme name")?;
                let names = theme::names(theme_dir().as_deref());
                if v == "list" {
                    return Ok(Command::Print(names.join("\n") + "\n"));
                }
                if !names.contains(&v) {
                    return Err(format!("no theme called \"{v}\". Run mtop --theme list"));
                }
                out.theme = Some(v);
            }
            "-f" | "--filter" => out.filter = Some(value("some text")?),
            "-s" | "--sort" => {
                let v = value("a column")?;
                let found =
                    Sort::ALL.into_iter().find(|s| s.key() == v || s.key().starts_with(&v) && v.len() > 2);
                out.sort = Some(found.ok_or_else(|| format!("can't sort by \"{v}\""))?);
            }
            "--tree" => out.tree = true,
            "--panels" => {
                let v = value("a list of panels")?;
                let mut shown = Vec::new();
                for name in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let p = Panel::ALL.into_iter().find(|p| p.key() == name);
                    shown.push(p.ok_or_else(|| {
                        format!(
                            "no panel called \"{name}\". There's {}",
                            Panel::ALL.map(Panel::key).join(", ")
                        )
                    })?);
                }
                if shown.is_empty() {
                    return Err("--panels needs at least one panel".into());
                }
                out.panels = Some(Panel::ALL.into_iter().filter(|p| shown.contains(p)).collect());
            }
            "--no-mouse" => out.no_mouse = true,
            "-j" | "--json" => out.mode = Mode::Json,
            "--bench" => out.mode = Mode::Bench,
            "--svg" => out.mode = Mode::Svg(value("a file name")?.into()),
            "--size" => {
                let v = value("a size, such as 160x48")?;
                let size = v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                out.size = match size {
                    Some((w, h)) if (24..=1000).contains(&w) && (5..=500).contains(&h) => Some((w, h)),
                    _ => return Err(format!("\"{v}\" isn't a size like 160x48")),
                };
            }
            "--keys" => out.keys = Some(value("some keys")?),
            "-n" | "--count" => {
                let v = value("a number")?;
                out.count = match v.parse() {
                    Ok(n) => Some(n),
                    _ => return Err(format!("\"{v}\" isn't a number of readings")),
                };
            }
            "--demo" => out.demo = true,
            _ => return Err(format!("unknown option {key}")),
        }
        if inline.is_some() {
            return Err(format!("{key} doesn't take a value"));
        }
    }
    if out.count == Some(0) && out.mode != Mode::Json {
        return Err("only --json can go on forever with -n 0".into());
    }
    Ok(Command::Run(out))
}

impl Args {
    /// The interval to run at: from the command line, or else the settings.
    pub fn interval(&self, configured: u64) -> u64 {
        self.interval_ms.unwrap_or(configured).clamp(100, INTERVALS[INTERVALS.len() - 1].max(60_000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &str) -> Result<Args, String> {
        match parse(s.split_whitespace().map(String::from))? {
            Command::Run(a) => Ok(a),
            Command::Print(t) => Err(t),
        }
    }

    #[test]
    fn options() {
        let a = run("-i 0.5 --sort=mem --panels cpu,processes --json -n 3 --size 100x30").unwrap();
        assert_eq!(
            (a.interval_ms, a.sort, a.count, a.size),
            (Some(500), Some(Sort::Mem), Some(3), Some((100, 30)))
        );
        assert_eq!(a.panels, Some(vec![Panel::Cpu, Panel::Proc]));
        assert_eq!(a.mode, Mode::Json);
        assert_eq!(run("-n 0 -j").unwrap().count, Some(0));
        assert_eq!(run("--svg out.svg").unwrap().mode, Mode::Svg("out.svg".into()));
    }

    #[test]
    fn mistakes_are_explained() {
        for bad in [
            "-i",
            "-i x",
            "-i 0",
            "--sort zz",
            "--panels x",
            "--panels ,",
            "--size 5",
            "-n 0",
            "--nope",
            "--tree=1",
            "-t nope",
        ] {
            let e = run(bad).unwrap_err();
            assert!(!e.is_empty() && e.len() < 160, "{bad}: {e}");
        }
        assert!(run("--help").unwrap_err().contains("Usage"));
    }
}
