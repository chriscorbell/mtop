//! IOReport: the private library `powermetrics` reads. It gives per-core and
//! GPU clock residency, energy counters and memory-bandwidth histograms, all
//! without root.

use super::cf::{self, CFRef, Cf};
use super::dl::Lib;
use super::host::{Chip, Clocks};
use crate::model::Host;
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

type CopyInGroup = unsafe extern "C" fn(CFRef, CFRef, u64, u64, u64) -> CFRef;
type Merge = unsafe extern "C" fn(CFRef, CFRef, CFRef);
type Subscribe = unsafe extern "C" fn(*const c_void, CFRef, *mut CFRef, u64, CFRef) -> CFRef;
type Sample = unsafe extern "C" fn(CFRef, CFRef, CFRef) -> CFRef;
type GetStr = unsafe extern "C" fn(CFRef) -> CFRef;
type GetInt = unsafe extern "C" fn(CFRef, i32) -> i64;
type StateCount = unsafe extern "C" fn(CFRef) -> i32;
type StateName = unsafe extern "C" fn(CFRef, i32) -> CFRef;

struct Api {
    _lib: Lib,
    copy_in_group: CopyInGroup,
    merge: Merge,
    subscribe: Subscribe,
    sample: Sample,
    delta: Sample,
    group: GetStr,
    subgroup: GetStr,
    name: GetStr,
    unit: GetStr,
    simple: GetInt,
    state_count: StateCount,
    state_name: StateName,
    residency: GetInt,
}

impl Api {
    fn load() -> Option<Api> {
        let lib = Lib::open(c"/usr/lib/libIOReport.dylib")?;
        unsafe {
            Some(Api {
                copy_in_group: lib.sym(c"IOReportCopyChannelsInGroup")?,
                merge: lib.sym(c"IOReportMergeChannels")?,
                subscribe: lib.sym(c"IOReportCreateSubscription")?,
                sample: lib.sym(c"IOReportCreateSamples")?,
                delta: lib.sym(c"IOReportCreateSamplesDelta")?,
                group: lib.sym(c"IOReportChannelGetGroup")?,
                subgroup: lib.sym(c"IOReportChannelGetSubGroup")?,
                name: lib.sym(c"IOReportChannelGetChannelName")?,
                unit: lib.sym(c"IOReportChannelGetUnitLabel")?,
                simple: lib.sym(c"IOReportSimpleGetIntegerValue")?,
                state_count: lib.sym(c"IOReportStateGetCount")?,
                state_name: lib.sym(c"IOReportStateGetNameForIndex")?,
                residency: lib.sym(c"IOReportStateGetResidency")?,
                _lib: lib,
            })
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rail {
    Cpu,
    Gpu,
    Ane,
    Dram,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dir {
    Read,
    Write,
}

/// What a subscribed channel means to us, worked out once from its names.
enum Kind {
    /// Clock residency of a logical CPU. `mhz[i]` is 0 for idle states.
    Core {
        cpu: usize,
        mhz: Vec<u32>,
    },
    Gpu {
        mhz: Vec<u32>,
    },
    /// Joules per count.
    Energy {
        rail: Rail,
        joules: f64,
    },
    /// All DRAM traffic, in coarse steps. Values are bin upper edges in GB/s.
    DramTotal {
        dir: Dir,
        edges: Vec<f64>,
    },
    /// One agent's DRAM traffic, in fine steps that top out early.
    DramAgent {
        dir: Dir,
        edges: Vec<f64>,
    },
    /// The Neural Engine is one of the agents.
    DramAne {
        dir: Dir,
        edges: Vec<f64>,
    },
    /// Older chips count bytes directly.
    DramBytes {
        dir: Dir,
    },
    Ignore,
}

#[derive(Default, Clone)]
pub struct Reading {
    /// By logical CPU: (busy percent, average MHz while busy).
    pub cores: Vec<Option<(f32, u32)>>,
    pub gpu: Option<(f32, u32)>,
    /// `None` until a counter has shown it isn't stuck at zero.
    pub cpu_watts: Option<f32>,
    pub gpu_watts: Option<f32>,
    pub ane_watts: Option<f32>,
    pub dram_watts: Option<f32>,
    pub read_bw: Option<f64>,
    pub write_bw: Option<f64>,
    pub ane_bw: Option<f64>,
}

/// Which counters to subscribe to. A sample costs a few milliseconds per
/// driver behind it, however few channels are read, and the bandwidth ones
/// also wait on a coprocessor. Keeping them apart lets the caller read those
/// less often.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// Core clocks and the energy of everything but the GPU.
    Cpu,
    Gpu,
    Bandwidth,
}

impl Reading {
    /// Take over what `set` covers from a newer reading.
    pub fn update(&mut self, set: Set, new: Reading) {
        match set {
            Set::Cpu => {
                (self.cores, self.cpu_watts) = (new.cores, new.cpu_watts);
                (self.ane_watts, self.dram_watts) = (new.ane_watts, new.dram_watts);
            }
            Set::Gpu => (self.gpu, self.gpu_watts) = (new.gpu, new.gpu_watts),
            Set::Bandwidth => {
                (self.read_bw, self.write_bw, self.ane_bw) = (new.read_bw, new.write_bw, new.ane_bw);
            }
        }
    }
}

pub struct IoReport {
    set: Set,
    api: Api,
    subscription: Cf,
    channels: Cf,
    list_key: Cf,
    prev: Option<Cf>,
    kinds: Vec<Kind>,
    ncpu: usize,
    /// Which rails have ever reported energy.
    live: [bool; 4],
    at: Option<Instant>,
    /// Whether there has been a reading yet.
    delivered: bool,
}

impl IoReport {
    pub fn new(set: Set, host: &Host, chip: &Chip) -> Option<IoReport> {
        let api = Api::load()?;
        let list_key = Cf::str("IOReportChannels");

        let wanted: &[(&str, Option<&str>)] = match set {
            Set::Cpu => &[("CPU Stats", Some("CPU Core Performance States")), ("Energy Model", None)],
            Set::Gpu => &[("GPU Stats", Some("GPU Performance States")), ("Energy Model", None)],
            Set::Bandwidth => &[
                ("AMC Stats", Some("Perf Counters")),
                ("PMP", Some("DCS BW")),
                ("PMP0", Some("DCS BW")),
                ("PMP1", Some("DCS BW")),
            ],
        };
        let mut all: Option<Cf> = None;
        for (group, sub) in wanted {
            let (group, sub) = (Cf::str(group), sub.map(Cf::str));
            let sub_ref = sub.as_ref().map_or(ptr::null(), Cf::raw);
            let Some(ch) = (unsafe { Cf::own((api.copy_in_group)(group.raw(), sub_ref, 0, 0, 0)) }) else {
                continue;
            };
            match &all {
                Some(a) => unsafe { (api.merge)(a.raw(), ch.raw(), ptr::null()) },
                None => all = Some(ch),
            }
        }
        let all = all?;

        // Subscribe only to channels we understand: sampling cost scales with
        // the subscription, and the energy group alone has 300 channels.
        let ctx = Classifier::new(set, &api, host, chip, cf::get(all.raw(), &list_key));
        let kept: Vec<CFRef> = cf::iter(cf::get(all.raw(), &list_key))
            .filter(|c| !matches!(ctx.classify(*c), Kind::Ignore))
            .collect();
        if kept.is_empty() {
            return None;
        }
        let channels = unsafe { Cf::dict_copy(all.raw()) }?;
        unsafe { channels.dict_set(&list_key, Cf::array(&kept).raw()) };

        let mut subscribed = ptr::null();
        let subscription = unsafe {
            Cf::own((api.subscribe)(ptr::null(), channels.raw(), &mut subscribed, 0, ptr::null()))
        }?;
        let channels = unsafe { Cf::own(subscribed) }?;

        Some(IoReport {
            set,
            api,
            subscription,
            channels,
            list_key,
            prev: None,
            kinds: Vec::new(),
            ncpu: host.core_count(),
            live: [false; 4],
            at: None,
            delivered: false,
        })
    }

    /// Whether the last reading is at least this old. The first one doesn't
    /// have to wait.
    pub fn due(&self, every: Duration) -> bool {
        !self.delivered || self.at.is_none_or(|t| t.elapsed() >= every)
    }

    /// Everything since the previous call. `None` the first time.
    pub fn sample(&mut self, host: &Host, chip: &Chip) -> Option<Reading> {
        let api = &self.api;
        let now =
            unsafe { Cf::own((api.sample)(self.subscription.raw(), self.channels.raw(), ptr::null())) }?;
        let at = Instant::now();
        let dt = self.at.replace(at).map_or(1.0, |t| at.duration_since(t).as_secs_f64()).max(0.001);
        let prev = self.prev.replace(now)?;
        let now = self.prev.as_ref()?;
        let delta = unsafe { Cf::own((api.delta)(prev.raw(), now.raw(), ptr::null())) }?;
        let list = cf::get(delta.raw(), &self.list_key);

        let count = cf::iter(list).count();
        if self.kinds.len() != count {
            let ctx = Classifier::new(self.set, api, host, chip, list);
            self.kinds = cf::iter(list).map(|c| ctx.classify(c)).collect();
        }

        let mut out = Reading { cores: vec![None; self.ncpu], ..Reading::default() };
        let mut joules = [0f64; 4];
        let mut dram = [Dram::default(), Dram::default()];
        let mut ane_bw: Option<f64> = None;
        for (ch, kind) in cf::iter(list).zip(&self.kinds) {
            match kind {
                Kind::Core { cpu, mhz } => {
                    if let Some(slot) = out.cores.get_mut(*cpu) {
                        *slot = self.clock(ch, mhz);
                    }
                }
                Kind::Gpu { mhz } => out.gpu = self.clock(ch, mhz),
                Kind::Energy { rail, joules: j } => {
                    let n = unsafe { (api.simple)(ch, 0) }.max(0);
                    joules[*rail as usize] += n as f64 * j;
                    self.live[*rail as usize] |= n > 0;
                }
                Kind::DramTotal { dir, edges } => {
                    let h = self.histogram(ch, edges);
                    let d = &mut dram[*dir as usize];
                    d.seen |= h.samples > 0;
                    d.low += h.low;
                    d.mid += h.mid;
                    d.high += h.high;
                }
                Kind::DramAgent { dir, edges } | Kind::DramAne { dir, edges } => {
                    let h = self.histogram(ch, edges);
                    let d = &mut dram[*dir as usize];
                    d.fine += h.mid;
                    d.clipped |= h.top_share > 0.05;
                    if matches!(kind, Kind::DramAne { .. }) {
                        *ane_bw.get_or_insert(0.0) += h.mid * 1e9;
                    }
                }
                Kind::DramBytes { dir } => {
                    let n = unsafe { (api.simple)(ch, 0) }.max(0) as f64;
                    dram[*dir as usize].bytes += n;
                }
                Kind::Ignore => {}
            }
        }

        let watts = |rail: Rail| {
            let i = rail as usize;
            self.live[i].then(|| (joules[i] / dt) as f32)
        };
        out.cpu_watts = watts(Rail::Cpu);
        out.gpu_watts = watts(Rail::Gpu);
        out.ane_watts = watts(Rail::Ane);
        out.dram_watts = watts(Rail::Dram);
        out.read_bw = dram[Dir::Read as usize].estimate(dt);
        out.write_bw = dram[Dir::Write as usize].estimate(dt);
        out.ane_bw = ane_bw;
        self.delivered = true;
        Some(out)
    }

    /// Busy percentage and the average clock over the busy part.
    fn clock(&self, ch: CFRef, mhz: &[u32]) -> Option<(f32, u32)> {
        let (mut idle, mut busy, mut weighted) = (0f64, 0f64, 0f64);
        for (i, f) in mhz.iter().enumerate() {
            let r = unsafe { (self.api.residency)(ch, i as i32) }.max(0) as f64;
            if *f == 0 {
                idle += r;
            } else {
                busy += r;
                weighted += r * *f as f64;
            }
        }
        let total = idle + busy;
        if total <= 0.0 {
            return None;
        }
        let avg = if busy > 0.0 { (weighted / busy) as u32 } else { 0 };
        Some(((busy / total * 100.0) as f32, avg))
    }

    fn histogram(&self, ch: CFRef, edges: &[f64]) -> Histogram {
        let mut h = Histogram::default();
        let mut below = 0.0;
        for (i, edge) in edges.iter().enumerate() {
            let n = unsafe { (self.api.residency)(ch, i as i32) }.max(0);
            h.add(n as u64, below, *edge, i == 0, i + 1 == edges.len());
            below = *edge;
        }
        h.finish()
    }
}

/// A bandwidth histogram reduced to averages in GB/s.
#[derive(Default)]
struct Histogram {
    samples: u64,
    low: f64,
    mid: f64,
    high: f64,
    /// Share of samples in the last, open-ended bin.
    top_share: f64,
}

impl Histogram {
    fn add(&mut self, n: u64, below: f64, edge: f64, first: bool, last: bool) {
        let w = n as f64;
        self.samples += n;
        self.low += below * w;
        self.high += edge * w;
        // The first bin is where an idle agent sits, so its midpoint would
        // report traffic that isn't there.
        self.mid += if first { 0.0 } else { (below + edge) / 2.0 * w };
        if last {
            self.top_share += w;
        }
    }

    fn finish(mut self) -> Self {
        let n = self.samples.max(1) as f64;
        self.low /= n;
        self.mid /= n;
        self.high /= n;
        self.top_share /= n;
        self
    }
}

#[derive(Default)]
struct Dram {
    seen: bool,
    low: f64,
    mid: f64,
    high: f64,
    fine: f64,
    clipped: bool,
    bytes: f64,
}

impl Dram {
    /// Bytes per second. The total has 16 GB/s steps and the agents 1 GB/s
    /// steps, so trust the sum of agents while it is unclipped and consistent
    /// with the total.
    fn estimate(&self, dt: f64) -> Option<f64> {
        if self.bytes > 0.0 {
            return Some(self.bytes / dt);
        }
        if !self.seen {
            return None;
        }
        let gbs = if self.clipped { self.mid } else { self.fine.clamp(self.low, self.high) };
        Some(gbs * 1e9)
    }
}

/// Turns channel names into `Kind`s.
struct Classifier<'a> {
    set: Set,
    api: &'a Api,
    clocks: &'a Clocks,
    /// Core channel names in logical CPU order, with their cluster.
    cores: Vec<(String, usize, usize)>,
}

impl<'a> Classifier<'a> {
    fn new(set: Set, api: &'a Api, host: &Host, chip: &'a Chip, list: CFRef) -> Self {
        let mut names: Vec<String> = cf::iter(list)
            .filter(|c| {
                unsafe { cf::string((api.subgroup)(*c)) }.as_deref() == Some("CPU Core Performance States")
            })
            .filter_map(|c| unsafe { cf::string((api.name)(c)) })
            .collect();
        names.sort_by_key(|n| core_key(n));
        let mut cores = Vec::new();
        for letter in ['P', 'M', 'E'] {
            let logical = host
                .clusters
                .iter()
                .enumerate()
                .filter(|(i, _)| chip.letters.get(*i) == Some(&letter))
                .flat_map(|(i, c)| c.cores.iter().map(move |cpu| (*cpu, i)));
            let named = names.iter().filter(|n| core_letter(n) == Some(letter));
            cores.extend(named.zip(logical).map(|(n, (cpu, cluster))| (n.clone(), cpu, cluster)));
        }
        Classifier { set, api, clocks: &chip.clocks, cores }
    }

    fn classify(&self, ch: CFRef) -> Kind {
        let get = |f: GetStr| unsafe { cf::string(f(ch)) }.unwrap_or_default();
        let (group, sub, name) = (get(self.api.group), get(self.api.subgroup), get(self.api.name));
        match group.as_str() {
            "CPU Stats" if sub == "CPU Core Performance States" => {
                match self.cores.iter().find(|(n, _, _)| *n == name) {
                    Some((_, cpu, cluster)) => {
                        let table = self.clocks.clusters.get(*cluster).map_or(&[][..], |t| t);
                        Kind::Core { cpu: *cpu, mhz: self.state_clocks(ch, table) }
                    }
                    None => Kind::Ignore,
                }
            }
            "GPU Stats" if sub == "GPU Performance States" && name == "GPUPH" => {
                Kind::Gpu { mhz: self.state_clocks(ch, &self.clocks.gpu) }
            }
            "Energy Model" => {
                let joules = match get(self.api.unit).trim() {
                    "mJ" => 1e-3,
                    "uJ" | "µJ" => 1e-6,
                    "nJ" => 1e-9,
                    _ => return Kind::Ignore,
                };
                match energy_rail(&name) {
                    Some(rail) if (rail == Rail::Gpu) == (self.set == Set::Gpu) => {
                        Kind::Energy { rail, joules }
                    }
                    _ => Kind::Ignore,
                }
            }
            "AMC Stats" => match name.as_str() {
                "DCS RD" => Kind::DramBytes { dir: Dir::Read },
                "DCS WR" => Kind::DramBytes { dir: Dir::Write },
                _ => Kind::Ignore,
            },
            _ if sub == "DCS BW" => {
                let dir = match name.trim_end() {
                    n if n.ends_with(" RD") => Dir::Read,
                    n if n.ends_with(" WR") => Dir::Write,
                    _ => return Kind::Ignore,
                };
                let edges = self.state_names(ch).iter().map(|n| leading_number(n)).collect();
                // "ISP RT" and friends repeat traffic already counted in "ISP".
                match name.split(' ').next().unwrap_or("") {
                    a if a.starts_with("AMCC") => Kind::DramTotal { dir, edges },
                    _ if name.contains(" RT ") => Kind::Ignore,
                    "ANE" => Kind::DramAne { dir, edges },
                    _ => Kind::DramAgent { dir, edges },
                }
            }
            _ => Kind::Ignore,
        }
    }

    fn state_names(&self, ch: CFRef) -> Vec<String> {
        let n = unsafe { (self.api.state_count)(ch) }.max(0);
        (0..n).map(|i| unsafe { cf::string((self.api.state_name)(ch, i)) }.unwrap_or_default()).collect()
    }

    /// The clock of each state, 0 for idle ones. States run slowest to fastest
    /// like the table does; anything past its end runs at the top clock. With
    /// no table, a dummy clock of 1 keeps the busy percentage right.
    fn state_clocks(&self, ch: CFRef, table: &[u32]) -> Vec<u32> {
        let mut active = 0;
        self.state_names(ch)
            .iter()
            .map(|name| {
                if matches!(name.as_str(), "IDLE" | "DOWN" | "OFF") {
                    return 0;
                }
                active += 1;
                table.get(active - 1).or(table.last()).copied().unwrap_or(1)
            })
            .collect()
    }
}

fn energy_rail(name: &str) -> Option<Rail> {
    // Ultra chips prefix the die, as in "DIE_1_CPU Energy".
    if name.ends_with("CPU Energy") {
        Some(Rail::Cpu)
    } else if name.ends_with("GPU Energy") {
        Some(Rail::Gpu)
    } else {
        let base =
            name.trim_start_matches("DIE_").trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
        let stem = base.trim_end_matches(|c: char| c.is_ascii_digit());
        match stem {
            "ANE" => Some(Rail::Ane),
            "DRAM" => Some(Rail::Dram),
            _ => None,
        }
    }
}

/// The cluster letter in names like `ECPU2`, `MCPU04` or `DIE_1_PCPU3`.
fn core_letter(name: &str) -> Option<char> {
    let at = name.find("CPU")?;
    name[..at].chars().last()
}

/// Sorts core channels into logical order: by die, then cluster and core digits.
fn core_key(name: &str) -> (u32, usize, String) {
    let die =
        name.strip_prefix("DIE_").and_then(|r| r.split('_').next()).and_then(|d| d.parse().ok()).unwrap_or(0);
    let digits = name.rfind("CPU").map_or("", |i| &name[i + 3..]);
    (die, digits.len(), digits.to_string())
}

fn leading_number(s: &str) -> f64 {
    let s = s.trim_start();
    let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    s[..end].parse().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_channels_sort_into_logical_order() {
        let mut v = vec!["DIE_1_PCPU0", "PCPU10", "PCPU9", "DIE_0_PCPU11"];
        v.sort_by_key(|n| core_key(n));
        assert_eq!(v, ["PCPU9", "PCPU10", "DIE_0_PCPU11", "DIE_1_PCPU0"]);
        assert_eq!(core_letter("DIE_1_PCPU3"), Some('P'));
        assert_eq!(core_letter("MCPU04"), Some('M'));
    }

    #[test]
    fn energy_channels() {
        assert_eq!(energy_rail("CPU Energy"), Some(Rail::Cpu));
        assert_eq!(energy_rail("DIE_1_CPU Energy"), Some(Rail::Cpu));
        assert_eq!(energy_rail("ANE0"), Some(Rail::Ane));
        assert_eq!(energy_rail("DRAM0"), Some(Rail::Dram));
        assert_eq!(energy_rail("PCPUDTL410"), None);
        assert_eq!(energy_rail("GPU0"), None);
    }

    #[test]
    fn bandwidth_prefers_fine_agents_until_they_clip() {
        let mut d = Dram { seen: true, low: 0.0, mid: 2.0, high: 16.0, fine: 5.0, ..Dram::default() };
        assert_eq!(d.estimate(1.0), Some(5e9));
        d.clipped = true;
        d.mid = 120.0;
        assert_eq!(d.estimate(1.0), Some(120e9));
        d.bytes = 4e9;
        assert_eq!(d.estimate(2.0), Some(2e9));
    }

    #[test]
    fn idle_histogram_reads_zero() {
        let mut h = Histogram::default();
        h.add(1000, 0.0, 16.0, true, false);
        h.add(0, 16.0, 32.0, false, true);
        let h = h.finish();
        assert_eq!((h.low, h.mid, h.high), (0.0, 0.0, 16.0));
        assert_eq!(leading_number("  16GB/s"), 16.0);
    }
}
