//! Tick counters and load averages.

use crate::model::{Core, Cpu};

unsafe extern "C" {
    fn mach_host_self() -> u32;
    fn host_processor_info(host: u32, flavor: i32, n: *mut u32, info: *mut *mut i32, count: *mut u32) -> i32;
    fn vm_deallocate(task: u32, addr: usize, size: usize) -> i32;
    static mach_task_self_: u32;
}

const CPU_LOAD_INFO: i32 = 2;

/// User, system, idle, nice.
type Ticks = [u32; 4];

pub struct CpuTicks {
    host: u32,
    prev: Vec<Ticks>,
    now: Vec<Ticks>,
}

impl CpuTicks {
    pub fn new() -> CpuTicks {
        let mut t = CpuTicks { host: unsafe { mach_host_self() }, prev: Vec::new(), now: Vec::new() };
        t.read();
        t
    }

    fn read(&mut self) {
        std::mem::swap(&mut self.prev, &mut self.now);
        self.now.clear();
        let (mut n, mut info, mut count) = (0u32, std::ptr::null_mut(), 0u32);
        unsafe {
            if host_processor_info(self.host, CPU_LOAD_INFO, &mut n, &mut info, &mut count) != 0 {
                return;
            }
            let raw = std::slice::from_raw_parts(info.cast::<Ticks>(), n as usize);
            self.now.extend_from_slice(raw);
            vm_deallocate(mach_task_self_, info as usize, count as usize * size_of::<i32>());
        }
    }

    pub fn sample(&mut self) -> Cpu {
        self.read();
        let mut cpu = Cpu::default();
        let (mut user, mut system, mut total) = (0u64, 0u64, 0u64);
        for (i, now) in self.now.iter().enumerate() {
            let prev = self.prev.get(i).unwrap_or(now);
            let d: [u64; 4] = std::array::from_fn(|k| now[k].wrapping_sub(prev[k]) as u64);
            let sum: u64 = d.iter().sum();
            let busy = sum - d[2];
            user += d[0] + d[3];
            system += d[1];
            total += sum;
            let usage = if sum == 0 { 0.0 } else { busy as f32 / sum as f32 * 100.0 };
            cpu.cores.push(Core { usage, mhz: 0 });
        }
        if total > 0 {
            cpu.user = user as f32 / total as f32 * 100.0;
            cpu.system = system as f32 / total as f32 * 100.0;
            cpu.total = cpu.user + cpu.system;
        }
        unsafe { libc::getloadavg(cpu.load.as_mut_ptr(), 3) };
        cpu
    }
}
