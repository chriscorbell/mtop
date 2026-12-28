//! Live data from macOS.

mod battery;
mod cf;
mod coalition;
mod cpu;
mod disk;
mod dl;
mod gpu;
mod hid;
mod host;
mod iokit;
mod ioreport;
mod mem;
mod net;
mod nstat;
mod proc;
mod smc;
mod sysctl;

use crate::model::*;
use crate::source::Source;
use std::collections::HashMap;
use std::ffi::c_char;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Things that change slowly are read on this cadence instead of every tick.
const SLOW: Duration = Duration::from_secs(5);
const HID: Duration = Duration::from_millis(1900);
const GPU_STATS: Duration = Duration::from_millis(1900);
const BANDWIDTH: Duration = Duration::from_millis(3900);
/// Reading any CPU counter costs 7 ms, so do it less often. They accumulate,
/// so the averages still cover all of the time.
const CLOCKS: Duration = Duration::from_millis(1900);
/// Faster refresh rates reuse the previous reading.
const GPU: Duration = Duration::from_millis(450);

pub struct Mac {
    host: Arc<Host>,
    chip: Arc<host::Chip>,
    cpu: cpu::CpuTicks,
    reports: [(ioreport::Set, Duration, Later<ioreport::IoReport>); 3],
    reading: ioreport::Reading,
    gpu: gpu::GpuReader,
    smc: Option<smc::Smc>,
    hid: Option<hid::Hid>,
    thermal_level: ThermalNotify,
    mem: mem::Memory,
    net: net::NetReader,
    nstat: Option<nstat::NetStat>,
    disk: disk::DiskReader,
    battery: battery::BatteryReader,
    procs: proc::ProcReader,
    last: Option<Instant>,
    gpu_at: Option<Instant>,
    gpu_now: Gpu,
    gpu_procs_at: Option<Instant>,
    gpu_procs: HashMap<i32, f32>,
    /// How much of the GPU's busy time the renderer and the tiler were in use.
    gpu_units: (f32, f32),
    hid_at: Option<Instant>,
    slow_at: Option<Instant>,
    thermal: Thermal,
    battery_now: Option<Battery>,
    volumes: Vec<Volume>,
}

impl Mac {
    pub fn new() -> Mac {
        let (host, chip) = host::read();
        let (host, chip) = (Arc::new(host), Arc::new(chip));
        // Setting these up takes a tenth of a second or more each. Everything
        // else can be on screen by then.
        let open = |set| {
            let (host, chip) = (host.clone(), chip.clone());
            Later::start(move || {
                let mut r = ioreport::IoReport::new(set, &host, &chip)?;
                // The first sample is only there to compare the next one with.
                r.sample(&host, &chip);
                Some(r)
            })
        };
        let reports = [
            (ioreport::Set::Cpu, CLOCKS, open(ioreport::Set::Cpu)),
            (ioreport::Set::Gpu, GPU, open(ioreport::Set::Gpu)),
            (ioreport::Set::Bandwidth, BANDWIDTH, open(ioreport::Set::Bandwidth)),
        ];
        let smc = smc::Smc::open();
        let hid = if smc.as_ref().is_some_and(smc::Smc::has_cpu_temps) { None } else { hid::Hid::open() };
        Mac {
            mem: mem::Memory::new(host.mem_total),
            host,
            chip,
            cpu: cpu::CpuTicks::new(),
            reports,
            reading: ioreport::Reading::default(),
            gpu: gpu::GpuReader::new(),
            smc,
            hid,
            thermal_level: ThermalNotify::new(),
            net: net::NetReader::new(),
            nstat: nstat::NetStat::open(),
            disk: disk::DiskReader::new(),
            battery: battery::BatteryReader::new(),
            procs: proc::ProcReader::new(),
            last: None,
            gpu_at: None,
            gpu_now: Gpu::default(),
            gpu_procs_at: None,
            gpu_procs: HashMap::new(),
            gpu_units: (0.0, 0.0),
            hid_at: None,
            slow_at: None,
            thermal: Thermal::default(),
            battery_now: None,
            volumes: Vec::new(),
        }
    }
}

/// Something that is being set up on another thread.
enum Later<T> {
    Waiting(Receiver<Option<T>>),
    Done(Option<T>),
}

impl<T: Send + 'static> Later<T> {
    fn start(make: impl FnOnce() -> Option<T> + Send + 'static) -> Later<T> {
        let (tx, rx) = channel();
        std::thread::spawn(move || tx.send(make()));
        Later::Waiting(rx)
    }

    fn get(&mut self) -> Option<&mut T> {
        if let Later::Waiting(rx) = self {
            match rx.try_recv() {
                Ok(v) => *self = Later::Done(v),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => *self = Later::Done(None),
            }
        }
        match self {
            Later::Done(v) => v.as_mut(),
            Later::Waiting(_) => None,
        }
    }
}

/// Runs collectors one after another and records how long each one took.
struct Stopwatch {
    at: Instant,
    cpu: f64,
    laps: Vec<Lap>,
}

/// CPU seconds this thread has used, including inside the kernel.
fn thread_cpu() -> f64 {
    unsafe {
        let mut t: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t);
        t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
    }
}

impl Stopwatch {
    fn lap(&mut self, name: &'static str) {
        let (now, cpu) = (Instant::now(), thread_cpu());
        let wall = now.duration_since(self.at).as_secs_f32() * 1e6;
        self.laps.push(Lap { name, wall, cpu: ((cpu - self.cpu) * 1e6) as f32 });
        (self.at, self.cpu) = (now, cpu);
    }
}

fn due(at: &mut Option<Instant>, every: Duration) -> bool {
    let due = at.is_none_or(|t| t.elapsed() >= every);
    if due {
        *at = Some(Instant::now());
    }
    due
}

impl Source for Mac {
    fn host(&self) -> Arc<Host> {
        self.host.clone()
    }

    fn sample(&mut self) -> Snapshot {
        let now = Instant::now();
        let first = self.last.is_none();
        let dt = self.last.map_or(1.0, |t| now.duration_since(t).as_secs_f64()).max(0.001);
        self.last = Some(now);
        let mut s = Snapshot::empty(self.host.clone());
        s.at = now;
        s.dt = if first { 0.0 } else { dt };
        s.wall = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut w = Stopwatch { at: now, cpu: thread_cpu(), laps: Vec::with_capacity(12) };
        if let Some(n) = &self.nstat {
            n.request();
        }

        s.cpu = self.cpu.sample();
        w.lap("cpu");

        self.read_counters(ioreport::Set::Cpu);
        self.read_counters(ioreport::Set::Gpu);
        let reading = self.reading.clone();
        self.apply_clocks(&mut s, &reading);
        w.lap("clocks");

        // The driver's own figures cost over a millisecond to fetch. With
        // residency from above, only the memory and unit figures need them.
        if reading.gpu.is_none() || due(&mut self.gpu_at, GPU_STATS) {
            self.gpu_now = self.gpu.sample();
            let g = &self.gpu_now;
            if g.usage > 0.0 {
                self.gpu_units = (g.renderer / g.usage, g.tiler / g.usage);
            }
        }
        let clock = s.gpu.mhz;
        s.gpu = Gpu {
            mhz: clock,
            max_mhz: self.chip.clocks.gpu.last().copied().unwrap_or(0),
            ..self.gpu_now.clone()
        };
        if let Some((busy, _)) = reading.gpu {
            // Residency covers the whole interval; the registry figure is a
            // snapshot of whatever the driver last computed.
            s.gpu.available = true;
            s.gpu.usage = busy;
            // The same goes for the units, so only take their share from there.
            s.gpu.renderer = (busy * self.gpu_units.0).min(100.0);
            s.gpu.tiler = (busy * self.gpu_units.1).min(100.0);
        }
        w.lap("gpu");
        // As often as the GPU's own usage.
        if due(&mut self.gpu_procs_at, GPU) {
            self.gpu_procs = self.gpu.per_process();
        }
        w.lap("gpu clients");

        s.mem = self.mem.sample(dt);
        w.lap("memory");

        s.nets = self.net.sample(dt);
        s.disks = self.disk.sample(dt);
        w.lap("net+disk");

        if let Some(smc) = &self.smc {
            (s.power.system, s.power.adapter) = smc.power();
        }
        if let Some(smc) = &mut self.smc {
            smc.thermal(&mut self.thermal);
        }
        if let Some(hid) = &self.hid
            && due(&mut self.hid_at, HID)
        {
            hid.thermal(&mut self.thermal);
        }
        self.thermal.level = self.thermal_level.get();
        s.thermal = self.thermal.clone();
        w.lap("sensors");

        if due(&mut self.slow_at, SLOW) {
            self.battery_now = self.battery.sample();
            self.net.refresh();
            self.disk.rescan();
            self.volumes = self.disk.volumes();
        }
        s.battery = self.battery_now.clone();
        s.volumes = self.volumes.clone();
        w.lap("slow");

        let empty = HashMap::new();
        let net_by_pid = self.nstat.as_mut().map_or(&empty, |n| n.rates());
        let extra = proc::Extra { gpu: &self.gpu_procs, net: Some(net_by_pid) };
        (s.procs, s.ane.watts) = self.procs.sample(dt, &extra);
        if let Some(n) = &self.nstat {
            s.conns = n.connections();
        }
        w.lap("processes");

        // Last, because it can block for 15 ms and would skew the rates above.
        self.read_counters(ioreport::Set::Bandwidth);
        (s.mem.read_bw, s.mem.write_bw) = (self.reading.read_bw, self.reading.write_bw);
        w.lap("bandwidth");

        self.apply_power(&mut s, &reading);
        s.ane.bandwidth = self.reading.ane_bw;
        s.timings = w.laps;
        s
    }
}

impl Mac {
    fn read_counters(&mut self, set: ioreport::Set) {
        let Some((_, every, report)) = self.reports.iter_mut().find(|r| r.0 == set) else { return };
        if let Some(r) = report.get().filter(|r| r.due(*every))
            && let Some(new) = r.sample(&self.host, &self.chip)
        {
            self.reading.update(set, new);
        }
    }

    fn apply_clocks(&self, s: &mut Snapshot, r: &ioreport::Reading) {
        for (core, reading) in s.cpu.cores.iter_mut().zip(&r.cores) {
            if let Some((_, mhz)) = reading {
                core.mhz = *mhz;
            }
        }
        s.cpu.cluster_mhz = self
            .host
            .clusters
            .iter()
            .map(|c| {
                // Weight by how busy each core was, so parked cores don't count.
                let (mut sum, mut weight) = (0f64, 0f64);
                for (busy, mhz) in c.cores.iter().filter_map(|i| r.cores.get(*i).copied().flatten()) {
                    sum += mhz as f64 * busy as f64;
                    weight += busy as f64;
                }
                if weight > 0.0 { (sum / weight) as u32 } else { 0 }
            })
            .collect();
        s.gpu.mhz = r.gpu.map_or(0, |g| g.1);
    }

    fn apply_power(&self, s: &mut Snapshot, r: &ioreport::Reading) {
        s.power.gpu = r.gpu_watts;
        s.power.dram = r.dram_watts;
        // The chip's own counter where there is one, or the sum over apps.
        s.ane.watts = r.ane_watts.or(s.ane.watts);
        s.power.cpu = r.cpu_watts;
        if s.procs.iter().all(|p| p.energy_j == 0.0) {
            // Virtual machines have no energy counters, so zero means unknown.
            s.ane.watts = r.ane_watts;
            for p in &mut s.procs {
                p.watts = None;
            }
        } else if s.power.cpu.is_none() {
            // Chips from the M5 on report zero here even to root. The kernel
            // still bills energy to processes, so add those up, and assume the
            // same rate for CPU time that belongs to none of them.
            let seen = s.procs.iter().filter_map(|p| Some((p.watts?, p.cpu)));
            let (watts, cpu) = seen.fold((0.0, 0.0), |(w, c), (pw, pc)| (w + pw, c + pc));
            let busy = s.cpu.total * s.cpu.cores.len() as f32;
            let unseen = if cpu > 1.0 { (busy / cpu).clamp(1.0, 5.0) } else { 1.0 };
            s.power.cpu = Some(watts * unseen);
            s.power.cpu_estimated = true;
        }
        // Up to here a process's figure is only its CPU energy.
        let gpu: f32 = s.procs.iter().map(|p| p.gpu).sum();
        for p in &mut s.procs {
            if p.gpu > 0.0 {
                p.gpu_watts = s.power.gpu.unwrap_or(0.0) * p.gpu / gpu;
            }
            if p.gpu_watts + p.ane_watts > 0.0 {
                p.watts = Some(p.watts.unwrap_or(0.0) + p.gpu_watts + p.ane_watts);
            }
        }
    }
}

/// The system's thermal pressure level, published through `notify(3)`.
struct ThermalNotify(Option<i32>);

unsafe extern "C" {
    fn notify_register_check(name: *const c_char, token: *mut i32) -> u32;
    fn notify_get_state(token: i32, state: *mut u64) -> u32;
}

impl ThermalNotify {
    fn new() -> ThermalNotify {
        let mut token = 0;
        let r =
            unsafe { notify_register_check(c"com.apple.system.thermalpressurelevel".as_ptr(), &mut token) };
        ThermalNotify((r == 0).then_some(token))
    }

    fn get(&self) -> ThermalLevel {
        let Some(token) = self.0 else { return ThermalLevel::Nominal };
        let mut state = 0;
        unsafe { notify_get_state(token, &mut state) };
        match state {
            0 => ThermalLevel::Nominal,
            1 => ThermalLevel::Fair,
            2 => ThermalLevel::Serious,
            _ => ThermalLevel::Critical,
        }
    }
}

/// The IP in a sockaddr, as text.
pub(crate) unsafe fn socket_ip(sa: *const libc::sockaddr) -> Option<String> {
    if sa.is_null() {
        return None;
    }
    match (*sa).sa_family as i32 {
        libc::AF_INET => {
            let a = sa.cast::<libc::sockaddr_in>().read_unaligned();
            Some(std::net::Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)).to_string())
        }
        libc::AF_INET6 => {
            let a = sa.cast::<libc::sockaddr_in6>().read_unaligned();
            Some(std::net::Ipv6Addr::from(a.sin6_addr.s6_addr).to_string())
        }
        _ => None,
    }
}
