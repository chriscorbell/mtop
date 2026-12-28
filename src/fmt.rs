//! Numbers for humans.

/// Like macOS: memory in powers of 1024, storage and traffic in powers of 1000.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Base {
    Memory,
    Storage,
}

const UNITS: [&str; 6] = ["B", "K", "M", "G", "T", "P"];

fn scale(v: f64, base: Base) -> (f64, usize) {
    let step = if base == Base::Memory { 1024.0 } else { 1000.0 };
    let (mut v, mut u) = (v.max(0.0), 0);
    // 999.5 would round to a fourth digit.
    while v >= 999.5 && u + 1 < UNITS.len() {
        v /= step;
        u += 1;
    }
    (v, u)
}

fn digits(v: f64, unit: usize) -> String {
    if unit == 0 || v >= 99.95 { format!("{v:.0}") } else { format!("{v:.1}") }
}

/// At most five columns: `512B`, `9.8K`, `48.0G`.
pub fn short(v: f64, base: Base) -> String {
    let (v, u) = scale(v, base);
    format!("{}{}", digits(v, u), UNITS[u])
}

/// With a spelled-out unit: `48.0 GB`.
pub fn long(v: f64, base: Base) -> String {
    let (v, u) = scale(v, base);
    let b = if u == 0 { "" } else { "B" };
    format!("{} {}{b}", digits(v, u), UNITS[u])
}

pub fn mem(v: u64) -> String {
    long(v as f64, Base::Memory)
}

pub fn storage(v: u64) -> String {
    long(v as f64, Base::Storage)
}

/// Bytes per second, or bits when the user prefers those.
pub fn rate(bytes: f64, bits: bool) -> String {
    if bits {
        let (v, u) = scale(bytes * 8.0, Base::Storage);
        let unit = ["b/s", "Kb/s", "Mb/s", "Gb/s", "Tb/s", "Pb/s"][u];
        return format!("{} {unit}", digits(v, u));
    }
    format!("{}/s", long(bytes, Base::Storage))
}

/// Table cells: nothing at all for zero, so the busy rows stand out.
pub fn rate_cell(bytes: f64) -> String {
    if bytes < 1.0 { String::new() } else { short(bytes, Base::Storage) }
}

/// Three significant digits or fewer: `0.04`, `1.32`, `28.4`, `112`.
pub fn watts(w: f32) -> String {
    match w {
        _ if w >= 99.95 => format!("{w:.0}"),
        _ if w >= 9.995 => format!("{w:.1}"),
        _ => format!("{:.2}", w.max(0.0)),
    }
}

pub fn percent(p: f32) -> String {
    if p >= 99.95 { format!("{p:.0}") } else { format!("{p:.1}") }
}

pub fn ghz(mhz: u32) -> String {
    format!("{:.2} GHz", mhz as f64 / 1000.0)
}

pub fn temp(c: f32, fahrenheit: bool) -> String {
    if fahrenheit { format!("{:.0}°F", c * 9.0 / 5.0 + 32.0) } else { format!("{c:.0}°C") }
}

/// The two most significant units: `6d 5h`, `3h 12m`, `45s`.
pub fn duration(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60, secs % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

/// CPU time the way `ps` counts it, in at most seven columns.
pub fn cpu_time(secs: f64) -> String {
    let t = secs as u64;
    if t >= 360_000 {
        format!("{}h", t / 3600)
    } else if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{}:{:02}.{}", t / 60, t % 60, (secs.fract() * 10.0) as u64)
    }
}

/// Local wall-clock time.
pub fn clock(unix: u64, twelve_hour: bool) -> String {
    let t = unix as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    if twelve_hour {
        let h = if tm.tm_hour % 12 == 0 { 12 } else { tm.tm_hour % 12 };
        let half = if tm.tm_hour < 12 { "AM" } else { "PM" };
        format!("{h}:{:02}:{:02} {half}", tm.tm_min, tm.tm_sec)
    } else {
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(short(0.0, Base::Memory), "0B");
        assert_eq!(short(51539607552.0, Base::Memory), "48.0G");
        assert_eq!(short(999.0, Base::Storage), "999B");
        assert_eq!(short(999.7, Base::Storage), "1.0K");
        assert_eq!(short(1023.0 * 1024.0, Base::Memory), "1.0M");
        assert_eq!(long(926e9, Base::Storage), "926 GB");
        assert_eq!(rate(1_250_000.0, true), "10.0 Mb/s");
        for e in 0..60 {
            assert!(short(1.37f64.powi(e * 2), Base::Memory).len() <= 5);
        }
    }

    #[test]
    fn times() {
        assert_eq!(duration(536_400), "6d 5h");
        assert_eq!(duration(59), "59s");
        assert_eq!(cpu_time(413.69), "6:53.6");
        assert_eq!(cpu_time(7325.0), "2:02:05");
        assert_eq!(cpu_time(400_000.0), "111h");
    }

    #[test]
    fn watt_widths() {
        for (w, s) in [(0.004, "0.00"), (1.324, "1.32"), (9.999, "10.0"), (28.44, "28.4"), (112.3, "112")] {
            assert_eq!(watts(w), s);
        }
    }
}
