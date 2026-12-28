//! The System Management Controller: temperatures, fans and total power.

use super::iokit::{Conn, Entry};
use crate::model::{Fan, Thermal};
use std::time::{Duration, Instant};

/// `SMCParamStruct` as the AppleSMC driver lays it out.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Param {
    key: u32,
    version: [u8; 6],
    _pad0: [u8; 2],
    limits: [u32; 4],
    size: u32,
    ty: u32,
    attr: u8,
    _pad1: [u8; 3],
    result: u8,
    status: u8,
    command: u8,
    _pad2: u8,
    index: u32,
    bytes: [u8; 32],
}

const _: () = assert!(size_of::<Param>() == 80);

const HANDLE_EVENT: u32 = 2;
const READ_BYTES: u8 = 5;
const KEY_FROM_INDEX: u8 = 8;
const KEY_INFO: u8 = 9;

const FLT: u32 = u32::from_be_bytes(*b"flt ");
const UI8: u32 = u32::from_be_bytes(*b"ui8 ");
const UI32: u32 = u32::from_be_bytes(*b"ui32");

/// Every read is a 100 µs round trip and a big chip has over a hundred
/// sensors, so use an even spread of them.
const MAX_SENSORS: usize = 12;
/// How long it takes to get around to every sensor. Reading a few at a time
/// spreads the cost out.
const CYCLE: Duration = Duration::from_secs(3);

/// A key whose type has been looked up, so reading it is a single call.
#[derive(Clone, Copy)]
struct Key {
    key: u32,
    size: u32,
    ty: u32,
}

/// Sensors of one kind with their latest values.
#[derive(Default)]
struct Sensors {
    keys: Vec<Key>,
    values: Vec<f32>,
    next: usize,
}

impl Sensors {
    /// Average and hottest.
    fn summary(&self) -> (Option<f32>, Option<f32>) {
        let good = || self.values.iter().copied().filter(|t| is_temp(*t));
        let n = good().count();
        let max = good().fold(f32::MIN, f32::max);
        if n == 0 { (None, None) } else { (Some(good().sum::<f32>() / n as f32), Some(max)) }
    }
}

pub struct Smc {
    conn: Conn,
    cpu_temps: Sensors,
    gpu_temps: Sensors,
    ssd_temps: Sensors,
    /// The key for the current speed, then the lowest and highest speed.
    fans: Vec<(Key, f32, f32)>,
    fans_at: Option<Instant>,
    read_at: Instant,
    system_power: Option<Key>,
    adapter_power: Option<Key>,
}

impl Smc {
    pub fn open() -> Option<Smc> {
        let service = Entry::services(c"AppleSMC")
            .and_then(|mut it| it.find(|e| e.name() == "AppleSMCKeysEndpoint"))
            .or_else(|| Entry::service(c"AppleSMC"))?;
        let mut smc = Smc {
            conn: Conn::open(&service)?,
            cpu_temps: Sensors::default(),
            gpu_temps: Sensors::default(),
            ssd_temps: Sensors::default(),
            fans: Vec::new(),
            fans_at: None,
            read_at: Instant::now(),
            system_power: None,
            adapter_power: None,
        };
        let count = smc.info(*b"#KEY").and_then(|k| smc.read(k)).unwrap_or(0.0) as u32;
        // Tp and Te are the fast and slow CPU clusters, Tg the GPU, TH the SSD.
        let mut cpu = smc.keys_with_prefix(*b"Tp", count);
        cpu.extend(smc.keys_with_prefix(*b"Te", count));
        smc.cpu_temps = smc.plausible(cpu);
        smc.gpu_temps = smc.plausible(smc.keys_with_prefix(*b"Tg", count));
        smc.ssd_temps = smc.plausible(smc.keys_with_prefix(*b"TH", count));

        let fans = smc.info(*b"FNum").and_then(|k| smc.read(k)).unwrap_or(0.0) as u8;
        for i in 0..fans.min(10) {
            let n = b'0' + i;
            let fixed = |smc: &Smc, k: [u8; 4]| smc.info(k).and_then(|k| smc.read(k)).unwrap_or(0.0);
            if let Some(actual) = smc.info([b'F', n, b'A', b'c']) {
                let (lo, hi) = (fixed(&smc, [b'F', n, b'M', b'n']), fixed(&smc, [b'F', n, b'M', b'x']));
                smc.fans.push((actual, lo, hi));
            }
        }
        smc.system_power = smc.info(*b"PSTR").filter(|k| k.ty == FLT);
        smc.adapter_power = smc.info(*b"PDTR").filter(|k| k.ty == FLT);
        Some(smc)
    }

    pub fn has_cpu_temps(&self) -> bool {
        !self.cpu_temps.keys.is_empty()
    }

    /// Watts drawn by the whole machine, and watts coming from the charger.
    pub fn power(&self) -> (Option<f32>, Option<f32>) {
        let read = |k: Option<Key>| k.and_then(|k| self.read(k)).filter(|w| (0.0..2000.0).contains(w));
        (read(self.system_power), read(self.adapter_power))
    }

    pub fn thermal(&mut self, out: &mut Thermal) {
        let share = self.read_at.elapsed().as_secs_f32() / CYCLE.as_secs_f32();
        self.read_at = Instant::now();
        for group in [&mut self.cpu_temps, &mut self.gpu_temps, &mut self.ssd_temps] {
            let n = group.keys.len();
            for _ in 0..((n as f32 * share).ceil() as usize).min(n) {
                let i = group.next;
                group.next = (i + 1) % n;
                group.values[i] = read(&self.conn, group.keys[i]).unwrap_or(0.0);
            }
        }
        (out.cpu, out.cpu_max) = self.cpu_temps.summary();
        (out.gpu, out.gpu_max) = self.gpu_temps.summary();
        out.ssd = self.ssd_temps.summary().1;
        if self.fans_at.is_none_or(|t| t.elapsed() >= CYCLE) {
            self.fans_at = Some(Instant::now());
            let speed = |(key, min, max): &(Key, f32, f32)| Fan {
                rpm: self.read(*key).unwrap_or(0.0).max(0.0),
                min: *min,
                max: *max,
            };
            out.fans = self.fans.iter().map(speed).collect();
        }
    }

    /// Leaves out sensors that aren't connected to anything.
    fn plausible(&self, keys: Vec<Key>) -> Sensors {
        let live: Vec<(Key, f32)> = keys
            .into_iter()
            .filter(|k| k.ty == FLT)
            .filter_map(|k| Some((k, self.read(k).filter(|t| is_temp(*t))?)))
            .collect();
        let step = live.len().div_ceil(MAX_SENSORS).max(1);
        let (keys, values) = live.into_iter().step_by(step).unzip();
        Sensors { keys, values, next: 0 }
    }

    fn info(&self, name: [u8; 4]) -> Option<Key> {
        let key = u32::from_be_bytes(name);
        let out = call(&self.conn, &Param { key, command: KEY_INFO, ..Param::default() })?;
        Some(Key { key, size: out.size, ty: out.ty })
    }

    fn read(&self, k: Key) -> Option<f32> {
        read(&self.conn, k)
    }

    fn key_at(&self, index: u32) -> Option<u32> {
        Some(call(&self.conn, &Param { index, command: KEY_FROM_INDEX, ..Param::default() })?.key)
    }

    /// The SMC lists its few thousand keys in sorted order, so binary-search
    /// for the prefix instead of walking them all.
    fn keys_with_prefix(&self, prefix: [u8; 2], count: u32) -> Vec<Key> {
        let start = u32::from_be_bytes([prefix[0], prefix[1], 0, 0]);
        let (mut lo, mut hi) = (0, count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.key_at(mid) {
                Some(k) if k < start => lo = mid + 1,
                Some(_) => hi = mid,
                None => return Vec::new(),
            }
        }
        (lo..count)
            .map_while(|i| self.key_at(i).filter(|k| k >> 16 == start >> 16))
            .filter_map(|k| self.info(k.to_be_bytes()))
            .collect()
    }
}

fn call(conn: &Conn, input: &Param) -> Option<Param> {
    let mut out = Param::default();
    (conn.call(HANDLE_EVENT, input, &mut out) && out.result == 0).then_some(out)
}

fn read(conn: &Conn, k: Key) -> Option<f32> {
    let input = Param { key: k.key, size: k.size, ty: k.ty, command: READ_BYTES, ..Param::default() };
    let b = call(conn, &input)?.bytes;
    match k.ty {
        FLT => Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        UI8 => Some(b[0] as f32),
        // Integers are big-endian, floats are not.
        UI32 => Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f32),
        _ => None,
    }
}

fn is_temp(t: f32) -> bool {
    (5.0..130.0).contains(&t)
}
