//! `--json`: one object per line.

use crate::model::*;
use std::fmt::Write;

/// Builds JSON text, taking care of commas and escaping.
struct Out {
    s: String,
    comma: bool,
}

/// Anything that can be written as a JSON value.
trait Value {
    fn put(&self, s: &mut String);
}

impl Value for f64 {
    fn put(&self, s: &mut String) {
        if self.is_finite() {
            // Three decimals are plenty for watts, percentages and rates.
            let _ = write!(s, "{}", (self * 1000.0).round() / 1000.0);
        } else {
            s.push_str("null");
        }
    }
}
impl Value for f32 {
    fn put(&self, s: &mut String) {
        (*self as f64).put(s);
    }
}
macro_rules! plain {
    ($($t:ty),*) => { $(impl Value for $t {
        fn put(&self, s: &mut String) { let _ = write!(s, "{self}"); }
    })* };
}
plain!(u64, u32, i32, i8, usize, bool);

impl Value for &str {
    fn put(&self, s: &mut String) {
        s.push('"');
        for c in self.chars() {
            match c {
                '"' => s.push_str("\\\""),
                '\\' => s.push_str("\\\\"),
                '\n' => s.push_str("\\n"),
                '\t' => s.push_str("\\t"),
                c if c < ' ' => {
                    let _ = write!(s, "\\u{:04x}", c as u32);
                }
                c => s.push(c),
            }
        }
        s.push('"');
    }
}
impl Value for String {
    fn put(&self, s: &mut String) {
        self.as_str().put(s);
    }
}
impl<T: Value> Value for Option<T> {
    fn put(&self, s: &mut String) {
        match self {
            Some(v) => v.put(s),
            None => s.push_str("null"),
        }
    }
}
impl<T: Value> Value for [T] {
    fn put(&self, s: &mut String) {
        s.push('[');
        for (i, v) in self.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            v.put(s);
        }
        s.push(']');
    }
}

impl Out {
    fn key(&mut self, k: &str) {
        if self.comma {
            self.s.push(',');
        }
        k.put(&mut self.s);
        self.s.push(':');
        self.comma = true;
    }

    fn field(&mut self, k: &str, v: impl Value) -> &mut Self {
        self.key(k);
        v.put(&mut self.s);
        self
    }

    fn list<T: Value>(&mut self, k: &str, v: &[T]) -> &mut Self {
        self.key(k);
        v.put(&mut self.s);
        self
    }

    fn body(&mut self, f: impl FnOnce(&mut Out)) {
        self.s.push('{');
        self.comma = false;
        f(self);
        self.s.push('}');
        self.comma = true;
    }

    fn object(&mut self, k: &str, f: impl FnOnce(&mut Out)) -> &mut Self {
        self.key(k);
        self.body(f);
        self
    }

    fn objects<T>(&mut self, k: &str, items: &[T], mut f: impl FnMut(&mut Out, &T)) -> &mut Self {
        self.key(k);
        self.s.push('[');
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.s.push(',');
            }
            self.body(|o| f(o, item));
        }
        self.s.push(']');
        self
    }
}

pub fn snapshot(s: &Snapshot) -> String {
    let mut o = Out { s: String::with_capacity(256 * 1024), comma: false };
    o.body(|o| {
        o.field("time", s.wall).field("interval_s", s.dt);
        o.object("host", |o| host(o, &s.host));
        o.object("cpu", |o| {
            let c = &s.cpu;
            o.field("usage", c.total).field("user", c.user).field("system", c.system);
            o.list("load", &c.load).list("cluster_mhz", &c.cluster_mhz);
            o.objects("cores", &c.cores, |o, c| {
                o.field("usage", c.usage).field("mhz", c.mhz);
            });
        });
        o.object("gpu", |o| {
            let g = &s.gpu;
            o.field("usage", g.usage).field("renderer", g.renderer).field("tiler", g.tiler);
            o.field("mhz", g.mhz).field("max_mhz", g.max_mhz);
            o.field("memory_used", g.mem_used).field("memory_allocated", g.mem_alloc);
        });
        o.object("neural_engine", |o| {
            o.field("watts", s.ane.watts).field("bandwidth", s.ane.bandwidth);
        });
        o.object("memory", |o| {
            let m = &s.mem;
            o.field("total", m.total).field("used", m.used).field("app", m.app).field("wired", m.wired);
            o.field("compressed", m.compressed).field("cached", m.cached).field("free", m.free);
            o.field("swap_total", m.swap_total).field("swap_used", m.swap_used);
            o.field("swap_in", m.swap_in).field("swap_out", m.swap_out);
            o.field("pressure", m.pressure.label());
            o.field("read_bandwidth_estimate", m.read_bw).field("write_bandwidth_estimate", m.write_bw);
        });
        o.object("power", |o| {
            let p = &s.power;
            o.field("system", p.system).field("cpu", p.cpu).field("cpu_is_estimate", p.cpu_estimated);
            o.field("gpu", p.gpu).field("dram", p.dram).field("adapter", p.adapter);
        });
        o.object("thermal", |o| {
            let t = &s.thermal;
            o.field("level", t.level.label());
            o.field("cpu", t.cpu).field("cpu_max", t.cpu_max).field("gpu", t.gpu).field("gpu_max", t.gpu_max);
            o.field("ssd", t.ssd);
            o.objects("fans", &t.fans, |o, f| {
                o.field("rpm", f.rpm).field("min", f.min).field("max", f.max);
            });
        });
        match &s.battery {
            None => {
                o.field("battery", None::<bool>);
            }
            Some(b) => {
                o.object("battery", |o| {
                    let state = match b.state {
                        BatteryState::Charging => "charging",
                        BatteryState::Discharging => "discharging",
                        BatteryState::Idle => "idle",
                    };
                    o.field("percent", b.percent).field("state", state).field("plugged", b.plugged);
                    o.field("watts", b.watts).field("minutes_left", b.minutes_left).field("cycles", b.cycles);
                    o.field("health", b.health)
                        .field("temperature", b.temp)
                        .field("adapter_watts", b.adapter_watts);
                });
            }
        }
        o.objects("network", &s.nets, |o, n| {
            o.field("name", n.name.as_str()).field("label", n.label.as_str()).field("primary", n.primary);
            o.field("up", n.up).field("address", n.addr.clone());
            o.field("rx", n.rx).field("tx", n.tx).field("rx_total", n.rx_total).field("tx_total", n.tx_total);
        });
        o.objects("disks", &s.disks, |o, d| {
            o.field("name", d.name.as_str()).field("read", d.read).field("write", d.write);
            o.field("read_ops", d.read_ops).field("write_ops", d.write_ops);
            o.field("read_total", d.read_total).field("write_total", d.write_total);
        });
        o.objects("volumes", &s.volumes, |o, v| {
            o.field("name", v.name.as_str())
                .field("mount", v.mount.as_str())
                .field("filesystem", v.fs.as_str());
            o.field("total", v.total).field("free", v.free).field("network", v.network);
        });
        o.objects("processes", &s.procs, process);
        o.objects("connections", &s.conns, |o, c| {
            o.field("pid", c.pid).field("protocol", c.proto).field("remote", c.remote.as_str());
            o.field("state", c.state.as_str()).field("rx", c.rx).field("tx", c.tx);
        });
    });
    o.s
}

fn host(o: &mut Out, h: &Host) {
    o.field("name", h.hostname.as_str()).field("macos", h.os_version.as_str());
    o.field("chip", h.chip.as_str()).field("model", h.model.as_str());
    o.field("memory", h.mem_total).field("gpu_cores", h.gpu_cores).field("boot_time", h.boot_time);
    o.objects("clusters", &h.clusters, |o, c| {
        o.field("kind", c.kind.as_str()).field("max_mhz", c.max_mhz).list("cores", &c.cores);
    });
}

fn process(o: &mut Out, p: &Proc) {
    let i = &p.info;
    o.field("pid", p.pid).field("ppid", p.ppid).field("name", i.name.as_str());
    o.field("path", i.path.as_str()).field("command", i.args.as_str()).field("user", i.user.as_str());
    o.field("started", i.start / 1_000_000).field("state", p.state.label()).field("nice", p.nice);
    o.field("threads", p.threads).field("cpu", p.cpu);
    o.field("gpu", p.gpu).field("estimated", p.estimated);
    o.field("memory", p.mem).field("memory_peak", p.mem_peak).field("watts", p.watts);
    o.field("gpu_watts", p.gpu_watts).field("neural_engine_watts", p.ane_watts);
    o.field("disk_read", p.disk_read).field("disk_write", p.disk_write);
    o.field("net_rx", p.net_rx).field("net_tx", p.net_tx).field("cpu_time", p.cpu_time);
    o.field("rosetta", i.translated).field("limited", p.limited);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Source;

    /// Just enough of a parser to prove the output is well formed.
    fn skip(b: &[u8], mut i: usize) -> usize {
        match b[i] {
            b'{' | b'[' => {
                let close = if b[i] == b'{' { b'}' } else { b']' };
                i += 1;
                while b[i] != close {
                    if close == b'}' {
                        i = skip(b, i);
                        assert_eq!(b[i], b':');
                        i += 1;
                    }
                    i = skip(b, i);
                    if b[i] == b',' {
                        i += 1;
                        assert_ne!(b[i], close);
                    }
                }
                i + 1
            }
            b'"' => {
                i += 1;
                while b[i] != b'"' {
                    assert!(b[i] >= b' ');
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i + 1
            }
            _ => {
                let from = i;
                while !b",}]".contains(&b[i]) {
                    i += 1;
                }
                let t = std::str::from_utf8(&b[from..i]).unwrap();
                assert!(["true", "false", "null"].contains(&t) || t.parse::<f64>().is_ok(), "{t}");
                i
            }
        }
    }

    #[test]
    fn output_is_valid_json() {
        let mut s = crate::demo::Demo::new(Some(1.0)).sample();
        s.procs[0].cpu = f32::NAN;
        s.procs[0].info =
            std::sync::Arc::new(ProcInfo { name: "a\"b\\c\n\u{1}é".into(), ..ProcInfo::default() });
        let text = snapshot(&s);
        assert_eq!(skip(text.as_bytes(), 0), text.len());
        assert!(text.contains(r#""name":"a\"b\\c\n\u0001é""#));
        assert!(text.contains(r#""cpu":null"#));
        s.battery = None;
        let text = snapshot(&s);
        assert_eq!(skip(text.as_bytes(), 0), text.len());
    }
}
