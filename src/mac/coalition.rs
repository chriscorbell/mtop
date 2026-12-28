//! Resource use per coalition.
//!
//! The kernel groups each daemon or app with the helpers it started into a
//! "coalition" and adds up what they use. Unlike the numbers for a single
//! process, these can be read for other users' processes without root, and
//! they include Neural Engine energy.

use super::dl::Lib;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;

type ReadUsage = unsafe extern "C" fn(u64, *mut c_void, usize) -> i32;

const PROC_PIDCOALITIONINFO: i32 = 20;

#[repr(C)]
#[derive(Default)]
struct Ids {
    resource: u64,
    jetsam: u64,
    reserved: [u64; 3],
}

/// The leading fields of `struct coalition_resource_usage`. The kernel fills
/// in as much as it is given room for, so older ones leave the end at zero.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Raw {
    /// Started and exited.
    tasks: [u64; 2],
    time_nonempty: u64,
    cpu_time: u64,
    wakeups: [u64; 2],
    bytes_read: u64,
    bytes_written: u64,
    gpu_time: u64,
    cpu_billed: [u64; 2],
    energy: u64,
    writes: [u64; 8],
    energy_billed: [u64; 2],
    cpu_ptime: u64,
    qos_len: u64,
    qos: [u64; 7],
    instructions: u64,
    cycles: u64,
    fs_metadata_writes: u64,
    pm_writes: u64,
    p_instructions: u64,
    p_cycles: u64,
    conclave_mem: u64,
    ane_time: u64,
    ane_energy_nj: u64,
    phys_footprint: u64,
}

const _: () = assert!(size_of::<Raw>() == 41 * 8);

#[derive(Clone, Copy, Default)]
pub struct Usage {
    /// Processes started and exited so far.
    pub tasks: [u64; 2],
    /// Mach time units.
    pub cpu: u64,
    pub fast: u64,
    pub energy_nj: u64,
    pub ane_nj: u64,
    pub read: u64,
    pub written: u64,
    pub instructions: u64,
    pub cycles: u64,
    pub footprint: u64,
}

struct Seen {
    at: Instant,
    last: Usage,
    /// Readings in a row that found nothing new.
    idle: u32,
    ane: bool,
    round: u64,
}

pub struct Reading {
    pub now: Usage,
    /// What changed, per second. `footprint` is meaningless here.
    pub cpu: f64,
    pub watts: f32,
    pub ane_watts: f32,
    pub read: f64,
    pub written: f64,
    pub instructions: u64,
    pub cycles: u64,
    pub fast: u64,
    pub used: u64,
    /// Processes came or went, so some of this belongs to none of the current
    /// members.
    pub churn: bool,
}

pub struct Coalitions {
    read: Option<ReadUsage>,
    seen: HashMap<u64, Seen>,
    round: u64,
    _lib: Option<Lib>,
}

impl Coalitions {
    pub fn new() -> Coalitions {
        let lib = Lib::open(c"/usr/lib/libSystem.B.dylib");
        let read = lib.as_ref().and_then(|l| unsafe { l.sym(c"coalition_info_resource_usage") });
        Coalitions { read, seen: HashMap::new(), round: 0, _lib: lib }
    }

    /// The coalition a process belongs to. That never changes.
    pub fn of(pid: i32) -> Option<u64> {
        let mut ids = Ids::default();
        let size = size_of::<Ids>() as i32;
        let n = unsafe { libc::proc_pidinfo(pid, PROC_PIDCOALITIONINFO, 0, (&raw mut ids).cast(), size) };
        (n == size && ids.resource != 0).then_some(ids.resource)
    }

    pub fn begin(&mut self) {
        self.round += 1;
    }

    /// Forget coalitions nobody asked about this round.
    pub fn end(&mut self) {
        let round = self.round;
        self.seen.retain(|_, s| s.round == round);
    }

    /// Usage since the last reading. `needed` ones are read every time, unless
    /// they have been idle for a while. The rest take turns, which is enough to
    /// notice when one starts using the Neural Engine.
    pub fn sample(&mut self, id: u64, needed: bool, may_rest: bool) -> Option<Reading> {
        const IDLE: u32 = 6;
        let round = self.round;
        let turn = |n: u64| (round + id).is_multiple_of(n);
        if let Some(s) = self.seen.get_mut(&id) {
            s.round = round;
            let read = match (needed, s.ane) {
                (_, true) => true,
                (true, _) => !may_rest || s.idle < IDLE || turn(4),
                (false, _) => turn(8),
            };
            if !read {
                return Some(Reading::unchanged(s.last));
            }
        }
        let mut raw = Raw::default();
        if unsafe { self.read?(id, (&raw mut raw).cast(), size_of::<Raw>()) } != 0 {
            return None;
        }
        let at = Instant::now();
        let now = Usage {
            tasks: raw.tasks,
            cpu: raw.cpu_time,
            fast: raw.cpu_ptime,
            energy_nj: raw.energy,
            ane_nj: raw.ane_energy_nj,
            read: raw.bytes_read,
            written: raw.bytes_written,
            instructions: raw.instructions,
            cycles: raw.cycles,
            footprint: raw.phys_footprint,
        };
        let Some(s) = self.seen.get_mut(&id) else {
            self.seen.insert(id, Seen { at, last: now, idle: 0, ane: false, round });
            return Some(Reading::unchanged(now));
        };
        let dt = at.duration_since(s.at).as_secs_f64().max(0.001);
        let was = std::mem::replace(&mut s.last, now);
        s.at = at;
        let used = now.cpu.saturating_sub(was.cpu);
        s.idle = if used == 0 { s.idle + 1 } else { 0 };
        let ane = now.ane_nj.saturating_sub(was.ane_nj);
        s.ane = ane > 0;
        let per_sec = |a: u64, b: u64| a.saturating_sub(b) as f64 / dt;
        Some(Reading {
            now,
            cpu: used as f64 / dt,
            watts: (per_sec(now.energy_nj, was.energy_nj) / 1e9) as f32,
            ane_watts: (ane as f64 / dt / 1e9) as f32,
            read: per_sec(now.read, was.read),
            written: per_sec(now.written, was.written),
            instructions: now.instructions.saturating_sub(was.instructions),
            cycles: now.cycles.saturating_sub(was.cycles),
            fast: now.fast.saturating_sub(was.fast),
            used,
            churn: now.tasks != was.tasks,
        })
    }
}

impl Reading {
    fn unchanged(now: Usage) -> Reading {
        Reading {
            now,
            cpu: 0.0,
            watts: 0.0,
            ane_watts: 0.0,
            read: 0.0,
            written: 0.0,
            instructions: 0,
            cycles: 0,
            fast: 0,
            used: 0,
            churn: false,
        }
    }
}
