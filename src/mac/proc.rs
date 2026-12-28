//! The process table.
//!
//! One `KERN_PROC_ALL` sysctl lists everything, then `proc_pid_rusage` fills
//! in usage. The kernel refuses that call for other users' processes unless we
//! are root, but it does tell what their coalitions use. Most daemons have one
//! to themselves. For the few that share, `/bin/ps`, which is setuid root, says
//! how to divide it. That's slow, so it runs now and then on its own thread.

use super::coalition::Coalitions;
use super::sysctl;
use crate::model::{Proc, ProcInfo, ProcState, SPARK};
use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buf: *mut c_void) -> i32;
    fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
}

/// `struct rusage_info_v6`. v4 is a prefix of it, which is what older kernels
/// fill in.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rusage {
    uuid: [u8; 16],
    user_time: u64,
    system_time: u64,
    pkg_idle_wkups: u64,
    interrupt_wkups: u64,
    pageins: u64,
    wired_size: u64,
    resident_size: u64,
    phys_footprint: u64,
    start_abstime: u64,
    exit_abstime: u64,
    child: [u64; 6],
    disk_read: u64,
    disk_written: u64,
    qos_time: [u64; 7],
    billed_system_time: u64,
    serviced_system_time: u64,
    logical_writes: u64,
    max_phys_footprint: u64,
    instructions: u64,
    cycles: u64,
    billed_energy: u64,
    serviced_energy: u64,
    interval_max_phys_footprint: u64,
    runnable_time: u64,
    // v5
    flags: u64,
    // v6
    user_ptime: u64,
    system_ptime: u64,
    pinstructions: u64,
    pcycles: u64,
    energy_nj: u64,
    penergy_nj: u64,
    secure_time: [u64; 2],
    neural_footprint: u64,
    max_neural_footprint: u64,
    interval_max_neural_footprint: u64,
    conclave_footprint: u64,
    page_wait_time: u64,
    page_cache_hits: u64,
    reserved: [u64; 6],
}

const _: () = assert!(size_of::<Rusage>() == 464);

/// Field offsets in `struct kinfo_proc`, which `libc` doesn't define.
mod kinfo {
    pub const SIZE: usize = 648;
    pub const START_SEC: usize = 0;
    pub const START_USEC: usize = 8;
    pub const FLAG: usize = 32;
    pub const STAT: usize = 36;
    pub const PID: usize = 40;
    pub const NICE: usize = 242;
    pub const COMM: usize = 243;
    pub const UID: usize = 420;
    pub const PPID: usize = 560;
}

const P_TRANSLATED: u32 = 0x20000;
/// Seconds a sleeping process may go without another look. That only happens at
/// fast refresh rates: from twice this on, everything is read every time.
const NAP: f64 = 0.5;
/// Idle readings in a row before a process counts as sleeping.
const ASLEEP: u8 = 5;
const PS_INTERVAL: Duration = Duration::from_secs(10);

struct Tracked {
    info: Arc<ProcInfo>,
    comm: [u8; 16],
    start: u64,
    prev: Option<Usage>,
    /// When `prev` was read.
    at: Instant,
    /// How many readings in a row found that it had done nothing.
    idle: u8,
    /// Its coalition has members we can't see into. What those use is worked
    /// out from what's left, so this one has to be current.
    shared: bool,
    spark: [u8; SPARK],
    /// What `ps` says about it, if that was needed.
    ps: Option<PsUsage>,
    /// The kernel has refused to tell us about it.
    denied: bool,
    coalition: Option<u64>,
    threads: u32,
    seen: u64,
}

#[derive(Clone, Copy, Default)]
struct Usage {
    cpu: u64,
    fast: u64,
    energy: u64,
    read: u64,
    written: u64,
    instructions: u64,
    cycles: u64,
    footprint: u64,
    footprint_peak: u64,
    resident: u64,
    neural: u64,
}

#[derive(Clone, Copy)]
struct PsUsage {
    at: Instant,
    cpu_time: f64,
    cpu: f32,
    rss: u64,
}

pub struct ProcReader {
    raw: Vec<u8>,
    known: HashMap<i32, Tracked>,
    users: HashMap<u32, String>,
    args_buf: Vec<u8>,
    generation: u64,
    ns_per_tick: f64,
    flavor: i32,
    ps: PsThread,
    coalitions: Coalitions,
    /// Scratch space: (coalition, index into the process list).
    members: Vec<(u64, usize)>,
}

/// What the unreadable members of a coalition use together.
struct Hidden {
    cpu: f32,
    mem: u64,
    watts: f32,
    read: f64,
    written: f64,
}

/// What a process has used so far, or `None` if we may not know.
fn usage(pid: i32, flavor: i32) -> Option<Usage> {
    let mut ru = Rusage::default();
    if unsafe { proc_pid_rusage(pid, flavor, (&raw mut ru).cast()) } != 0 {
        return None;
    }
    Some(Usage {
        cpu: ru.user_time + ru.system_time,
        fast: ru.user_ptime + ru.system_ptime,
        energy: if flavor == 6 { ru.energy_nj } else { ru.billed_energy },
        read: ru.disk_read,
        written: ru.disk_written,
        instructions: ru.instructions,
        cycles: ru.cycles,
        footprint: ru.phys_footprint,
        footprint_peak: ru.max_phys_footprint,
        resident: ru.resident_size,
        neural: ru.neural_footprint,
    })
}

/// A ratio of two counters over the last interval if that saw real work, and
/// otherwise since they started.
fn ratio(recent: (u64, u64), total: (u64, u64)) -> Option<f32> {
    let (n, d) = if recent.1 > 1_000_000 { recent } else { total };
    (d > 0).then_some(n as f32 / d as f32)
}

/// What other collectors contribute to the table.
pub struct Extra<'a> {
    pub gpu: &'a HashMap<i32, f32>,
    pub net: Option<&'a HashMap<i32, (f64, f64)>>,
}

impl ProcReader {
    pub fn new() -> ProcReader {
        let mut tb = [1u32, 1];
        unsafe { mach_timebase_info(&mut tb) };
        let mut probe = Rusage::default();
        let v6 = unsafe { proc_pid_rusage(libc::getpid(), 6, (&raw mut probe).cast()) } == 0;
        ProcReader {
            raw: Vec::new(),
            known: HashMap::new(),
            users: HashMap::new(),
            args_buf: Vec::new(),
            generation: 0,
            ns_per_tick: tb[0] as f64 / tb[1] as f64,
            flavor: if v6 { 6 } else { 4 },
            ps: PsThread::start(),
            coalitions: Coalitions::new(),
            members: Vec::new(),
        }
    }

    /// Every process, and the power the Neural Engine draws if that's known.
    pub fn sample(&mut self, dt: f64, extra: &Extra) -> (Vec<Proc>, Option<f32>) {
        self.generation += 1;
        self.ps.collect(&mut self.known);

        let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL, 0];
        let mut raw = std::mem::take(&mut self.raw);
        if !sysctl::read_mib(&mib, &mut raw) {
            self.raw = raw;
            return (Vec::new(), None);
        }
        // Taken here because other collectors run first, and take longer some
        // times than others.
        let now = Instant::now();
        let turns = (NAP / dt).round().max(1.0) as u64;
        let list = raw.as_chunks::<{ kinfo::SIZE }>().0;
        let mut out: Vec<Proc> = list.iter().map(|k| self.one(k, now, turns, extra)).collect();
        self.raw = raw;
        let generation = self.generation;
        self.known.retain(|_, t| t.seen == generation);
        let ane = self.account(&mut out);
        for p in &mut out {
            if let Some(t) = self.known.get_mut(&p.pid) {
                t.spark.rotate_left(1);
                // Ceil so that any activity at all shows up as a dot.
                t.spark[SPARK - 1] = p.cpu.ceil().clamp(0.0, 100.0) as u8;
                p.spark = t.spark;
            }
        }
        (out, ane)
    }

    /// Fill in what the kernel only tells about whole coalitions: the use of
    /// processes that aren't ours, and Neural Engine power. Returns the total
    /// of the latter.
    fn account(&mut self, procs: &mut [Proc]) -> Option<f32> {
        let mut members = std::mem::take(&mut self.members);
        members.clear();
        for (i, p) in procs.iter().enumerate() {
            if let Some(id) = self.known.get(&p.pid).and_then(|t| t.coalition) {
                members.push((id, i));
            }
        }
        members.sort_unstable();

        let mut ask_ps = Vec::new();
        let (mut ane, mut any) = (0.0, false);
        self.coalitions.begin();
        for group in members.chunk_by(|a, b| a.0 == b.0) {
            let hidden: Vec<usize> = group.iter().map(|g| g.1).filter(|i| procs[*i].limited).collect();
            let neural = group.iter().any(|g| procs[g.1].neural > 0);
            // Subtracting visible members needs both sides from the same moment.
            let may_rest = hidden.len() == group.len();
            let needed = !hidden.is_empty() || neural;
            let Some(r) = self.coalitions.sample(group[0].0, needed, may_rest) else {
                ask_ps.extend(hidden.iter().map(|i| procs[*i].pid));
                continue;
            };
            any = true;
            if !hidden.is_empty() {
                let visible = group.iter().map(|g| g.1).filter(|i| !procs[*i].limited);
                for p in visible.clone().map(|i| &procs[i]) {
                    if let Some(t) = self.known.get_mut(&p.pid) {
                        t.shared = true;
                    }
                }
                let (mut cpu, mut mem, mut watts, mut disk) = (0.0, 0, 0.0, (0.0, 0.0));
                for p in visible.map(|i| &procs[i]) {
                    cpu += p.cpu;
                    mem += p.mem;
                    watts += p.watts.unwrap_or(0.0);
                    disk = (disk.0 + p.disk_read, disk.1 + p.disk_write);
                }
                let mut rest = Hidden {
                    cpu: ((r.cpu * self.ns_per_tick / 1e9 * 100.0) as f32 - cpu).max(0.0),
                    mem: r.now.footprint.saturating_sub(mem),
                    watts: (r.watts - watts).max(0.0),
                    read: (r.read - disk.0).max(0.0),
                    written: (r.written - disk.1).max(0.0),
                };
                if r.churn && !may_rest {
                    // Something exited since the last look, and what it used
                    // must not land on the members we can't see into.
                    let before = |i: &usize| self.known.get(&procs[*i].pid).map_or(0, |t| t.spark[SPARK - 1]);
                    let limit: f32 = hidden.iter().map(|i| before(i) as f32).sum();
                    if rest.cpu > limit {
                        rest.watts *= limit / rest.cpu;
                        rest.cpu = limit;
                    }
                }
                if hidden.len() > 1 {
                    ask_ps.extend(hidden.iter().map(|i| procs[*i].pid).filter(|pid| *pid != 0));
                }
                self.divide(procs, &hidden, &rest);
                if let ([i], true) = (&hidden[..], may_rest) {
                    // All of it belongs to one process.
                    let p = &mut procs[*i];
                    p.cpu_time = r.now.cpu as f64 * self.ns_per_tick / 1e9;
                    p.energy_j = r.now.energy_nj as f64 / 1e9;
                    p.disk_read_total = r.now.read;
                    p.disk_write_total = r.now.written;
                    p.ipc = ratio((r.instructions, r.cycles), (r.now.instructions, r.now.cycles));
                    p.fast_core_pct = ratio((r.fast, r.used), (r.now.fast, r.now.cpu)).map(|f| f * 100.0);
                }
            }
            if r.ane_watts > 0.0 {
                ane += r.ane_watts;
                // Whoever has a model loaded, or else whoever is busiest.
                let user = group.iter().map(|g| g.1).max_by(|a, b| {
                    let key = |i: usize| (procs[i].neural, procs[i].cpu);
                    key(*a).partial_cmp(&key(*b)).unwrap_or(std::cmp::Ordering::Equal)
                });
                // Unless that may have been a process that's gone by now.
                if let Some(i) = user.filter(|i| procs[*i].neural > 0 || !r.churn) {
                    procs[i].ane_watts = r.ane_watts;
                }
            }
        }
        self.coalitions.end();
        self.members = members;
        self.ps.request(ask_ps);
        any.then_some(ane)
    }

    /// Split what a coalition used between the members we can't see into, in
    /// proportion to what `ps` last said about them.
    fn divide(&self, procs: &mut [Proc], hidden: &[usize], total: &Hidden) {
        let ps = |i: usize| self.known.get(&procs[i].pid).and_then(|t| t.ps);
        let mut parts: Vec<(f32, f32)> =
            hidden.iter().map(|i| ps(*i).map_or((0.0, 0.0), |p| (p.cpu, p.rss as f32))).collect();
        if hidden.len() == 1 {
            parts[0] = (1.0, 1.0);
        }
        // `ps` doesn't list the kernel, so it gets what the others leave.
        if let Some(k) = hidden.iter().position(|i| procs[*i].pid == 0) {
            let (cpu, mem) = parts.iter().fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
            parts[k] = ((total.cpu - cpu).max(0.0), (total.mem as f32 - mem).max(0.0));
        }
        let sum = parts.iter().fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
        let first = hidden.iter().copied().min_by_key(|i| procs[*i].pid);
        for (i, part) in hidden.iter().zip(parts) {
            // With nothing to go by, it's most likely the one that came first.
            let share = |part: f32, sum: f32| {
                if sum > 0.0 { part / sum } else { (Some(*i) == first) as u8 as f32 }
            };
            let (cpu, mem) = (share(part.0, sum.0), share(part.1, sum.1));
            let p = &mut procs[*i];
            p.cpu = total.cpu * cpu;
            p.watts = Some(total.watts * cpu);
            p.mem = (total.mem as f64 * mem as f64) as u64;
            p.disk_read = total.read * cpu as f64;
            p.disk_write = total.written * cpu as f64;
            p.estimated = hidden.len() > 1;
        }
    }

    fn one(&mut self, k: &[u8], at: Instant, turns: u64, extra: &Extra) -> Proc {
        let u32_at = |o: usize| u32::from_le_bytes(k[o..o + 4].try_into().unwrap());
        let sec = u64::from_le_bytes(k[kinfo::START_SEC..kinfo::START_SEC + 8].try_into().unwrap());
        let start = sec * 1_000_000 + u32_at(kinfo::START_USEC) as u64;
        let pid = u32_at(kinfo::PID) as i32;
        let uid = u32_at(kinfo::UID);
        let comm: [u8; 16] = k[kinfo::COMM..kinfo::COMM + 16].try_into().unwrap();

        // A changed name under the same pid and start time means it called exec.
        let stale = self.known.get(&pid).is_none_or(|t| t.start != start || t.comm != comm);
        if stale {
            let info = self.look_up(pid, uid, start, &comm, u32_at(kinfo::FLAG) & P_TRANSLATED != 0);
            let coalition = Coalitions::of(pid);
            let old = self.known.remove(&pid).filter(|t| t.start == start);
            let (prev, was_at, spark, ps) =
                old.map_or((None, at, [0; SPARK], None), |t| (t.prev, t.at, t.spark, t.ps));
            let new = Tracked {
                info,
                comm,
                start,
                prev,
                at: was_at,
                idle: 0,
                shared: false,
                spark,
                ps,
                denied: false,
                coalition,
                threads: 0,
                seen: 0,
            };
            self.known.insert(pid, new);
        }
        let t = self.known.get_mut(&pid).expect("just inserted");
        t.seen = self.generation;

        let mut p = Proc {
            pid,
            ppid: u32_at(kinfo::PPID) as i32,
            info: t.info.clone(),
            nice: k[kinfo::NICE] as i8,
            state: match k[kinfo::STAT] {
                4 => ProcState::Stopped,
                5 => ProcState::Zombie,
                _ => ProcState::Sleeping,
            },
            gpu: extra.gpu.get(&pid).copied().unwrap_or(0.0),
            ..Proc::default()
        };
        if let Some((rx, tx)) = extra.net.and_then(|n| n.get(&pid)) {
            (p.net_rx, p.net_tx) = (*rx, *tx);
        }

        // Most of the cost is here, and most processes are asleep. Taking turns
        // keeps the cost of each reading even.
        let napping = t.idle >= ASLEEP && !t.shared && !(self.generation + pid as u64).is_multiple_of(turns);
        let v6 = self.flavor == 6;
        let now = match () {
            _ if napping => t.prev,
            _ if t.denied => None,
            _ => usage(pid, self.flavor),
        };
        if let Some(now) = now {
            let was = t.prev.replace(now).unwrap_or(now);
            let dt = at.duration_since(t.at).as_secs_f64().max(0.001);
            if !napping {
                t.at = at;
                t.idle = if now.cpu == was.cpu { t.idle.saturating_add(1) } else { 0 };
            }
            let per_sec = |a: u64, b: u64| a.saturating_sub(b) as f64 / dt;
            p.cpu = (per_sec(now.cpu, was.cpu) * self.ns_per_tick / 1e9 * 100.0) as f32;
            p.cpu_time = now.cpu as f64 * self.ns_per_tick / 1e9;
            p.mem = now.footprint;
            p.mem_peak = now.footprint_peak;
            p.rss = now.resident;
            p.neural = now.neural;
            p.watts = Some((per_sec(now.energy, was.energy) / 1e9) as f32);
            p.energy_j = now.energy as f64 / 1e9;
            p.disk_read = per_sec(now.read, was.read);
            p.disk_write = per_sec(now.written, was.written);
            p.disk_read_total = now.read;
            p.disk_write_total = now.written;
            let since = |a: u64, b: u64| a.saturating_sub(b);
            p.ipc = ratio(
                (since(now.instructions, was.instructions), since(now.cycles, was.cycles)),
                (now.instructions, now.cycles),
            );
            if v6 {
                let fast = ratio((since(now.fast, was.fast), since(now.cpu, was.cpu)), (now.fast, now.cpu));
                p.fast_core_pct = fast.map(|r| (r * 100.0).min(100.0));
            }
            // Most processes are asleep; look at their threads only now and then.
            let slept = napping || now.cpu == was.cpu && !(self.generation + pid as u64).is_multiple_of(8);
            if t.threads == 0 || !slept {
                let mut ti: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
                let n = size_of::<libc::proc_taskinfo>() as i32;
                if unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, (&raw mut ti).cast(), n) } == n
                {
                    t.threads = ti.pti_threadnum as u32;
                    if ti.pti_numrunning > 0 && p.state == ProcState::Sleeping {
                        p.state = ProcState::Running;
                    }
                }
            }
            p.threads = t.threads;
        } else if p.state != ProcState::Zombie {
            p.limited = true;
            t.denied = true;
            if let Some(ps) = t.ps {
                p.cpu = ps.cpu;
                p.cpu_time = ps.cpu_time;
                p.mem = ps.rss;
                p.rss = ps.rss;
            }
        }

        p
    }

    fn look_up(
        &mut self,
        pid: i32,
        uid: u32,
        start: u64,
        comm: &[u8; 16],
        translated: bool,
    ) -> Arc<ProcInfo> {
        let comm = text(comm);
        let mut buf = [0u8; 4096];
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        let path = String::from_utf8_lossy(&buf[..n.max(0) as usize]).into_owned();
        let base = path.rsplit('/').next().unwrap_or("");
        // Some executables are named after their version number, like
        // ".../versions/1.2.3"; what the process calls itself is better then.
        let versionish = base.starts_with(|c: char| c.is_ascii_digit()) && !comm.is_empty();
        let name = match () {
            _ if pid == 0 => "kernel_task".into(),
            _ if base.is_empty() || versionish => comm,
            _ => base.to_string(),
        };
        let user = self.users.entry(uid).or_insert_with(|| user_name(uid)).clone();
        let args = self.command_line(pid);
        Arc::new(ProcInfo { name, path, args, user, uid, start, translated })
    }

    /// Arguments joined with spaces, without the environment that follows them.
    fn command_line(&mut self, pid: i32) -> String {
        const KERN_PROCARGS2: i32 = 49;
        let mut mib = [libc::CTL_KERN, KERN_PROCARGS2, pid];
        // The kernel wants room for the largest possible argument area.
        self.args_buf.reserve(1 << 20);
        let mut len = self.args_buf.capacity();
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                self.args_buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 {
            return String::new();
        }
        let raw = unsafe { std::slice::from_raw_parts(self.args_buf.as_ptr(), len) };
        parse_args(raw).unwrap_or_default()
    }
}

/// `argc`, the executable path, padding, then `argc` strings.
fn parse_args(raw: &[u8]) -> Option<String> {
    let argc = i32::from_le_bytes(raw.get(..4)?.try_into().ok()?).max(0) as usize;
    let rest = &raw[4..];
    let path_end = rest.iter().position(|b| *b == 0)?;
    let rest = &rest[path_end..];
    let rest = &rest[rest.iter().position(|b| *b != 0)?..];
    let args: Vec<_> = rest.split(|b| *b == 0).take(argc).map(String::from_utf8_lossy).collect();
    Some(args.join(" ").trim_end().to_string())
}

fn text(raw: &[u8]) -> String {
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

fn user_name(uid: u32) -> String {
    let mut buf = [0u8; 4096];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    unsafe {
        let r = libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr().cast(), buf.len(), &mut found);
        if r != 0 || found.is_null() {
            return uid.to_string();
        }
        CStr::from_ptr(pw.pw_name).to_string_lossy().into_owned()
    }
}

struct PsRow {
    pid: i32,
    cpu_time: f64,
    rss: u64,
}

struct PsThread {
    ask: Sender<Vec<i32>>,
    answer: Receiver<(Instant, Vec<PsRow>)>,
    last: Option<Instant>,
    /// Usage needs two answers to compare.
    answers: u32,
}

impl PsThread {
    fn start() -> PsThread {
        let (ask, asked) = channel::<Vec<i32>>();
        let (reply, answer) = channel();
        std::thread::Builder::new()
            .name("ps".into())
            .spawn(move || {
                while let Ok(pids) = asked.recv() {
                    let rows = run_ps(&pids).unwrap_or_default();
                    if reply.send((Instant::now(), rows)).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn ps thread");
        PsThread { ask, answer, last: None, answers: 0 }
    }

    fn request(&mut self, pids: Vec<i32>) {
        let every = if self.answers < 2 { PS_INTERVAL / 12 } else { PS_INTERVAL };
        if pids.is_empty() || self.last.is_some_and(|t| t.elapsed() < every) {
            return;
        }
        self.last = Some(Instant::now());
        let _ = self.ask.send(pids);
    }

    fn collect(&mut self, known: &mut HashMap<i32, Tracked>) {
        while let Ok((at, rows)) = self.answer.try_recv() {
            self.answers = self.answers.saturating_add(1);
            for r in rows {
                let Some(t) = known.get_mut(&r.pid) else { continue };
                let cpu = t.ps.map_or(0.0, |p| {
                    let dt = at.duration_since(p.at).as_secs_f64().max(0.1);
                    ((r.cpu_time - p.cpu_time).max(0.0) / dt * 100.0) as f32
                });
                t.ps = Some(PsUsage { at, cpu_time: r.cpu_time, cpu, rss: r.rss });
            }
        }
    }
}

fn run_ps(pids: &[i32]) -> Option<Vec<PsRow>> {
    let list = pids.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
    let out = Command::new("/bin/ps")
        .args(["-o", "pid=,time=,rss=", "-p", &list])
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).lines().filter_map(parse_ps_row).collect())
}

fn parse_ps_row(line: &str) -> Option<PsRow> {
    let mut f = line.split_ascii_whitespace();
    let pid = f.next()?.parse().ok()?;
    let cpu_time = parse_ps_time(f.next()?)?;
    let rss = f.next()?.parse::<u64>().ok()? * 1024;
    Some(PsRow { pid, cpu_time, rss })
}

/// `MM:SS.cc`, `HH:MM:SS` or `DD-HH:MM:SS`.
fn parse_ps_time(s: &str) -> Option<f64> {
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().ok()?, r),
        None => (0.0, s),
    };
    let secs = rest.split(':').try_fold(0.0, |acc, part| Some(acc * 60.0 + part.parse::<f64>().ok()?))?;
    Some(days * 86400.0 + secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps_times() {
        assert_eq!(parse_ps_time("6:53.69"), Some(413.69));
        assert_eq!(parse_ps_time("120:00.50"), Some(7200.5));
        assert_eq!(parse_ps_time("1-02:03:04"), Some(93784.0));
        assert_eq!(parse_ps_time("x"), None);
        let r = parse_ps_row(" 98065   0:00.07    512").unwrap();
        assert_eq!((r.pid, r.rss), (98065, 512 * 1024));
    }

    #[test]
    fn procargs() {
        let mut raw = 2i32.to_le_bytes().to_vec();
        raw.extend(b"/bin/sh\0\0\0\0sh\0-c\0HOME=/x\0");
        assert_eq!(parse_args(&raw).as_deref(), Some("sh -c"));
        assert_eq!(parse_args(&[1, 0]), None);
    }
}
