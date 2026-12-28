//! What's on screen and how input changes it. Nothing here draws or touches
//! the terminal, so all of it can be tested.

use crate::config::{Config, Panel, SETTINGS, Sort, step_interval, theme_dir};
use crate::control::{self, SIGNALS};
use crate::filter::Filter;
use crate::history::History;
use crate::model::{Proc, Snapshot};
use crate::table::{self, Row};
use crate::term::buffer::Rect;
use crate::term::input::{Event, Key, Mouse};
use crate::theme::{self, Theme};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    None,
    Help,
    Options { at: usize },
    Signal { target: Target, at: usize },
    Nice { target: Target, value: i32 },
}

/// A process picked for an action. The start time guards against its pid
/// having been reused by the time the user confirms.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub pid: i32,
    pub start: u64,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// For clicks that shouldn't fall through to what's underneath.
    Nothing,
    Quit,
    Close,
    Help,
    Options,
    EditFilter,
    Details,
    Tree,
    Toggle,
    SortBy(Sort),
    SortNext(bool),
    Reverse,
    Signal(usize),
    Nice,
    Background,
    Arguments,
    OnlyMine,
    Select(i32),
    Move(i64),
    Edge(bool),
    Zoom(Panel),
    ZoomCycle,
    TogglePanel(Panel),
    Interval(bool),
    NextNet(bool),
    Pause,
    NextTheme,
    Snapshot,
    Row(usize),
    Step(bool),
    Confirm,
}

pub struct Toast {
    pub text: String,
    pub bad: bool,
    until: Instant,
}

/// What the main loop has to do after an event.
#[derive(Default, Debug, PartialEq)]
pub struct Outcome {
    pub quit: bool,
    pub suspend: bool,
    pub interval_changed: bool,
    pub save_screenshot: bool,
}

pub struct App {
    pub cfg: Config,
    pub theme: Theme,
    pub themes: Vec<String>,
    theme_dir: Option<PathBuf>,
    light: bool,
    pub snap: Arc<Snapshot>,
    pub hist: History,
    pub ready: bool,
    pub paused: bool,
    pub demo: bool,
    /// Whether settings may be written to disk.
    pub persist: bool,
    pub zoom: Option<Panel>,
    pub net: Option<String>,
    pub overlay: Overlay,
    pub toast: Option<Toast>,

    pub rows: Vec<Row>,
    pub selected: Option<i32>,
    selected_at: usize,
    pub offset: usize,
    /// Keep the selected row in view as the list reorders.
    follow: bool,
    /// Rows that fit, as of the last draw.
    pub page: usize,
    pub filter_text: String,
    pub filter: Filter,
    pub editing: bool,
    pub collapsed: HashSet<i32>,
    pub details: Option<i32>,

    /// Clickable places, filled in while drawing. Later entries are on top.
    pub hits: Vec<(Rect, Action)>,
    pub proc_area: Rect,
    last_click: Option<(Instant, i32)>,
}

impl App {
    pub fn new(cfg: Config, snap: Arc<Snapshot>) -> App {
        let theme_dir = theme_dir();
        let mut app = App {
            theme: theme::builtin(theme::DARK).expect("default theme"),
            themes: theme::names(theme_dir.as_deref()),
            theme_dir,
            light: false,
            cfg,
            snap,
            hist: History::default(),
            ready: false,
            paused: false,
            demo: false,
            persist: false,
            zoom: None,
            net: None,
            overlay: Overlay::None,
            toast: None,
            rows: Vec::new(),
            selected: None,
            selected_at: 0,
            offset: 0,
            follow: false,
            page: 1,
            filter_text: String::new(),
            filter: Filter::default(),
            editing: false,
            collapsed: HashSet::new(),
            details: None,
            hits: Vec::new(),
            proc_area: Rect::default(),
            last_click: None,
        };
        app.apply_theme();
        app
    }

    pub fn apply_theme(&mut self) {
        let found = theme::load(&self.cfg.theme, self.theme_dir.as_deref(), self.light);
        if found.is_none() {
            self.toast(format!("No theme called \"{}\"", self.cfg.theme), true);
        }
        let t = found.or_else(|| theme::builtin(theme::DARK)).expect("default theme");
        self.theme = if self.cfg.transparent { t.transparent() } else { t };
    }

    pub fn toast(&mut self, text: impl Into<String>, bad: bool) {
        let secs = if bad { 5 } else { 3 };
        self.toast =
            Some(Toast { text: text.into(), bad, until: Instant::now() + Duration::from_secs(secs) });
    }

    /// How long until something on screen changes by itself.
    pub fn deadline(&self) -> Option<Instant> {
        self.toast.as_ref().map(|t| t.until)
    }

    pub fn expire(&mut self) {
        if self.toast.as_ref().is_some_and(|t| t.until <= Instant::now()) {
            self.toast = None;
        }
    }

    pub fn update(&mut self, snap: Arc<Snapshot>) {
        if self.paused {
            return;
        }
        // The very first reading has nothing to compare with, so no rates.
        if snap.dt > 0.0 {
            self.hist.record(&snap);
        }
        self.snap = snap;
        self.ready = true;
        if let Some(pid) = self.details
            && !self.snap.procs.iter().any(|p| p.pid == pid)
        {
            self.details = None;
            self.hist.proc = None;
            self.toast("That process has exited", false);
        }
        self.rebuild();
    }

    pub fn rebuild(&mut self) {
        self.rows = table::build(&self.snap, &self.cfg, &self.filter, &self.collapsed);
        if let Some(pid) = self.selected {
            match self.rows.iter().position(|r| r.pid == pid) {
                Some(at) => self.selected_at = at,
                // It's gone; carry on from the same place in the list.
                None => {
                    self.selected_at = self.selected_at.min(self.rows.len().saturating_sub(1));
                    self.selected = self.rows.get(self.selected_at).map(|r| r.pid);
                }
            }
        }
        self.scroll();
    }

    /// Keep the scroll position valid and the selection visible.
    pub fn scroll(&mut self) {
        let page = self.page.max(1);
        if self.follow && self.selected.is_some() {
            self.offset = self.offset.clamp((self.selected_at + 1).saturating_sub(page), self.selected_at);
        }
        self.offset = self.offset.min(self.rows.len().saturating_sub(page));
    }

    pub fn selected_proc(&self) -> Option<&Proc> {
        let pid = self.selected?;
        self.snap.procs.iter().find(|p| p.pid == pid)
    }

    pub fn net_index(&self) -> Option<usize> {
        self.net
            .as_ref()
            .and_then(|name| self.snap.nets.iter().position(|n| n.name == *name))
            .or_else(|| self.snap.primary_net())
    }

    pub fn event(&mut self, e: Event) -> Outcome {
        match e {
            Event::Key(k) => self.key(k),
            Event::Mouse(m, x, y) => self.mouse(m, x, y),
            Event::Paste(s) => {
                if self.editing {
                    self.filter_text.extend(s.chars().filter(|c| !c.is_control()));
                    self.refilter();
                }
                Outcome::default()
            }
            Event::Background(c) => {
                let light = theme::is_light(c);
                if light != self.light {
                    self.light = light;
                    self.apply_theme();
                }
                Outcome::default()
            }
        }
    }

    fn mouse(&mut self, m: Mouse, x: u16, y: u16) -> Outcome {
        let delta = match m {
            Mouse::Press => {
                let hit = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, a)| *a);
                return match hit {
                    Some(Action::Select(pid)) => {
                        let twice = self
                            .last_click
                            .is_some_and(|(t, p)| p == pid && t.elapsed() < Duration::from_millis(400));
                        self.last_click = Some((Instant::now(), pid));
                        self.act(if twice { Action::Details } else { Action::Select(pid) })
                    }
                    Some(a) => self.act(a),
                    None => Outcome::default(),
                };
            }
            Mouse::ScrollUp => -3i64,
            Mouse::ScrollDown => 3,
        };
        match self.overlay {
            Overlay::None if self.proc_area.contains(x, y) => {
                self.follow = false;
                self.offset = self.offset.saturating_add_signed(delta as isize);
                self.scroll();
            }
            Overlay::None => {}
            _ => return self.act(Action::Move(delta.signum())),
        }
        Outcome::default()
    }

    fn key(&mut self, k: Key) -> Outcome {
        match k {
            Key::Ctrl('c') => return self.act(Action::Quit),
            Key::Ctrl('z') => return Outcome { suspend: true, ..Outcome::default() },
            _ => {}
        }
        if self.editing {
            return self.edit_key(k);
        }
        let action = match (&self.overlay, k) {
            (Overlay::None, _) => self.main_key(k),
            (_, Key::Esc | Key::Char('q')) => Some(Action::Close),
            (Overlay::Help, _) => Some(Action::Close),
            (_, Key::Up | Key::Char('k')) => Some(Action::Move(-1)),
            (_, Key::Down | Key::Char('j')) => Some(Action::Move(1)),
            (_, Key::Left | Key::Char('h' | '-')) => Some(Action::Step(false)),
            (_, Key::Right | Key::Char('l' | '+' | '=')) => Some(Action::Step(true)),
            (_, Key::Enter | Key::Char(' ')) => Some(Action::Confirm),
            (Overlay::Options { .. }, Key::Char('o') | Key::F(2)) => Some(Action::Close),
            _ => None,
        };
        action.map_or_else(Outcome::default, |a| self.act(a))
    }

    fn main_key(&self, k: Key) -> Option<Action> {
        let page = self.page.max(2) as i64 - 1;
        Some(match k {
            Key::Char('q') => Action::Quit,
            Key::Char('?') | Key::F(1) => Action::Help,
            Key::Char('o') | Key::F(2) => Action::Options,
            Key::Char('/' | 'f') | Key::F(3) => Action::EditFilter,
            Key::Esc => Action::Close,
            Key::Enter => Action::Details,
            Key::Char('t') | Key::F(5) => Action::Tree,
            Key::Char(' ') => Action::Toggle,
            Key::Left | Key::Char('h') => Action::SortNext(false),
            Key::Right | Key::Char('l') => Action::SortNext(true),
            Key::Char('r') => Action::Reverse,
            Key::Char('c') if self.cfg.sort == Sort::CpuLazy => Action::SortBy(Sort::Cpu),
            Key::Char('c') => Action::SortBy(Sort::CpuLazy),
            Key::Char('g') => Action::SortBy(Sort::Gpu),
            Key::Char('m') => Action::SortBy(Sort::Mem),
            Key::Char('w') => Action::SortBy(Sort::Power),
            Key::Char('x') | Key::F(9) => Action::Signal(0),
            Key::Char('X') => Action::Signal(1),
            Key::Char('n') => Action::Nice,
            Key::Char('b') => Action::Background,
            Key::Char('a') => Action::Arguments,
            Key::Char('u') => Action::OnlyMine,
            Key::Up | Key::Char('k') => Action::Move(-1),
            Key::Down | Key::Char('j') => Action::Move(1),
            Key::PageUp | Key::Ctrl('b' | 'u') => Action::Move(-page),
            Key::PageDown | Key::Ctrl('f' | 'd') => Action::Move(page),
            Key::Home => Action::Edge(false),
            Key::End | Key::Char('G') => Action::Edge(true),
            Key::Char('z') => Action::ZoomCycle,
            // The time between updates, the same way around as in btop.
            Key::Char('-') => Action::Interval(false),
            Key::Char('=' | '+') => Action::Interval(true),
            Key::Char('i') => Action::NextNet(true),
            Key::Char('I') => Action::NextNet(false),
            Key::Char('p') => Action::Pause,
            Key::Char('T') => Action::NextTheme,
            Key::Char('S') => Action::Snapshot,
            Key::Char(c @ '1'..='7') => Action::TogglePanel(Panel::ALL[c as usize - '1' as usize]),
            // Tab walks through the panels, one filling the screen at a time.
            Key::Tab => Action::Zoom(self.next_panel(1)),
            Key::BackTab => Action::Zoom(self.next_panel(self.cfg.panels.len().max(1) - 1)),
            _ => return None,
        })
    }

    fn next_panel(&self, by: usize) -> Panel {
        let p = &self.cfg.panels;
        match self.zoom.and_then(|z| p.iter().position(|x| *x == z)) {
            Some(at) => p[(at + by) % p.len()],
            None => p.first().copied().unwrap_or(Panel::Proc),
        }
    }

    fn edit_key(&mut self, k: Key) -> Outcome {
        match k {
            Key::Enter | Key::Tab => self.editing = false,
            Key::Esc => {
                self.editing = false;
                self.filter_text.clear();
            }
            Key::Backspace => {
                self.filter_text.pop();
            }
            Key::Ctrl('u') => self.filter_text.clear(),
            Key::Ctrl('w') => {
                let t = self.filter_text.trim_end();
                self.filter_text.truncate(t.rfind(' ').map_or(0, |i| i + 1));
            }
            Key::Char(c) => self.filter_text.push(c),
            Key::Up => return self.act(Action::Move(-1)),
            Key::Down => return self.act(Action::Move(1)),
            _ => {}
        }
        self.refilter();
        Outcome::default()
    }

    pub fn set_filter(&mut self, text: &str) {
        self.filter_text = text.into();
        self.refilter();
    }

    fn refilter(&mut self) {
        self.filter = Filter::parse(&self.filter_text);
        self.offset = 0;
        self.rebuild();
    }

    pub fn act(&mut self, a: Action) -> Outcome {
        let mut out = Outcome::default();
        match a {
            Action::Nothing => {}
            Action::Quit => out.quit = true,
            Action::Close => self.close(),
            Action::Help => self.overlay = Overlay::Help,
            Action::Options => {
                self.themes = theme::names(self.theme_dir.as_deref());
                self.overlay = Overlay::Options { at: 0 };
            }
            Action::EditFilter => {
                self.editing = true;
                self.show_processes();
            }
            Action::Details => self.toggle_details(),
            Action::Tree => self.change(|c| c.tree = !c.tree),
            Action::Toggle => self.toggle_branch(),
            Action::SortBy(s) => {
                // The same one again turns it around.
                let again = self.cfg.sort == s;
                self.change(|c| (c.sort, c.reverse) = if again { (c.sort, !c.reverse) } else { (s, false) });
            }
            Action::SortNext(forward) => {
                let n = Sort::ALL.len();
                let at = Sort::ALL.iter().position(|s| *s == self.cfg.sort).unwrap_or(0);
                let next = Sort::ALL[(at + if forward { 1 } else { n - 1 }) % n];
                self.change(|c| (c.sort, c.reverse) = (next, false));
            }
            Action::Reverse => self.change(|c| c.reverse = !c.reverse),
            Action::Signal(at) => {
                if let Some(target) = self.target() {
                    self.overlay = Overlay::Signal { target, at };
                }
            }
            Action::Nice => {
                if let Some(target) = self.target() {
                    let value = self.selected_proc().map_or(0, |p| p.nice as i32);
                    self.overlay = Overlay::Nice { target, value };
                }
            }
            Action::Background => self.toggle_background(),
            Action::Arguments => self.change(|c| c.show_args = !c.show_args),
            Action::OnlyMine => self.change(|c| c.only_mine = !c.only_mine),
            Action::Select(pid) => {
                self.selected = if self.selected == Some(pid) { None } else { Some(pid) };
                self.follow = true;
                self.rebuild();
            }
            Action::Move(by) => self.move_by(by),
            Action::Edge(end) => {
                self.move_by(if end { i64::MAX } else { i64::MIN });
            }
            Action::Zoom(p) => self.zoom = if self.zoom == Some(p) { None } else { Some(p) },
            Action::ZoomCycle => {
                self.zoom = if self.zoom.is_some() { None } else { Some(Panel::Proc) };
            }
            Action::TogglePanel(p) => self.toggle_panel(p),
            Action::Interval(longer) => {
                let ms = step_interval(self.cfg.interval_ms, longer);
                self.change(|c| c.interval_ms = ms);
                self.toast(format!("Updating every {} s", ms as f64 / 1000.0), false);
                out.interval_changed = true;
            }
            Action::NextNet(forward) => self.next_net(forward),
            Action::Pause => self.paused = !self.paused,
            Action::NextTheme => {
                self.step_setting(0, true);
                self.toast(format!("Theme: {}", self.cfg.theme), false);
            }
            Action::Snapshot => out.save_screenshot = true,
            Action::Row(i) => match &mut self.overlay {
                Overlay::Options { at } if *at == i => return self.act(Action::Step(true)),
                Overlay::Options { at } => *at = i,
                Overlay::Signal { at, .. } if *at == i => return self.act(Action::Confirm),
                Overlay::Signal { at, .. } => *at = i,
                _ => {}
            },
            Action::Step(forward) => match &mut self.overlay {
                Overlay::Options { at } => {
                    let at = *at;
                    out.interval_changed = SETTINGS[at].key == "interval_ms";
                    self.step_setting(at, forward);
                }
                Overlay::Nice { value, .. } => {
                    *value = (*value + if forward { 1 } else { -1 }).clamp(-20, 20)
                }
                _ => {}
            },
            Action::Confirm => match self.overlay.clone() {
                Overlay::Options { .. } => return self.act(Action::Step(true)),
                Overlay::Signal { target, at } => {
                    let (sig, name, _) = SIGNALS[at];
                    self.run(&target, &format!("Sent {name} to {}", target.name), |pid| {
                        control::signal(pid, sig)
                    });
                }
                Overlay::Nice { target, value } => {
                    let done = format!("{} now has nice value {value}", target.name);
                    self.run(&target, &done, |pid| control::renice(pid, value));
                }
                _ => self.overlay = Overlay::None,
            },
        }
        out
    }

    /// Back out of one thing at a time.
    fn close(&mut self) {
        if self.overlay != Overlay::None {
            self.overlay = Overlay::None;
        } else if self.details.is_some() {
            self.details = None;
            self.hist.proc = None;
        } else if !self.filter_text.is_empty() {
            self.filter_text.clear();
            self.refilter();
        } else if self.zoom.is_some() {
            self.zoom = None;
        } else {
            self.selected = None;
            self.follow = false;
        }
    }

    fn change(&mut self, f: impl FnOnce(&mut Config)) {
        f(&mut self.cfg);
        self.rebuild();
        self.save();
    }

    fn save(&mut self) {
        if self.persist
            && let Err(e) = self.cfg.save()
        {
            self.toast(format!("Couldn't save settings: {e}"), true);
        }
    }

    fn step_setting(&mut self, at: usize, forward: bool) {
        SETTINGS[at].step(&mut self.cfg, forward, &self.themes);
        self.apply_theme();
        self.rebuild();
        self.save();
    }

    fn move_by(&mut self, by: i64) {
        let step = |at: usize, len: usize| {
            (at as i64).saturating_add(by).clamp(0, len.saturating_sub(1) as i64) as usize
        };
        match &mut self.overlay {
            Overlay::Options { at } => *at = step(*at, SETTINGS.len()),
            Overlay::Signal { at, .. } => *at = step(*at, SIGNALS.len()),
            Overlay::Nice { value, .. } => *value = (*value - by.signum() as i32).clamp(-20, 20),
            Overlay::Help => {}
            Overlay::None => {
                if self.rows.is_empty() {
                    return;
                }
                let at = match self.selected {
                    Some(_) => step(self.selected_at, self.rows.len()),
                    // The first press lands on what's already in view.
                    None if by == i64::MAX => self.rows.len() - 1,
                    None if by == i64::MIN => 0,
                    None => self.offset.min(self.rows.len() - 1),
                };
                self.selected_at = at;
                self.selected = Some(self.rows[at].pid);
                self.follow = true;
                self.scroll();
                if self.details.is_some() {
                    self.details = self.selected;
                    self.follow_details();
                }
            }
        }
    }

    fn toggle_details(&mut self) {
        if self.selected.is_none() {
            self.move_by(0);
        }
        self.details = if self.details == self.selected { None } else { self.selected };
        self.show_processes();
        self.follow_details();
    }

    fn follow_details(&mut self) {
        match self.details {
            Some(pid) => self.hist.follow(&self.snap, pid),
            None => self.hist.proc = None,
        }
    }

    /// Make sure the process list is on screen.
    fn show_processes(&mut self) {
        if self.zoom.is_some() {
            self.zoom = Some(Panel::Proc);
        }
        if !self.cfg.panels.contains(&Panel::Proc) {
            self.toggle_panel(Panel::Proc);
        }
    }

    fn toggle_branch(&mut self) {
        if !self.cfg.tree {
            return self.toast("Space folds branches in the tree view (t)", false);
        }
        if let Some(pid) = self.selected {
            if !self.collapsed.remove(&pid) {
                self.collapsed.insert(pid);
            }
            self.rebuild();
        }
    }

    fn toggle_panel(&mut self, p: Panel) {
        let mut shown = self.cfg.panels.clone();
        if shown.contains(&p) {
            shown.retain(|x| *x != p);
        } else {
            shown.push(p);
        }
        if shown.is_empty() {
            return self.toast("That's the last panel", false);
        }
        self.zoom = None;
        self.change(|c| c.panels = Panel::ALL.into_iter().filter(|p| shown.contains(p)).collect());
    }

    fn next_net(&mut self, forward: bool) {
        let n = self.snap.nets.len();
        if n == 0 {
            return;
        }
        let at = self.net_index().unwrap_or(0);
        self.net = Some(self.snap.nets[(at + if forward { 1 } else { n - 1 }) % n].name.clone());
    }

    fn target(&mut self) -> Option<Target> {
        let found = self.selected_proc().map(|p| Target {
            pid: p.pid,
            start: p.info.start,
            name: p.info.name.clone(),
        });
        if found.is_none() {
            self.toast("Select a process first", false);
        }
        found
    }

    fn toggle_background(&mut self) {
        let Some(t) = self.target() else { return };
        let on = !control::in_background(t.pid);
        let done = if on {
            format!("{} now runs in the background band", t.name)
        } else {
            format!("{} is back to normal priority", t.name)
        };
        self.run(&t, &done, |pid| control::set_background(pid, on));
    }

    fn run(&mut self, t: &Target, done: &str, f: impl FnOnce(i32) -> std::io::Result<()>) {
        self.overlay = Overlay::None;
        if self.demo {
            return self.toast("These processes aren't real (demo mode)", false);
        }
        let same = self.snap.procs.iter().any(|p| p.pid == t.pid && p.info.start == t.start);
        if !same {
            return self.toast(format!("{} has already exited", t.name), true);
        }
        match f(t.pid) {
            Ok(()) => self.toast(done, false),
            Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
                self.toast(format!("macOS won't let you change {}. Try sudo mtop", t.name), true);
            }
            Err(e) if e.raw_os_error() == Some(libc::EACCES) => {
                self.toast("Only root can raise a process's priority. Try sudo mtop", true);
            }
            Err(e) => self.toast(format!("{}: {e}", t.name), true),
        }
    }
}
