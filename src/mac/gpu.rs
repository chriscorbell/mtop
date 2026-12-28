//! GPU utilization and per-process GPU time, from the accelerator's registry
//! entry and its user clients.

use super::cf::{self, Cf};
use super::iokit::Entry;
use crate::model::Gpu;
use std::collections::HashMap;
use std::time::Instant;

pub struct GpuReader {
    accel: Option<Entry>,
    keys: Keys,
    /// By registry id.
    clients: HashMap<u64, Client>,
    round: u64,
}

/// A process's connection to the GPU driver.
struct Client {
    pid: Option<i32>,
    /// GPU nanoseconds used, and when that was read.
    used: u64,
    at: Instant,
    /// Readings in a row without any work.
    idle: u32,
    round: u64,
}

struct Keys {
    stats: Cf,
    device: Cf,
    renderer: Cf,
    tiler: Cf,
    in_use: Cf,
    alloc: Cf,
    app_usage: Cf,
    gpu_time: Cf,
    creator: Cf,
}

impl GpuReader {
    pub fn new() -> GpuReader {
        GpuReader {
            accel: Entry::service(c"IOAccelerator"),
            keys: Keys {
                stats: Cf::str("PerformanceStatistics"),
                device: Cf::str("Device Utilization %"),
                renderer: Cf::str("Renderer Utilization %"),
                tiler: Cf::str("Tiler Utilization %"),
                in_use: Cf::str("In use system memory"),
                alloc: Cf::str("Alloc system memory"),
                app_usage: Cf::str("AppUsage"),
                gpu_time: Cf::str("accumulatedGPUTime"),
                creator: Cf::str("IOUserClientCreator"),
            },
            clients: HashMap::new(),
            round: 0,
        }
    }

    pub fn sample(&self) -> Gpu {
        let k = &self.keys;
        let Some(stats) = self.accel.as_ref().and_then(|a| a.prop(&k.stats)) else {
            return Gpu::default();
        };
        let num = |key: &Cf| cf::int(cf::get(stats.raw(), key)).unwrap_or(0).max(0) as u64;
        Gpu {
            available: true,
            usage: num(&k.device).min(100) as f32,
            renderer: num(&k.renderer).min(100) as f32,
            tiler: num(&k.tiler).min(100) as f32,
            mem_used: num(&k.in_use),
            mem_alloc: num(&k.alloc),
            ..Gpu::default()
        }
    }

    /// Percent of the GPU's time each process used since the last call.
    pub fn per_process(&mut self) -> HashMap<i32, f32> {
        const IDLE: u32 = 5;
        let mut out: HashMap<i32, f32> = HashMap::new();
        let Some(clients) = self.accel.as_ref().and_then(Entry::children) else { return out };
        self.round += 1;
        for entry in clients {
            let id = entry.id();
            let known = self.clients.get(&id);
            // Most processes that opened the GPU hardly ever use it. Look at
            // those less often.
            let resting = known.is_some_and(|c| c.idle >= IDLE && !(self.round + id).is_multiple_of(4));
            let used =
                if resting || known.is_some_and(|c| c.pid.is_none()) { None } else { self.used(&entry) };
            let c = self.clients.entry(id).or_insert_with(|| Client {
                pid: entry.prop(&self.keys.creator).and_then(|s| parse_creator(&cf::string(s.raw())?)),
                used: used.unwrap_or(0),
                at: Instant::now(),
                idle: 0,
                round: 0,
            });
            c.round = self.round;
            let (Some(pid), Some(used)) = (c.pid, used) else { continue };
            let secs = c.at.elapsed().as_secs_f64();
            let new = used.saturating_sub(c.used);
            (c.used, c.at) = (used, Instant::now());
            c.idle = if new == 0 { c.idle + 1 } else { 0 };
            if new > 0 && secs > 0.0 {
                let pct = out.entry(pid).or_default();
                *pct = (*pct + (new as f64 / 1e9 / secs * 100.0) as f32).min(100.0);
            }
        }
        let round = self.round;
        self.clients.retain(|_, c| c.round == round);
        out
    }

    fn used(&self, client: &Entry) -> Option<u64> {
        let queues = client.prop(&self.keys.app_usage)?;
        let ns = cf::iter(queues.raw()).filter_map(|q| cf::int(cf::get(q, &self.keys.gpu_time)));
        Some(ns.sum::<i64>().max(0) as u64)
    }
}

/// `"pid 419, WindowServer"`
fn parse_creator(s: &str) -> Option<i32> {
    s.strip_prefix("pid ")?.split(',').next()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creator() {
        assert_eq!(parse_creator("pid 419, WindowServer"), Some(419));
        assert_eq!(parse_creator("WindowServer"), None);
    }
}
