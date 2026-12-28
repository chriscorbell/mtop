//! A made-up Mac, for screenshots, tests, and trying mtop on other systems.
//! It is deterministic: the same number of steps gives the same picture.

use crate::model::*;
use crate::source::Source;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const GB: u64 = 1 << 30;
const MB: u64 = 1 << 20;
const TB: u64 = 1_000_000_000_000;
/// Watts one busy core draws, by cluster.
const CORE_WATTS: [f32; 3] = [4.6, 4.6, 0.7];
/// Watts per percent of GPU use.
const GPU_WATTS: f32 = 0.24;

/// How a made-up process behaves.
struct Role {
    pid: i32,
    ppid: i32,
    name: &'static str,
    path: &'static str,
    args: &'static str,
    root: bool,
    cpu: f32,
    gpu: f32,
    mem_mb: u64,
    threads: u32,
    net_kb: f64,
    disk_kb: f64,
    /// Seconds between bursts of work; 0 for steady ones.
    period: f64,
}

#[rustfmt::skip]
const ROLES: &[Role] = &[
    role(1, 0, "launchd", "/sbin/launchd", "", true, 0.4, 0.0, 28, 4, 0.0, 12.0, 0.0),
    role(148, 1, "logd", "/usr/libexec/logd", "", true, 1.2, 0.0, 44, 6, 0.0, 60.0, 0.0),
    role(171, 1, "fseventsd", "/System/Library/Frameworks/CoreServices.framework/Support/fseventsd", "", true, 0.6, 0.0, 12, 9, 0.0, 40.0, 0.0),
    role(184, 1, "mds", "/System/Library/Frameworks/CoreServices.framework/Support/mds", "", true, 1.1, 0.0, 78, 11, 0.0, 90.0, 24.0),
    role(402, 1, "WindowServer", "/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer", "-daemon", true, 21.0, 9.5, 1240, 24, 0.0, 0.0, 9.0),
    role(418, 1, "mDNSResponder", "/usr/sbin/mDNSResponder", "", true, 0.3, 0.0, 9, 4, 1.4, 0.0, 0.0),
    role(520, 1, "coreaudiod", "/usr/sbin/coreaudiod", "", true, 3.1, 0.0, 41, 12, 0.0, 0.0, 0.0),
    role(611, 1, "mds_stores", "/System/Library/Frameworks/CoreServices.framework/Support/mds_stores", "", true, 4.0, 0.0, 210, 7, 0.0, 2200.0, 31.0),
    role(803, 1, "Finder", "/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder", "", false, 0.5, 0.0, 164, 8, 0.0, 0.0, 0.0),
    role(807, 1, "Dock", "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock", "", false, 0.3, 0.0, 96, 5, 0.0, 0.0, 0.0),
    role(840, 1, "Safari", "/Applications/Safari.app/Contents/MacOS/Safari", "", false, 5.5, 0.4, 612, 18, 24.0, 30.0, 14.0),
    role(861, 840, "Safari Networking", "/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.Networking", "", false, 2.0, 0.0, 88, 9, 1650.0, 45.0, 14.0),
    role(866, 840, "Safari Graphics and Media", "/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.GPU", "", false, 6.2, 5.8, 344, 21, 0.0, 0.0, 14.0),
    role(872, 840, "Safari Web Content", "/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.WebContent", "", false, 12.0, 0.0, 938, 12, 0.0, 0.0, 14.0),
    role(875, 840, "Safari Web Content", "/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.WebContent", "", false, 1.4, 0.0, 402, 9, 0.0, 0.0, 20.0),
    role(1102, 1, "Ghostty", "/Applications/Ghostty.app/Contents/MacOS/ghostty", "", false, 3.4, 1.9, 238, 14, 0.0, 0.0, 6.0),
    role(1110, 1102, "zsh", "/bin/zsh", "-l", false, 0.0, 0.0, 6, 1, 0.0, 0.0, 0.0),
    role(1164, 1110, "cargo", "/opt/cargo/bin/cargo", "build --release", false, 1.8, 0.0, 122, 18, 0.0, 900.0, 40.0),
    role(1181, 1164, "rustc", "/opt/cargo/bin/rustc", "--crate-name parser --edition=2024 src/lib.rs -C opt-level=3", false, 186.0, 0.0, 912, 16, 0.0, 14200.0, 40.0),
    role(1182, 1164, "rustc", "/opt/cargo/bin/rustc", "--crate-name engine --edition=2024 src/lib.rs -C opt-level=3", false, 142.0, 0.0, 744, 16, 0.0, 9800.0, 40.0),
    role(1186, 1164, "rustc", "/opt/cargo/bin/rustc", "--crate-name render --edition=2024 src/lib.rs -C opt-level=3", false, 97.0, 0.0, 588, 16, 0.0, 6100.0, 40.0),
    role(1121, 1102, "zsh", "/bin/zsh", "-l", false, 0.0, 0.0, 6, 1, 0.0, 0.0, 0.0),
    role(1240, 1121, "mtop", "/usr/local/bin/mtop", "", false, 1.6, 0.0, 9, 5, 0.0, 0.0, 0.0),
    role(1302, 1, "mlx_lm.server", "/opt/venv/bin/python3", "-m mlx_lm.server --model gemma-27b-4bit", false, 34.0, 61.0, 16900, 22, 2.0, 0.0, 26.0),
    role(1377, 1, "Music", "/System/Applications/Music.app/Contents/MacOS/Music", "", false, 4.2, 0.7, 318, 17, 48.0, 12.0, 0.0),
    role(1409, 1, "Mail", "/System/Applications/Mail.app/Contents/MacOS/Mail", "", false, 0.8, 0.0, 276, 11, 0.6, 8.0, 0.0),
    role(1455, 1, "Zed", "/Applications/Zed.app/Contents/MacOS/zed", "~/code/mtop", false, 8.8, 2.6, 726, 38, 3.0, 25.0, 11.0),
    role(1471, 1455, "rust-analyzer", "/opt/cargo/bin/rust-analyzer", "", false, 24.0, 0.0, 2310, 27, 0.0, 320.0, 18.0),
    role(1498, 1455, "node", "/usr/local/bin/node", "vtsls --stdio", false, 1.1, 0.0, 412, 13, 0.0, 0.0, 18.0),
    role(1530, 1, "Final Cut Pro", "/Applications/Final Cut Pro.app/Contents/MacOS/Final Cut Pro", "", false, 41.0, 14.0, 3480, 46, 0.0, 52000.0, 33.0),
    role(1602, 1, "Steam Helper", "/Applications/Steam.app/Contents/MacOS/Steam Helper", "", false, 2.4, 0.5, 194, 19, 6.0, 2.0, 0.0),
    role(1711, 1, "photoanalysisd", "/System/Library/PrivateFrameworks/PhotoAnalysis.framework/photoanalysisd", "", false, 6.0, 0.0, 180, 6, 0.0, 700.0, 47.0),
    role(1760, 1, "cloudd", "/System/Library/PrivateFrameworks/CloudKitDaemon.framework/cloudd", "", false, 0.9, 0.0, 62, 7, 210.0, 60.0, 22.0),
    role(1804, 1, "bird", "/System/Library/PrivateFrameworks/CloudDocsDaemon.framework/bird", "", false, 0.4, 0.0, 48, 5, 0.0, 14.0, 0.0),
    role(1833, 1, "Spotlight", "/System/Library/CoreServices/Spotlight.app/Contents/MacOS/Spotlight", "", false, 0.2, 0.0, 112, 6, 0.0, 0.0, 0.0),
    role(1911, 1, "Messages", "/System/Applications/Messages.app/Contents/MacOS/Messages", "", false, 0.4, 0.0, 188, 7, 0.4, 0.0, 0.0),
    role(1950, 1, "ControlCenter", "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter", "", false, 0.6, 0.0, 74, 5, 0.0, 0.0, 0.0),
];

#[allow(clippy::too_many_arguments)]
const fn role(
    pid: i32,
    ppid: i32,
    name: &'static str,
    path: &'static str,
    args: &'static str,
    root: bool,
    cpu: f32,
    gpu: f32,
    mem_mb: u64,
    threads: u32,
    net_kb: f64,
    disk_kb: f64,
    period: f64,
) -> Role {
    Role { pid, ppid, name, path, args, root, cpu, gpu, mem_mb, threads, net_kb, disk_kb, period }
}

pub struct Demo {
    host: Arc<Host>,
    procs: Vec<Proc>,
    /// Seconds of made-up time.
    t: f64,
    /// Fixed step, or real time when `None`.
    step: Option<f64>,
    last: Instant,
    seed: u64,
    net: [u64; 2],
    disk: [u64; 2],
}

impl Demo {
    /// `step` advances the clock by a fixed number of seconds per sample
    /// instead of following real time.
    pub fn new(step: Option<f64>) -> Demo {
        let now = unix_now();
        let cluster = |kind: &str, from: usize, n: usize, max_mhz| Cluster {
            kind: kind.into(),
            cores: (from..from + n).collect(),
            max_mhz,
        };
        let host = Host {
            hostname: "demo".into(),
            os_version: "27.2".into(),
            chip: "Apple M4 Pro".into(),
            model: "Mac16,8".into(),
            mem_total: 48 * GB,
            gpu_cores: 20,
            boot_time: now - (4 * 86400 + 7 * 3600),
            clusters: vec![
                cluster("Performance", 4, 5, 4512),
                cluster("Performance", 9, 5, 4512),
                cluster("Efficiency", 0, 4, 2592),
            ],
            uid: 501,
        };
        let start = (now - 3 * 3600) * 1_000_000;
        let procs = ROLES
            .iter()
            .map(|r| Proc {
                pid: r.pid,
                ppid: r.ppid,
                threads: r.threads,
                cpu_time: r.cpu as f64 * 41.0 + r.pid as f64 * 0.02,
                energy_j: r.cpu as f64 * 310.0,
                fast_core_pct: Some(if r.cpu > 20.0 { 91.0 } else { 38.0 }),
                ipc: Some(1.4 + (r.pid % 23) as f32 * 0.1),
                disk_read_total: (r.disk_kb * 2.4e6) as u64 + r.pid as u64 * 9000,
                disk_write_total: (r.disk_kb * 1.1e6) as u64 + r.pid as u64 * 4000,
                info: Arc::new(ProcInfo {
                    name: r.name.into(),
                    path: r.path.into(),
                    args: format!("{} {}", r.path, r.args).trim_end().into(),
                    user: if r.root { "root" } else { "me" }.into(),
                    uid: if r.root { 0 } else { 501 },
                    start: start + r.pid as u64 * 1_000_000,
                    translated: r.name == "Steam Helper",
                }),
                ..Proc::default()
            })
            .collect();
        Demo {
            host: Arc::new(host),
            procs,
            t: 0.0,
            step,
            last: Instant::now(),
            seed: 0x9e37_79b9_7f4a_7c15,
            net: [18_400_000_000, 2_100_000_000],
            disk: [912_000_000_000, 455_000_000_000],
        }
    }

    /// Carry on in real time.
    pub fn follow_clock(mut self) -> Demo {
        self.step = None;
        self.last = Instant::now();
        self
    }

    /// Uniform noise from 0 to 1.
    fn noise(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A slow wave from 0 to 1 with the given period.
    fn wave(&self, period: f64, phase: f64) -> f64 {
        0.5 + 0.5 * ((self.t / period + phase) * std::f64::consts::TAU).sin()
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Source for Demo {
    fn host(&self) -> Arc<Host> {
        self.host.clone()
    }

    fn sample(&mut self) -> Snapshot {
        let now = Instant::now();
        let dt = self.step.unwrap_or_else(|| now.duration_since(self.last).as_secs_f64()).max(0.001);
        self.last = now;
        self.t += dt;
        let mut s = Snapshot::empty(self.host.clone());
        (s.at, s.dt, s.wall) = (now, dt, unix_now());

        for (i, r) in ROLES.iter().enumerate() {
            let busy = if r.period > 0.0 {
                // Two waves that don't line up look less like a machine.
                let w = self.wave(r.period, i as f64 * 0.37) * 0.65
                    + self.wave(r.period * 0.31, i as f64 * 0.73) * 0.35;
                0.12 + 1.15 * w * w * (3.0 - 2.0 * w)
            } else {
                0.8
            };
            let mut around = |v: f64, spread: f64| v * busy * (1.0 - spread / 2.0 + spread * self.noise());
            let cpu = around(r.cpu as f64, 0.5) as f32;
            let gpu = around(r.gpu as f64, 0.3) as f32;
            let net = around(r.net_kb * 1000.0, 1.2);
            let disk = around(r.disk_kb * 1000.0, 1.6);
            let mem = r.mem_mb as f64 * MB as f64 * (0.96 + 0.05 * self.wave(90.0, i as f64 * 0.21));
            let p = &mut self.procs[i];
            // Real load doesn't jump around between samples.
            p.cpu += (cpu - p.cpu) * 0.6;
            p.gpu += (gpu - p.gpu) * 0.5;
            p.net_rx = net * 0.92;
            p.net_tx = net * 0.08;
            p.disk_read = disk * 0.7;
            p.disk_write = disk * 0.3;
            p.mem = mem as u64;
            p.mem_peak = p.mem_peak.max(p.mem + p.mem / 9);
            p.rss = p.mem + p.mem / 20;
            p.cpu_time += p.cpu as f64 / 100.0 * dt;
            p.disk_read_total += (p.disk_read * dt) as u64;
            p.disk_write_total += (p.disk_write * dt) as u64;
            let watts = p.cpu / 100.0 * if p.cpu > 20.0 { 3.4 } else { 0.8 };
            p.gpu_watts = p.gpu * GPU_WATTS;
            p.watts = Some(watts + p.gpu_watts);
            p.energy_j += watts as f64 * dt;
            p.state = if p.cpu > 15.0 { ProcState::Running } else { ProcState::Sleeping };
            p.spark.rotate_left(1);
            p.spark[SPARK - 1] = p.cpu.clamp(0.0, 100.0) as u8;
        }
        s.procs = self.procs.clone();

        // Spread the work over cores: performance cores first, the rest of
        // the light work on efficiency cores.
        let total: f32 = s.procs.iter().map(|p| p.cpu).sum();
        let light = total.min(130.0) * 0.6;
        s.cpu.cores = vec![Core::default(); 14];
        let mut watts = 0.0;
        for (c, cl) in self.host.clone().clusters.iter().enumerate() {
            let load = match c {
                2 => light,
                0 => (total - light) * 0.62,
                _ => (total - light) * 0.38,
            };
            let mut max = 0.0f32;
            for (k, core) in cl.cores.iter().enumerate() {
                let share = load / cl.cores.len() as f32 * (1.35 - 0.17 * k as f32);
                let usage = (share * (0.75 + 0.5 * self.noise() as f32)).clamp(0.4, 100.0);
                max = max.max(usage);
                watts += usage / 100.0 * CORE_WATTS[c];
                s.cpu.cores[*core] = Core { usage, mhz: 0 };
            }
            let mhz = (cl.max_mhz as f32 * (0.35 + 0.65 * (max / 70.0).min(1.0))) as u32;
            cl.cores.iter().for_each(|c| s.cpu.cores[*c].mhz = mhz);
            s.cpu.cluster_mhz.push(mhz);
        }
        s.cpu.total = s.cpu.cores.iter().map(|c| c.usage).sum::<f32>() / 14.0;
        s.cpu.system = s.cpu.total * 0.17;
        s.cpu.user = s.cpu.total - s.cpu.system;
        let load = s.cpu.total as f64 / 100.0 * 14.0;
        s.cpu.load = [load * 1.1, load * 0.9 + 0.6, load * 0.6 + 1.9];

        let usage = s.procs.iter().map(|p| p.gpu).sum::<f32>().min(100.0);
        s.gpu = Gpu {
            available: true,
            usage,
            renderer: usage * 0.97,
            tiler: usage * 0.21,
            mhz: 338 + (usage * 12.4) as u32,
            max_mhz: 1578,
            mem_used: 15 * GB + 400 * MB,
            mem_alloc: 19 * GB,
        };
        s.ane = Ane { watts: Some(0.3 + 2.1 * self.wave(37.0, 0.2).powi(6) as f32), bandwidth: None };

        let used: u64 = s.procs.iter().map(|p| p.mem).sum();
        let (wired, compressed) = (3 * GB + 300 * MB, GB + 800 * MB);
        s.mem = Mem {
            total: 48 * GB,
            app: used * 9 / 10,
            wired,
            compressed,
            used: used * 9 / 10 + wired + compressed,
            cached: 7 * GB + 600 * MB,
            swap_total: 2 * GB,
            swap_used: 412 * MB,
            read_bw: Some(9e9 + usage as f64 * 1.3e9),
            write_bw: Some(4e9 + usage as f64 * 0.4e9),
            ..Mem::default()
        };
        s.mem.free = s.mem.total.saturating_sub(s.mem.used + s.mem.cached);

        let gpu_watts = 0.4 + usage * GPU_WATTS;
        s.power = Power {
            system: Some(9.5 + (watts + gpu_watts) * 1.12),
            cpu: Some(watts),
            cpu_estimated: false,
            gpu: Some(gpu_watts),
            dram: Some(1.1 + usage * 0.03),
            adapter: Some(0.0),
        };
        let heat = self.wave(120.0, 0.0) as f32;
        s.thermal = Thermal {
            level: ThermalLevel::Nominal,
            cpu: Some(61.0 + s.cpu.total * 0.25 + heat * 3.0),
            cpu_max: Some(69.0 + s.cpu.total * 0.3 + heat * 3.0),
            gpu: Some(55.0 + usage * 0.2 + heat * 2.0),
            gpu_max: Some(59.0 + usage * 0.2 + heat * 2.0),
            ssd: Some(43.0),
            fans: (0..2)
                .map(|i| Fan { rpm: 2310.0 + heat * 240.0 + i as f32 * 31.0, min: 2317.0, max: 7826.0 })
                .collect(),
        };
        let percent = 78.0 - (self.t / 90.0) as f32 % 40.0;
        let draw = s.power.system.unwrap_or(20.0);
        s.battery = Some(Battery {
            percent,
            state: BatteryState::Discharging,
            plugged: false,
            watts: -draw,
            minutes_left: Some((percent * 0.72 / draw * 60.0) as u32),
            cycles: 112,
            health: 97.0,
            temp: Some(31.5),
            adapter_watts: None,
        });

        let rx: f64 =
            s.procs.iter().map(|p| p.net_rx).sum::<f64>() * (0.4 + 1.8 * self.wave(17.0, 0.4).powi(3));
        let tx: f64 =
            s.procs.iter().map(|p| p.net_tx).sum::<f64>() * (0.3 + 2.4 * self.wave(11.0, 0.1).powi(2));
        self.net = [self.net[0] + (rx * dt) as u64, self.net[1] + (tx * dt) as u64];
        s.nets = vec![
            Net {
                name: "en0".into(),
                label: "Wi-Fi".into(),
                primary: true,
                up: true,
                // From the range reserved for documentation.
                addr: Some("192.0.2.24".into()),
                rx_total: self.net[0],
                tx_total: self.net[1],
                rx,
                tx,
            },
            Net {
                name: "lo0".into(),
                label: "Loopback".into(),
                up: true,
                addr: Some("127.0.0.1".into()),
                rx_total: 1_210_000_000,
                tx_total: 1_210_000_000,
                rx: 5200.0,
                tx: 5200.0,
                ..Net::default()
            },
        ];
        let read: f64 = s.procs.iter().map(|p| p.disk_read).sum();
        let write: f64 = s.procs.iter().map(|p| p.disk_write).sum();
        self.disk = [self.disk[0] + (read * dt) as u64, self.disk[1] + (write * dt) as u64];
        s.disks = vec![Disk {
            name: "disk0".into(),
            read,
            write,
            read_ops: read / 61_000.0,
            write_ops: write / 48_000.0,
            read_total: self.disk[0],
            write_total: self.disk[1],
        }];
        let volume = |name: &str, mount: &str, total, free| Volume {
            name: name.into(),
            mount: mount.into(),
            fs: "apfs".into(),
            total,
            free,
            network: false,
        };
        s.volumes = vec![
            volume("Macintosh HD", "/", TB, 388 * TB / 1000),
            volume("Backups", "/Volumes/Backups", 4 * TB, 1370 * TB / 1000),
        ];
        let conn = |pid, proto, remote: &str, rx, tx| Conn {
            pid,
            proto,
            remote: remote.into(),
            state: "Established".into(),
            rx,
            tx,
        };
        s.conns = vec![
            conn(861, "tcp", "203.0.113.10:443", 48_200_000, 1_900_000),
            conn(861, "udp", "203.0.113.77:443", 212_000_000, 3_400_000),
            conn(861, "tcp", "[2001:db8::4]:443", 910_000, 88_000),
            conn(1377, "tcp", "198.51.100.8:443", 61_000_000, 240_000),
            conn(1760, "tcp", "198.51.100.31:443", 7_700_000, 5_100_000),
        ];
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_repeatable_and_sane() {
        let run = || {
            let mut d = Demo::new(Some(1.0));
            (0..120).map(|_| d.sample()).collect::<Vec<_>>()
        };
        let (a, b) = (run(), run());
        assert_eq!(a[119].cpu.total, b[119].cpu.total);
        for s in &a {
            assert!((0.0..=100.0).contains(&s.cpu.total));
            assert!(s.mem.used + s.mem.cached <= s.mem.total, "{:?}", s.mem);
            assert!(s.power.system.unwrap() > s.power.cpu.unwrap() + s.power.gpu.unwrap());
        }
    }

    #[test]
    fn every_parent_exists() {
        for r in ROLES {
            assert!(r.ppid == 0 || ROLES.iter().any(|p| p.pid == r.ppid), "{}", r.name);
        }
    }
}
