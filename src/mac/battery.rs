//! Battery state from the smart battery's registry entry.

use super::cf::{self, Cf};
use super::iokit::Entry;
use crate::model::{Battery, BatteryState};

pub struct BatteryReader {
    entry: Option<Entry>,
}

impl BatteryReader {
    pub fn new() -> BatteryReader {
        let installed =
            |e: &Entry| e.prop(&Cf::str("BatteryInstalled")).and_then(|p| cf::int(p.raw())) == Some(1);
        BatteryReader { entry: Entry::service(c"AppleSmartBattery").filter(installed) }
    }

    pub fn sample(&self) -> Option<Battery> {
        let e = self.entry.as_ref()?;
        let num = |key: &str| e.prop(&Cf::str(key)).and_then(|p| cf::int(p.raw()));
        let nested = |outer: &str, key: &str| {
            let d = e.prop(&Cf::str(outer))?;
            cf::int(cf::get(d.raw(), &Cf::str(key)))
        };

        let volts = num("Voltage").unwrap_or(0) as f32 / 1000.0;
        let amps = num("InstantAmperage").or_else(|| num("Amperage")).unwrap_or(0) as f32 / 1000.0;
        let charging = num("IsCharging") == Some(1);
        let plugged = num("ExternalConnected") == Some(1);
        let state = if charging {
            BatteryState::Charging
        } else if plugged {
            BatteryState::Idle
        } else {
            BatteryState::Discharging
        };
        // 65535 means macOS hasn't worked it out yet.
        let minutes_left = num("TimeRemaining")
            .filter(|m| (1..65535).contains(m) && state != BatteryState::Idle)
            .map(|m| m as u32);
        let max = num("MaxCapacity").unwrap_or(100).max(1) as f32;
        let design = num("DesignCapacity").or_else(|| nested("BatteryData", "DesignCapacity")).unwrap_or(0);
        let full = num("AppleRawMaxCapacity")
            .or_else(|| nested("BatteryData", "AppleRawMaxCapacity"))
            .or_else(|| nested("BatteryData", "FullChargeCapacity"))
            .unwrap_or(0);
        Some(Battery {
            percent: (num("CurrentCapacity").unwrap_or(0) as f32 / max * 100.0).clamp(0.0, 100.0),
            state,
            plugged,
            watts: volts * amps,
            minutes_left,
            cycles: num("CycleCount").unwrap_or(0).max(0) as u32,
            health: if design > 0 { (full as f32 / design as f32 * 100.0).min(100.0) } else { 0.0 },
            temp: num("Temperature").map(|t| t as f32 / 100.0).filter(|t| (1.0..100.0).contains(t)),
            adapter_watts: nested("AdapterDetails", "Watts").filter(|w| plugged && *w > 0).map(|w| w as u32),
        })
    }
}
