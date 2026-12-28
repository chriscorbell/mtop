//! Plain data shared between the samplers and everything that consumes them
//! (the TUI, `--json`, the demo source). Nothing in here is macOS-specific.

use std::sync::Arc;
use std::time::Instant;

/// Facts that don't change while mtop is running.
#[derive(Clone, Debug, Default)]
pub struct Host {
    pub hostname: String,
    pub os_version: String,
    pub chip: String,
    pub model: String,
    pub mem_total: u64,
    pub gpu_cores: u32,
    /// Unix seconds.
    pub boot_time: u64,
    pub clusters: Vec<Cluster>,
    /// The user mtop runs as.
    pub uid: u32,
}

impl Host {
    pub fn core_count(&self) -> usize {
        self.clusters.iter().map(|c| c.cores.len()).sum()
    }

    /// Compact core layout, such as `5S+10P`.
    pub fn core_layout(&self) -> String {
        let mut kinds: Vec<(char, usize)> = Vec::new();
        for c in &self.clusters {
            match kinds.iter_mut().find(|(l, _)| *l == c.letter()) {
                Some((_, n)) => *n += c.cores.len(),
                None => kinds.push((c.letter(), c.cores.len())),
            }
        }
        let parts: Vec<String> = kinds.iter().map(|(l, n)| format!("{n}{l}")).collect();
        parts.join("+")
    }
}

/// A CPU cluster: cores that share an L2 cache and a clock.
#[derive(Clone, Debug, Default)]
pub struct Cluster {
    /// What macOS calls this kind of core: `Efficiency`, `Performance`, `Super`.
    pub kind: String,
    /// Logical CPU numbers.
    pub cores: Vec<usize>,
    pub max_mhz: u32,
}

impl Cluster {
    pub fn letter(&self) -> char {
        self.kind.chars().next().unwrap_or('C').to_ascii_uppercase()
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub at: Instant,
    /// Unix seconds.
    pub wall: u64,
    /// Seconds covered by the rates in this snapshot.
    pub dt: f64,
    pub host: Arc<Host>,
    pub cpu: Cpu,
    pub gpu: Gpu,
    pub ane: Ane,
    pub mem: Mem,
    pub power: Power,
    pub thermal: Thermal,
    pub battery: Option<Battery>,
    pub nets: Vec<Net>,
    pub disks: Vec<Disk>,
    pub volumes: Vec<Volume>,
    pub procs: Vec<Proc>,
    pub conns: Vec<Conn>,
    /// How long each collector took, for `--bench`.
    pub timings: Vec<Lap>,
}

impl Snapshot {
    pub fn empty(host: Arc<Host>) -> Self {
        Snapshot {
            at: Instant::now(),
            wall: 0,
            dt: 0.0,
            host,
            cpu: Cpu::default(),
            gpu: Gpu::default(),
            ane: Ane::default(),
            mem: Mem::default(),
            power: Power::default(),
            thermal: Thermal::default(),
            battery: None,
            nets: Vec::new(),
            disks: Vec::new(),
            volumes: Vec::new(),
            procs: Vec::new(),
            conns: Vec::new(),
            timings: Vec::new(),
        }
    }

    /// The interface to show when the user hasn't picked one.
    pub fn primary_net(&self) -> Option<usize> {
        self.nets
            .iter()
            .position(|n| n.primary)
            .or_else(|| (0..self.nets.len()).max_by_key(|&i| self.nets[i].rx_total + self.nets[i].tx_total))
    }
}

/// Microseconds of wall-clock and of CPU time.
#[derive(Clone, Copy, Debug)]
pub struct Lap {
    pub name: &'static str,
    pub wall: f32,
    pub cpu: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Cpu {
    /// Whole-machine utilization, 0–100.
    pub total: f32,
    pub user: f32,
    pub system: f32,
    /// Indexed by logical CPU.
    pub cores: Vec<Core>,
    /// Average clock of each cluster while it was running, by `Host::clusters`.
    pub cluster_mhz: Vec<u32>,
    pub load: [f64; 3],
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Core {
    pub usage: f32,
    /// Average clock while the core was running; 0 when unknown or fully idle.
    pub mhz: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Gpu {
    pub available: bool,
    pub usage: f32,
    pub renderer: f32,
    pub tiler: f32,
    pub mhz: u32,
    pub max_mhz: u32,
    /// Unified memory the GPU is using right now.
    pub mem_used: u64,
    pub mem_alloc: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Ane {
    /// `None` when macOS doesn't report Neural Engine energy on this machine.
    pub watts: Option<f32>,
    /// Memory traffic to the Neural Engine in bytes per second.
    pub bandwidth: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pressure {
    #[default]
    Normal,
    Warning,
    Critical,
}

impl Pressure {
    pub fn label(self) -> &'static str {
        match self {
            Pressure::Normal => "normal",
            Pressure::Warning => "warning",
            Pressure::Critical => "critical",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Mem {
    pub total: u64,
    /// App + wired + compressed, the same sum Activity Monitor calls "Memory Used".
    pub used: u64,
    pub app: u64,
    pub wired: u64,
    pub compressed: u64,
    pub cached: u64,
    pub free: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    /// Bytes per second.
    pub swap_in: f64,
    pub swap_out: f64,
    pub pressure: Pressure,
    /// Estimated DRAM traffic in bytes per second.
    pub read_bw: Option<f64>,
    pub write_bw: Option<f64>,
}

impl Mem {
    pub fn used_pct(&self) -> f32 {
        pct(self.used, self.total)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Power {
    /// Everything the machine draws, from the SMC.
    pub system: Option<f32>,
    pub cpu: Option<f32>,
    /// The CPU figure was added up from per-process energy because the chip's
    /// own counter reads zero.
    pub cpu_estimated: bool,
    pub gpu: Option<f32>,
    pub dram: Option<f32>,
    /// Power coming in from the charger.
    pub adapter: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThermalLevel {
    #[default]
    Nominal,
    Fair,
    Serious,
    Critical,
}

impl ThermalLevel {
    pub fn label(self) -> &'static str {
        match self {
            ThermalLevel::Nominal => "nominal",
            ThermalLevel::Fair => "fair",
            ThermalLevel::Serious => "throttling",
            ThermalLevel::Critical => "critical",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Thermal {
    pub level: ThermalLevel,
    pub cpu: Option<f32>,
    pub cpu_max: Option<f32>,
    pub gpu: Option<f32>,
    pub gpu_max: Option<f32>,
    pub ssd: Option<f32>,
    pub fans: Vec<Fan>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Fan {
    pub rpm: f32,
    pub min: f32,
    pub max: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BatteryState {
    Charging,
    Discharging,
    #[default]
    Idle,
}

#[derive(Clone, Debug, Default)]
pub struct Battery {
    pub percent: f32,
    pub state: BatteryState,
    pub plugged: bool,
    /// Positive while charging.
    pub watts: f32,
    pub minutes_left: Option<u32>,
    pub cycles: u32,
    /// Full-charge capacity against design capacity.
    pub health: f32,
    pub temp: Option<f32>,
    pub adapter_watts: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Net {
    /// BSD name, such as `en0`.
    pub name: String,
    /// What System Settings calls it, such as `Wi-Fi`.
    pub label: String,
    pub primary: bool,
    pub up: bool,
    pub addr: Option<String>,
    pub rx_total: u64,
    pub tx_total: u64,
    /// Bytes per second.
    pub rx: f64,
    pub tx: f64,
}

/// A physical disk.
#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub name: String,
    /// Bytes per second.
    pub read: f64,
    pub write: f64,
    /// Operations per second.
    pub read_ops: f64,
    pub write_ops: f64,
    pub read_total: u64,
    pub write_total: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Volume {
    pub name: String,
    pub mount: String,
    pub fs: String,
    pub total: u64,
    pub free: u64,
    pub network: bool,
}

impl Volume {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }
    pub fn used_pct(&self) -> f32 {
        pct(self.used(), self.total)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProcState {
    Running,
    #[default]
    Sleeping,
    Stopped,
    Zombie,
}

impl ProcState {
    pub fn label(self) -> &'static str {
        match self {
            ProcState::Running => "running",
            ProcState::Sleeping => "sleeping",
            ProcState::Stopped => "stopped",
            ProcState::Zombie => "zombie",
        }
    }
}

/// The parts of a process that are looked up once and then shared.
#[derive(Debug, Default)]
pub struct ProcInfo {
    pub name: String,
    pub path: String,
    /// Full command line; empty when macOS won't let us read it.
    pub args: String,
    pub user: String,
    pub uid: u32,
    /// Unix microseconds.
    pub start: u64,
    /// An Intel binary running under Rosetta.
    pub translated: bool,
}

pub const SPARK: usize = 16;

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    pub info: Arc<ProcInfo>,
    pub state: ProcState,
    pub nice: i8,
    pub threads: u32,
    /// Percent of one core.
    pub cpu: f32,
    /// The figures cover a group of processes, and this one's part of them is
    /// an estimate.
    pub estimated: bool,
    /// Percent of the GPU's time.
    pub gpu: f32,
    /// Physical footprint, the number Activity Monitor shows.
    pub mem: u64,
    pub mem_peak: u64,
    pub rss: u64,
    pub neural: u64,
    /// CPU, GPU and Neural Engine power together. `None` when unknown.
    pub watts: Option<f32>,
    pub gpu_watts: f32,
    pub ane_watts: f32,
    pub energy_j: f64,
    /// Bytes per second.
    pub disk_read: f64,
    pub disk_write: f64,
    pub disk_read_total: u64,
    pub disk_write_total: u64,
    pub net_rx: f64,
    pub net_tx: f64,
    /// CPU time since the process started, in seconds.
    pub cpu_time: f64,
    /// Share of CPU time spent on the fastest cores, 0–100.
    pub fast_core_pct: Option<f32>,
    /// Instructions per cycle.
    pub ipc: Option<f32>,
    /// Recent CPU use, oldest first, 0–100 per step.
    pub spark: [u8; SPARK],
    /// Another user's process, about which macOS won't say everything.
    pub limited: bool,
}

impl Default for Proc {
    fn default() -> Self {
        Proc {
            pid: 0,
            ppid: 0,
            info: Arc::new(ProcInfo::default()),
            state: ProcState::default(),
            nice: 0,
            threads: 0,
            cpu: 0.0,
            estimated: false,
            gpu: 0.0,
            mem: 0,
            mem_peak: 0,
            rss: 0,
            neural: 0,
            watts: None,
            gpu_watts: 0.0,
            ane_watts: 0.0,
            energy_j: 0.0,
            disk_read: 0.0,
            disk_write: 0.0,
            disk_read_total: 0,
            disk_write_total: 0,
            net_rx: 0.0,
            net_tx: 0.0,
            cpu_time: 0.0,
            fast_core_pct: None,
            ipc: None,
            spark: [0; SPARK],
            limited: false,
        }
    }
}

/// An open socket, attributed to a process.
#[derive(Clone, Debug, Default)]
pub struct Conn {
    pub pid: i32,
    pub proto: &'static str,
    pub remote: String,
    pub state: String,
    pub rx: u64,
    pub tx: u64,
}

pub fn pct(part: u64, whole: u64) -> f32 {
    if whole == 0 { 0.0 } else { (part as f64 / whole as f64 * 100.0) as f32 }
}
