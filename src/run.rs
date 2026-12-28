//! The main loop: one thread takes readings, this one draws and handles keys.

use crate::app::App;
use crate::cli::{Args, Mode};
use crate::config::Config;
use crate::demo::Demo;
use crate::model::Snapshot;
use crate::source::Source;
use crate::term::buffer::Buffer;
use crate::term::input::{Event, Parser};
use crate::term::render::{Depth, Renderer};
use crate::term::tty::{self, Tty, Waker};
use crate::{json, svg, theme, ui};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A lone Esc looks like the start of a longer sequence until this much time
/// has passed.
const ESC_WAIT: Duration = Duration::from_millis(25);
/// The first rates come quickly; waiting a whole interval would feel slow.
const WARM_UP: Duration = Duration::from_millis(250);
const DEMO_HISTORY: usize = 400;

pub fn run(args: Args) -> io::Result<()> {
    let (mut cfg, problems) = Config::load();
    cfg.interval_ms = args.interval(cfg.interval_ms);
    match &args.mode {
        Mode::Json => print_json(&args, &cfg),
        Mode::Bench => bench(&args, &cfg),
        Mode::Svg(path) => save_svg(&args, cfg, path),
        Mode::Screen => screen(&args, cfg, &problems),
    }
}

/// Settings from the command line apply to this run only.
fn apply(args: &Args, cfg: &mut Config) {
    if let Some(t) = &args.theme {
        cfg.theme = t.clone();
    }
    if let Some(s) = args.sort {
        (cfg.sort, cfg.reverse) = (s, false);
    }
    if let Some(p) = &args.panels {
        cfg.panels = p.clone();
    }
    cfg.tree |= args.tree;
    cfg.mouse &= !args.no_mouse;
}

fn open(demo: bool, step: Option<f64>) -> io::Result<Box<dyn Source>> {
    if demo {
        return Ok(Box::new(Demo::new(step)));
    }
    #[cfg(target_os = "macos")]
    return Ok(Box::new(crate::mac::Mac::new()));
    #[cfg(not(target_os = "macos"))]
    return Err(io::Error::other("this is a macOS program. Use --demo to look around anyway"));
}

fn print_json(args: &Args, cfg: &Config) -> io::Result<()> {
    let mut source = open(args.demo, None)?;
    source.sample();
    let mut out = io::stdout().lock();
    let every = Duration::from_millis(cfg.interval_ms);
    let mut next = Instant::now() + every;
    let mut left = args.count.unwrap_or(1);
    loop {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        next += every;
        writeln!(out, "{}", json::snapshot(&source.sample()))?;
        out.flush()?;
        // Starting from zero, this never gets to one.
        if left == 1 {
            return Ok(());
        }
        left = left.saturating_sub(1);
    }
}

fn bench(args: &Args, cfg: &Config) -> io::Result<()> {
    let n = args.count.unwrap_or(10);
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let mut source = open(args.demo, None)?;
    println!("start         {:8.2} ms", ms(t));
    let t = Instant::now();
    let first = source.sample();
    println!("first reading {:8.2} ms, {} processes", ms(t), first.procs.len());

    // Some readings are still being set up in the background; leave that out.
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(600));
        source.sample();
    }
    let mut app = App::new(cfg.clone(), Arc::new(first));
    let (mut buf, mut out) = (Buffer::new(160, 48), Renderer::new(Depth::True));
    let mut laps: Vec<(&str, f32, f32, f32)> = Vec::new();
    let (mut draw, mut bytes) = (0.0, 0);
    let (began, cpu) = (Instant::now(), cpu_seconds());
    for _ in 0..n {
        std::thread::sleep(Duration::from_millis(cfg.interval_ms));
        let snap = source.sample();
        for l in &snap.timings {
            match laps.iter_mut().find(|(n, ..)| *n == l.name) {
                Some((_, cpu, wall, max)) => {
                    (*cpu, *wall, *max) = (*cpu + l.cpu, *wall + l.wall, max.max(l.wall));
                }
                None => laps.push((l.name, l.cpu, l.wall, l.wall)),
            }
        }
        let t = Instant::now();
        app.update(Arc::new(snap));
        ui::draw(&mut app, &mut buf);
        bytes += out.frame(&buf).len();
        draw += ms(t);
    }
    let used = (cpu_seconds() - cpu) / began.elapsed().as_secs_f64() * 100.0;
    println!("\nms per reading   CPU  elapsed    worst");
    for (name, cpu, wall, max) in &laps {
        let n = n as f32 * 1e3;
        println!("{name:12} {:7.2}  {:7.2}  {:7.2}", cpu / n, wall / n, max / 1e3);
    }
    println!("{:12} {:16.2}, {} bytes to the terminal", "draw 160x48", draw / n as f64, bytes / n);
    println!("\nCPU use at one reading per {} s: {used:.2}% of one core", cfg.interval_ms as f64 / 1000.0);
    Ok(())
}

fn cpu_seconds() -> f64 {
    unsafe {
        let mut r: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut r);
        let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
        t(r.ru_utime) + t(r.ru_stime)
    }
}

fn save_svg(args: &Args, mut cfg: Config, path: &Path) -> io::Result<()> {
    apply(args, &mut cfg);
    let mut source = open(args.demo, Some(1.0))?;
    let every = Duration::from_millis(cfg.interval_ms);
    let mut app = App::new(cfg, Arc::new(source.sample()));
    app.demo = args.demo;
    set_filter(&mut app, args);
    let n = args.count.unwrap_or(if args.demo { DEMO_HISTORY } else { 5 });
    let (w, h) = args.size.unwrap_or((160, 48));
    let mut buf = Buffer::new(w, h);
    for i in 0..n {
        if !args.demo {
            std::thread::sleep(every);
        }
        app.update(Arc::new(source.sample()));
        // Halfway, so that a process picked with a key gets some history.
        if i == n / 2 {
            // Drawing is what finds out how many rows fit.
            ui::draw(&mut app, &mut buf);
            for e in keys(args.keys.as_deref().unwrap_or("")) {
                app.event(e);
                ui::draw(&mut app, &mut buf);
            }
        }
    }
    ui::draw(&mut app, &mut buf);
    std::fs::write(path, svg::render(&buf, &app.theme))
}

/// Turn text such as `t/cargo<enter>` into key presses.
fn keys(text: &str) -> Vec<Event> {
    let names =
        [("<enter>", "\r"), ("<esc>", "\x1b"), ("<tab>", "\t"), ("<down>", "\x1b[B"), ("<up>", "\x1b[A")];
    let (mut parser, mut out) = (Parser::default(), Vec::new());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (bytes, len) = match names.iter().find(|(n, _)| rest.starts_with(n)) {
            Some((name, seq)) => (*seq, name.len()),
            None => (&rest[..c.len_utf8()], c.len_utf8()),
        };
        parser.feed(bytes.as_bytes(), &mut out);
        parser.flush(&mut out);
        rest = &rest[len..];
    }
    out
}

fn set_filter(app: &mut App, args: &Args) {
    if let Some(f) = &args.filter {
        app.set_filter(f);
    }
}

enum Control {
    Interval(Duration),
    Pause(bool),
    /// Take a reading now.
    Refresh,
}

type Slot = Arc<Mutex<Option<Arc<Snapshot>>>>;

/// Owns the source. Hands over the newest snapshot; one the screen never got
/// around to showing is simply replaced.
fn sampler(
    mut source: Box<dyn Source>,
    slot: Slot,
    waker: Waker,
    rx: Receiver<Control>,
    mut every: Duration,
) {
    let publish = |s: Snapshot| {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(s));
        waker.wake();
    };
    publish(source.sample());
    let mut last = Instant::now();
    let mut next = last + WARM_UP.min(every);
    let mut paused = false;
    loop {
        let wait =
            if paused { Duration::from_secs(3600) } else { next.saturating_duration_since(Instant::now()) };
        match rx.recv_timeout(wait) {
            Ok(Control::Interval(d)) => {
                // Counted from the last reading, so that holding the key down
                // doesn't keep putting off the next one.
                next = last + d;
                every = d;
                continue;
            }
            Ok(Control::Pause(p)) => {
                paused = p;
                next = Instant::now();
                continue;
            }
            Ok(Control::Refresh) => {}
            Err(RecvTimeoutError::Timeout) if paused => continue,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        last = Instant::now();
        publish(source.sample());
        let now = Instant::now();
        next += every;
        // After sleep or a long stall, don't try to catch up.
        if next < now {
            next = now + every;
        }
    }
}

fn screen(args: &Args, saved: Config, problems: &[String]) -> io::Result<()> {
    if !tty::is_tty() {
        return Err(io::Error::other("this needs a terminal. For scripts there's --json"));
    }
    let mut cfg = saved;
    apply(args, &mut cfg);
    let mut source = open(args.demo, None)?;
    let mut app = App::new(cfg, Arc::new(Snapshot::empty(source.host())));
    app.demo = args.demo;
    app.persist = !args.demo;
    if args.demo {
        // Start with full graphs.
        let mut past = Demo::new(Some(1.0));
        (0..DEMO_HISTORY).for_each(|_| app.update(Arc::new(past.sample())));
        source = Box::new(past.follow_clock());
    }
    if let Some(p) = problems.first() {
        app.toast(p.clone(), true);
    }
    set_filter(&mut app, args);

    let tty = Tty::open(app.cfg.mouse, app.cfg.theme == theme::AUTO)?;
    let slot = Slot::default();
    let (tx, rx) = channel();
    let every = Duration::from_millis(app.cfg.interval_ms);
    let waker = tty.waker()?;
    std::thread::Builder::new().name("sampler".into()).spawn({
        let slot = slot.clone();
        move || sampler(source, slot, waker, rx, every)
    })?;
    events(&mut app, &tty, &slot, &tx)
}

fn events(app: &mut App, tty: &Tty, slot: &Slot, tx: &Sender<Control>) -> io::Result<()> {
    let (w, h) = tty.size();
    let mut buf = Buffer::new(w, h);
    let mut out = Renderer::new(Depth::detect());
    let mut parser = Parser::default();
    let mut events = Vec::new();
    let mut input = [0u8; 4096];
    let mut dirty = true;
    loop {
        if dirty {
            ui::draw(app, &mut buf);
            tty.write(out.frame(&buf))?;
            dirty = false;
        }
        let timeout = match app.deadline() {
            _ if parser.pending() => Some(ESC_WAIT),
            Some(at) => Some(at.saturating_duration_since(Instant::now()) + Duration::from_millis(1)),
            None => None,
        };
        let woken = tty.wait(timeout);
        if woken.quit {
            return Ok(());
        }
        if woken.continued {
            tty.enter()?;
            let _ = tx.send(Control::Refresh);
        }
        if woken.resized || woken.continued {
            let (w, h) = tty.size();
            buf.resize(w, h);
            out.invalidate();
            dirty = true;
        }
        if woken.input {
            match tty.read(&mut input) {
                Some(bytes) => parser.feed(bytes, &mut events),
                None => return Ok(()),
            }
        } else if parser.pending() {
            parser.flush(&mut events);
        }
        if app.deadline().is_some_and(|at| at <= Instant::now()) {
            app.expire();
            dirty = true;
        }
        let was_paused = app.paused;
        for e in events.drain(..) {
            let o = app.event(e);
            dirty = true;
            if o.quit {
                return Ok(());
            }
            if o.interval_changed {
                let _ = tx.send(Control::Interval(Duration::from_millis(app.cfg.interval_ms)));
            }
            if o.suspend {
                tty.suspend();
            }
            if o.save_screenshot {
                save_screen(app, &buf);
            }
        }
        if app.paused != was_paused {
            let _ = tx.send(Control::Pause(app.paused));
        }
        let new = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(s) = new {
            app.update(s);
            dirty = true;
        }
    }
}

/// Save what's on screen to the desktop, or the current folder without one.
fn save_screen(app: &mut App, buf: &Buffer) {
    let name = format!("mtop-{}.svg", app.snap.wall);
    let desktop = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Desktop")).filter(|d| d.is_dir());
    let path = desktop.unwrap_or_default().join(name);
    match std::fs::write(&path, svg::render(buf, &app.theme)) {
        Ok(()) => app.toast(format!("Saved {}", path.display()), false),
        Err(e) => app.toast(format!("Couldn't save {}: {e}", path.display()), true),
    }
}
