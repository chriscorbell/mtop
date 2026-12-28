//! Memory, swap and pressure.

use super::sysctl;
use crate::model::{Mem, Pressure};

unsafe extern "C" {
    fn mach_host_self() -> u32;
    fn host_statistics64(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
}

const VM_INFO64: i32 = 4;

/// The leading fields of `vm_statistics64`. The kernel only fills in as much
/// as `count` allows, so newer trailing fields don't matter.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VmStat {
    free: u32,
    active: u32,
    inactive: u32,
    wired: u32,
    zero_fill: u64,
    reactivations: u64,
    pageins: u64,
    pageouts: u64,
    faults: u64,
    cow_faults: u64,
    lookups: u64,
    hits: u64,
    purges: u64,
    purgeable: u32,
    speculative: u32,
    decompressions: u64,
    compressions: u64,
    swapins: u64,
    swapouts: u64,
    compressor: u32,
    throttled: u32,
    external: u32,
    internal: u32,
    uncompressed_in_compressor: u64,
}

const _: () = assert!(size_of::<VmStat>() == 152);

pub struct Memory {
    host: u32,
    page: u64,
    total: u64,
    swap_pages: Option<(u64, u64)>,
}

impl Memory {
    pub fn new(total: u64) -> Memory {
        let page = sysctl::int("hw.pagesize").unwrap_or(16384);
        Memory { host: unsafe { mach_host_self() }, page, total, swap_pages: None }
    }

    pub fn sample(&mut self, dt: f64) -> Mem {
        let mut vm = VmStat::default();
        let mut count = (size_of::<VmStat>() / 4) as u32;
        unsafe { host_statistics64(self.host, VM_INFO64, (&raw mut vm).cast(), &mut count) };
        let bytes = |pages: u32| pages as u64 * self.page;

        let app = bytes(vm.internal.saturating_sub(vm.purgeable));
        let wired = bytes(vm.wired);
        let compressed = bytes(vm.compressor);
        let cached = bytes(vm.external + vm.purgeable);
        let used = (app + wired + compressed).min(self.total);

        let prev = self.swap_pages.replace((vm.swapins, vm.swapouts));
        let rate = |now: u64, was: u64| now.saturating_sub(was) as f64 * self.page as f64 / dt;
        let (swap_in, swap_out) =
            prev.map_or((0.0, 0.0), |(i, o)| (rate(vm.swapins, i), rate(vm.swapouts, o)));

        // struct xsw_usage
        let swap = sysctl::read::<[u64; 4]>("vm.swapusage").unwrap_or_default();
        Mem {
            total: self.total,
            used,
            app,
            wired,
            compressed,
            cached: cached.min(self.total - used),
            free: (self.total - used).saturating_sub(cached),
            swap_total: swap[0],
            swap_used: swap[2],
            swap_in,
            swap_out,
            pressure: match sysctl::int("kern.memorystatus_vm_pressure_level") {
                Some(2) => Pressure::Warning,
                Some(4) => Pressure::Critical,
                _ => Pressure::Normal,
            },
            read_bw: None,
            write_bw: None,
        }
    }
}
