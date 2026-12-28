//! HID temperature sensors, the fallback for chips whose SMC doesn't expose
//! CPU temperatures (the M1 family).

use super::cf::{self, CFRef, Cf};
use super::dl::Lib;
use crate::model::Thermal;
use std::ptr;

type Create = unsafe extern "C" fn(CFRef) -> CFRef;
type SetMatching = unsafe extern "C" fn(CFRef, CFRef) -> i32;
type CopyServices = unsafe extern "C" fn(CFRef) -> CFRef;
type CopyProperty = unsafe extern "C" fn(CFRef, CFRef) -> CFRef;
type CopyEvent = unsafe extern "C" fn(CFRef, i64, i32, i64) -> CFRef;
type FloatValue = unsafe extern "C" fn(CFRef, i32) -> f64;

const TEMPERATURE: i64 = 15;

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Cpu,
    Gpu,
    Ssd,
    Die,
}

pub struct Hid {
    copy_event: CopyEvent,
    float_value: FloatValue,
    sensors: Vec<(Place, Cf)>,
    _client: Cf,
    _lib: Lib,
}

impl Hid {
    pub fn open() -> Option<Hid> {
        let lib = Lib::open(c"/System/Library/Frameworks/IOKit.framework/IOKit")?;
        unsafe {
            let create: Create = lib.sym(c"IOHIDEventSystemClientCreate")?;
            let set_matching: SetMatching = lib.sym(c"IOHIDEventSystemClientSetMatching")?;
            let copy_services: CopyServices = lib.sym(c"IOHIDEventSystemClientCopyServices")?;
            let copy_property: CopyProperty = lib.sym(c"IOHIDServiceClientCopyProperty")?;
            let copy_event: CopyEvent = lib.sym(c"IOHIDServiceClientCopyEvent")?;
            let float_value: FloatValue = lib.sym(c"IOHIDEventGetFloatValue")?;

            let client = Cf::own(create(ptr::null()))?;
            // Apple's vendor page, temperature sensor usage.
            let (page, usage) = (Cf::number(0xff00), Cf::number(5));
            let matching = Cf::dict(&[("PrimaryUsagePage", page.raw()), ("PrimaryUsage", usage.raw())]);
            set_matching(client.raw(), matching.raw());
            let services = Cf::own(copy_services(client.raw()))?;
            let product = Cf::str("Product");
            let sensors = cf::iter(services.raw())
                .filter_map(|s| {
                    let name = Cf::own(copy_property(s, product.raw())).and_then(|n| cf::string(n.raw()))?;
                    Some((place(&name)?, Cf::retain(s)?))
                })
                .collect();
            Some(Hid { copy_event, float_value, sensors, _client: client, _lib: lib })
        }
    }

    pub fn thermal(&self, out: &mut Thermal) {
        let mut temps: Vec<(Place, f32)> = Vec::with_capacity(self.sensors.len());
        for (place, s) in &self.sensors {
            let event = unsafe { Cf::own((self.copy_event)(s.raw(), TEMPERATURE, 0, 0)) };
            if let Some(e) = event {
                let t = unsafe { (self.float_value)(e.raw(), (TEMPERATURE as i32) << 16) } as f32;
                if (5.0..130.0).contains(&t) {
                    temps.push((*place, t));
                }
            }
        }
        let stats = |p: Place| {
            let v: Vec<f32> = temps.iter().filter(|(q, _)| *q == p).map(|(_, t)| *t).collect();
            if v.is_empty() {
                return (None, None);
            }
            let max = v.iter().copied().fold(f32::MIN, f32::max);
            (Some(v.iter().sum::<f32>() / v.len() as f32), Some(max))
        };
        let cpu = stats(Place::Cpu);
        (out.cpu, out.cpu_max) = if cpu.0.is_some() { cpu } else { stats(Place::Die) };
        (out.gpu, out.gpu_max) = stats(Place::Gpu);
        out.ssd = out.ssd.or(stats(Place::Ssd).1);
    }
}

fn place(name: &str) -> Option<Place> {
    if name.starts_with("pACC MTR Temp") || name.starts_with("eACC MTR Temp") {
        Some(Place::Cpu)
    } else if name.starts_with("GPU MTR Temp") {
        Some(Place::Gpu)
    } else if name.starts_with("NAND") {
        Some(Place::Ssd)
    } else if name.starts_with("PMU tdie") {
        Some(Place::Die)
    } else {
        None
    }
}
