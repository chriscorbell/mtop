//! Fixed-size histories behind the graphs.

use crate::model::Snapshot;
use std::collections::HashMap;

/// Enough for two samples per column on a very wide terminal.
const CAP: usize = 1024;

/// The last `CAP` values, newest last.
#[derive(Clone, Default)]
pub struct Series {
    buf: Vec<f32>,
    head: usize,
}

impl Series {
    pub fn push(&mut self, v: f32) {
        let v = if v.is_finite() { v } else { 0.0 };
        if self.buf.len() < CAP {
            self.buf.push(v);
        } else {
            self.buf[self.head] = v;
            self.head = (self.head + 1) % CAP;
        }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// `back` 0 is the newest value.
    pub fn back(&self, back: usize) -> Option<f32> {
        let n = self.buf.len();
        if back >= n { None } else { Some(self.buf[(self.head + n - 1 - back) % n]) }
    }

    /// The largest of the newest `n` values.
    pub fn max(&self, n: usize) -> f32 {
        (0..n.min(self.len())).filter_map(|i| self.back(i)).fold(0.0, f32::max)
    }
}

#[derive(Clone, Default)]
pub struct IfHistory {
    pub rx: Series,
    pub tx: Series,
    pub rx_peak: f64,
    pub tx_peak: f64,
}

/// One process, recorded while its details are open.
#[derive(Clone, Default)]
pub struct ProcHistory {
    pub pid: i32,
    pub start: u64,
    pub cpu: Series,
    pub gpu: Series,
    pub mem: Series,
    pub watts: Series,
}

#[derive(Default)]
pub struct History {
    pub cpu: Series,
    pub cores: Vec<Series>,
    pub gpu: Series,
    pub mem: Series,
    pub mem_bw: Series,
    pub power: Series,
    pub nets: HashMap<String, IfHistory>,
    pub disk_read: Series,
    pub disk_write: Series,
    pub proc: Option<ProcHistory>,
}

impl History {
    pub fn record(&mut self, s: &Snapshot) {
        self.cpu.push(s.cpu.total);
        self.cores.resize_with(s.cpu.cores.len(), Series::default);
        for (h, c) in self.cores.iter_mut().zip(&s.cpu.cores) {
            h.push(c.usage);
        }
        self.gpu.push(s.gpu.usage);
        self.mem.push(s.mem.used_pct());
        self.mem_bw.push((s.mem.read_bw.unwrap_or(0.0) + s.mem.write_bw.unwrap_or(0.0)) as f32);
        self.power.push(s.power.system.unwrap_or(0.0));
        self.disk_read.push(s.disks.iter().map(|d| d.read).sum::<f64>() as f32);
        self.disk_write.push(s.disks.iter().map(|d| d.write).sum::<f64>() as f32);
        for n in &s.nets {
            let h = self.nets.entry(n.name.clone()).or_default();
            h.rx.push(n.rx as f32);
            h.tx.push(n.tx as f32);
            h.rx_peak = h.rx_peak.max(n.rx);
            h.tx_peak = h.tx_peak.max(n.tx);
        }
        if let Some(h) = &mut self.proc
            && let Some(p) = s.procs.iter().find(|p| p.pid == h.pid && p.info.start == h.start)
        {
            h.cpu.push(p.cpu);
            h.gpu.push(p.gpu);
            h.mem.push(p.mem as f32);
            h.watts.push(p.watts.unwrap_or(0.0));
        }
    }

    /// Follow a process, starting from the short history every process has.
    pub fn follow(&mut self, s: &Snapshot, pid: i32) {
        let Some(p) = s.procs.iter().find(|p| p.pid == pid) else { return };
        if self.proc.as_ref().is_some_and(|h| h.pid == pid && h.start == p.info.start) {
            return;
        }
        let mut h = ProcHistory { pid, start: p.info.start, ..ProcHistory::default() };
        for v in &p.spark {
            h.cpu.push(*v as f32);
        }
        h.gpu.push(p.gpu);
        h.mem.push(p.mem as f32);
        h.watts.push(p.watts.unwrap_or(0.0));
        self.proc = Some(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_around() {
        let mut s = Series::default();
        assert_eq!((s.back(0).unwrap_or(0.0), s.back(0)), (0.0, None));
        for i in 0..CAP + 10 {
            s.push(i as f32);
        }
        assert_eq!(s.len(), CAP);
        assert_eq!(s.back(0).unwrap_or(0.0), (CAP + 9) as f32);
        assert_eq!(s.back(CAP - 1), Some(10.0));
        assert_eq!(s.back(CAP), None);
        assert_eq!(s.max(3), (CAP + 9) as f32);
        s.push(f32::NAN);
        assert_eq!(s.back(0).unwrap_or(0.0), 0.0);
    }
}
