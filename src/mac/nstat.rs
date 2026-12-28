//! Per-process network traffic from NetworkStatistics, the private framework
//! behind `nettop`. It reports every TCP and UDP socket to a dispatch queue.

use super::cf::{self, CFRef, Cf};
use super::dl::Lib;
use crate::model::Conn;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

type ManagerCreate = unsafe extern "C" fn(CFRef, *const c_void, *const Block) -> CFRef;
type AddAll = unsafe extern "C" fn(CFRef, u64, u64) -> i32;
type SetBlock = unsafe extern "C" fn(CFRef, *const Block);
type QueryAll = unsafe extern "C" fn(CFRef, *const Block);
type QuerySource = unsafe extern "C" fn(CFRef);

unsafe extern "C" {
    static _NSConcreteStackBlock: c_void;
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *const c_void;
}

/// A C block capturing two plain words. The framework copies it off our stack;
/// nothing it captures needs retaining.
#[repr(C)]
struct Block {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: *const c_void,
    descriptor: *const Descriptor,
    shared: *const Shared,
    source: usize,
}

#[repr(C)]
struct Descriptor {
    reserved: usize,
    size: usize,
}

static DESCRIPTOR: Descriptor = Descriptor { reserved: 0, size: size_of::<Block>() };

impl Block {
    fn new(invoke: *const c_void, shared: *const Shared, source: usize) -> Block {
        Block {
            isa: &raw const _NSConcreteStackBlock,
            flags: 0,
            reserved: 0,
            invoke,
            descriptor: &DESCRIPTOR,
            shared,
            source,
        }
    }
}

#[derive(Default)]
struct Source {
    pid: i32,
    udp: bool,
    rx: u64,
    tx: u64,
    remote: Option<String>,
    state: String,
}

#[derive(Default)]
struct State {
    sources: HashMap<usize, Source>,
    /// Traffic of closed sockets, so a process's total never goes backward.
    closed: HashMap<i32, (u64, u64)>,
    /// Totals per process as of the last completed query.
    totals: HashMap<i32, (u64, u64)>,
    completed: Option<Instant>,
    in_flight: bool,
}

struct Shared {
    state: Mutex<State>,
    keys: Keys,
    set_counts: SetBlock,
    set_description: SetBlock,
    set_removed: SetBlock,
    query_description: QuerySource,
}

struct Keys {
    pid: Cf,
    rx: Cf,
    tx: Cf,
    remote: Cf,
    state: Cf,
    provider: Cf,
}

/// Bytes received and sent, by pid.
type Totals = HashMap<i32, (u64, u64)>;

pub struct NetStat {
    manager: CFRef,
    query: QueryAll,
    shared: Arc<Shared>,
    prev: Option<(Instant, Totals)>,
    rates: HashMap<i32, (f64, f64)>,
    _lib: Lib,
}

// The manager is only touched from the sampler thread and its own queue.
unsafe impl Send for NetStat {}

impl NetStat {
    pub fn open() -> Option<NetStat> {
        let lib =
            Lib::open(c"/System/Library/PrivateFrameworks/NetworkStatistics.framework/NetworkStatistics")?;
        unsafe {
            let create: ManagerCreate = lib.sym(c"NStatManagerCreate")?;
            let add_tcp: AddAll = lib.sym(c"NStatManagerAddAllTCPWithFilter")?;
            let add_udp: AddAll = lib.sym(c"NStatManagerAddAllUDPWithFilter")?;
            let query: QueryAll = lib.sym(c"NStatManagerQueryAllSources")?;
            let shared = Arc::new(Shared {
                state: Mutex::new(State::default()),
                keys: Keys {
                    pid: Cf::str("processID"),
                    rx: Cf::str("rxBytes"),
                    tx: Cf::str("txBytes"),
                    remote: Cf::str("remoteAddress"),
                    state: Cf::str("TCPState"),
                    provider: Cf::str("provider"),
                },
                set_counts: lib.sym(c"NStatSourceSetCountsBlock")?,
                set_description: lib.sym(c"NStatSourceSetDescriptionBlock")?,
                set_removed: lib.sym(c"NStatSourceSetRemovedBlock")?,
                query_description: lib.sym(c"NStatSourceQueryDescription")?,
            });
            let queue = dispatch_queue_create(c"mtop.netstat".as_ptr(), ptr::null());
            // The blocks point at `shared` for as long as the manager lives,
            // which is until exit, so leak one reference to it.
            let raw = Arc::into_raw(shared.clone());
            let added = Block::new(on_added as *const c_void, raw, 0);
            let manager = create(ptr::null(), queue, &added);
            if manager.is_null() {
                return None;
            }
            add_tcp(manager, 0, 0);
            add_udp(manager, 0, 0);
            Some(NetStat { manager, query, shared, prev: None, rates: HashMap::new(), _lib: lib })
        }
    }

    /// Ask for fresh counts. They arrive on the queue a moment later.
    pub fn request(&self) {
        let mut st = self.shared.state.lock().unwrap();
        if st.in_flight {
            return;
        }
        st.in_flight = true;
        drop(st);
        let done = Block::new(on_query_done as *const c_void, &*self.shared, 0);
        unsafe { (self.query)(self.manager, &done) };
    }

    /// Bytes per second received and sent, by process, over the last completed
    /// pair of queries.
    pub fn rates(&mut self) -> &HashMap<i32, (f64, f64)> {
        let st = self.shared.state.lock().unwrap();
        let Some(at) = st.completed else { return &self.rates };
        if self.prev.as_ref().is_none_or(|(t, _)| *t != at) {
            let now = st.totals.clone();
            drop(st);
            self.rates.clear();
            if let Some((t0, before)) = &self.prev {
                let dt = at.duration_since(*t0).as_secs_f64().max(0.05);
                for (pid, (rx, tx)) in &now {
                    // A socket we first saw just now may have been open for days.
                    let Some((rx0, tx0)) = before.get(pid) else { continue };
                    let r = (rx.saturating_sub(*rx0) as f64 / dt, tx.saturating_sub(*tx0) as f64 / dt);
                    if r.0 + r.1 > 0.0 {
                        self.rates.insert(*pid, r);
                    }
                }
            }
            self.prev = Some((at, now));
        }
        &self.rates
    }

    pub fn connections(&self) -> Vec<Conn> {
        let st = self.shared.state.lock().unwrap();
        st.sources
            .values()
            .filter_map(|s| {
                Some(Conn {
                    pid: s.pid,
                    proto: if s.udp { "UDP" } else { "TCP" },
                    remote: s.remote.clone()?,
                    state: s.state.clone(),
                    rx: s.rx,
                    tx: s.tx,
                })
            })
            .collect()
    }
}

unsafe extern "C" fn on_added(block: *const Block, source: CFRef, _: *const c_void) {
    let shared = &*(*block).shared;
    let id = source as usize;
    shared.state.lock().unwrap().sources.insert(id, Source::default());
    // Counts and descriptions share a handler: which keys each one carries
    // differs between macOS versions.
    let update = Block::new(on_update as *const c_void, shared, id);
    (shared.set_counts)(source, &update);
    (shared.set_description)(source, &update);
    (shared.set_removed)(source, &Block::new(on_removed as *const c_void, shared, id));
    (shared.query_description)(source);
}

unsafe extern "C" fn on_update(block: *const Block, info: CFRef) {
    let (shared, k) = (&*(*block).shared, &(*(*block).shared).keys);
    let mut st = shared.state.lock().unwrap();
    let Some(s) = st.sources.get_mut(&(*block).source) else { return };
    if let Some(pid) = cf::int(cf::get(info, &k.pid)) {
        if s.pid == 0 {
            s.udp = cf::string(cf::get(info, &k.provider)).is_some_and(|p| p.starts_with("UDP"));
        }
        s.pid = pid as i32;
    }
    let count = |key| cf::int(cf::get(info, key)).map(|v| v.max(0) as u64);
    s.rx = count(&k.rx).unwrap_or(s.rx);
    s.tx = count(&k.tx).unwrap_or(s.tx);
    if s.remote.is_none() {
        s.remote = cf::bytes(cf::get(info, &k.remote)).and_then(endpoint);
    }
    if !s.udp
        && let Some(state) = cf::string(cf::get(info, &k.state))
    {
        s.state = state;
    }
}

unsafe extern "C" fn on_removed(block: *const Block) {
    let mut st = (*(*block).shared).state.lock().unwrap();
    if let Some(s) = st.sources.remove(&(*block).source) {
        let c = st.closed.entry(s.pid).or_default();
        c.0 += s.rx;
        c.1 += s.tx;
    }
}

unsafe extern "C" fn on_query_done(block: *const Block) {
    let mut guard = (*(*block).shared).state.lock().unwrap();
    let st = &mut *guard;
    st.in_flight = false;
    st.completed = Some(Instant::now());
    // Forget processes that are gone once their last socket has been counted.
    if st.closed.len() > 4096 {
        st.closed.clear();
    }
    st.totals.clone_from(&st.closed);
    for s in st.sources.values() {
        let t = st.totals.entry(s.pid).or_default();
        t.0 += s.rx;
        t.1 += s.tx;
    }
}

/// `address:port` from a raw sockaddr; `None` for unconnected sockets.
fn endpoint(raw: &[u8]) -> Option<String> {
    if raw.len() < 16 {
        return None;
    }
    let port = u16::from_be_bytes([raw[2], raw[3]]);
    let ip = unsafe { super::socket_ip(raw.as_ptr().cast()) }?;
    if port == 0 || ip == "0.0.0.0" || ip == "::" {
        return None;
    }
    Some(if ip.contains(':') { format!("[{ip}]:{port}") } else { format!("{ip}:{port}") })
}
