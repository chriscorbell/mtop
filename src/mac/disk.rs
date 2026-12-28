//! Mounted volumes, and per-disk throughput from the block storage drivers.

use super::cf::{self, Cf};
use super::iokit::Entry;
use crate::model::{Disk, Volume};
use std::ffi::{CStr, CString};

struct Drive {
    entry: Entry,
    name: String,
    prev: Option<[u64; 4]>,
}

pub struct DiskReader {
    drives: Vec<Drive>,
    stats: Cf,
    keys: [Cf; 4],
    root_name: String,
}

impl DiskReader {
    pub fn new() -> DiskReader {
        let mut r = DiskReader {
            drives: Vec::new(),
            stats: Cf::str("Statistics"),
            keys: ["Bytes (Read)", "Bytes (Write)", "Operations (Read)", "Operations (Write)"].map(Cf::str),
            root_name: root_volume_name(),
        };
        r.rescan();
        r
    }

    /// Pick up drives that were plugged in or removed.
    pub fn rescan(&mut self) {
        let bsd = Cf::str("BSD Name");
        let mut old = std::mem::take(&mut self.drives);
        for entry in Entry::services(c"IOBlockStorageDriver").into_iter().flatten() {
            let id = entry.id();
            if let Some(i) = old.iter().position(|d| d.entry.id() == id) {
                self.drives.push(old.swap_remove(i));
                continue;
            }
            let name = entry
                .children()
                .and_then(|mut c| c.find(|m| m.is_a(c"IOMedia")))
                .and_then(|m| cf::string(m.prop(&bsd)?.raw()));
            if let Some(name) = name {
                self.drives.push(Drive { entry, name, prev: None });
            }
        }
        self.drives.sort_by(|a, b| (a.name.len(), &a.name).cmp(&(b.name.len(), &b.name)));
    }

    pub fn sample(&mut self, dt: f64) -> Vec<Disk> {
        let mut out = Vec::with_capacity(self.drives.len());
        for d in &mut self.drives {
            let Some(stats) = d.entry.prop(&self.stats) else { continue };
            let now: [u64; 4] = std::array::from_fn(|i| {
                cf::int(cf::get(stats.raw(), &self.keys[i])).unwrap_or(0).max(0) as u64
            });
            // Empty card readers and the like.
            if now[0] == 0 && now[1] == 0 {
                continue;
            }
            let prev = d.prev.replace(now).unwrap_or(now);
            let rate = |i: usize| now[i].saturating_sub(prev[i]) as f64 / dt;
            out.push(Disk {
                name: d.name.clone(),
                read: rate(0),
                write: rate(1),
                read_ops: rate(2),
                write_ops: rate(3),
                read_total: now[0],
                write_total: now[1],
            });
        }
        out
    }

    pub fn volumes(&self) -> Vec<Volume> {
        // NOWAIT returns cached numbers, so a dead network mount can't hang us.
        let mut out = Vec::new();
        for m in mounts() {
            let mount = text(&m.f_mntonname);
            let hidden = m.f_flags & libc::MNT_DONTBROWSE as u32 != 0;
            let network = m.f_flags & libc::MNT_LOCAL as u32 == 0;
            if mount != "/" && (hidden || mount.starts_with("/System/Volumes/") || mount == "/dev") {
                continue;
            }
            // Local volumes answer immediately, so get fresh numbers.
            let fresh = if network { None } else { statfs(&mount) };
            let s = fresh.as_ref().unwrap_or(&m);
            if s.f_blocks == 0 {
                continue;
            }
            let block = s.f_bsize as u64;
            let name = if mount == "/" {
                self.root_name.clone()
            } else {
                mount.rsplit('/').next().unwrap_or(&mount).to_string()
            };
            out.push(Volume {
                name,
                fs: text(&m.f_fstypename),
                total: s.f_blocks * block,
                free: s.f_bavail * block,
                network,
                mount,
            });
        }
        out.sort_by(|a, b| (a.network, a.mount != "/", &a.mount).cmp(&(b.network, b.mount != "/", &b.mount)));
        out
    }
}

fn mounts() -> Vec<libc::statfs> {
    unsafe {
        let n = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT);
        if n <= 0 {
            return Vec::new();
        }
        let cap = n as usize + 4;
        let mut v: Vec<libc::statfs> = Vec::with_capacity(cap);
        let bytes = (cap * size_of::<libc::statfs>()) as i32;
        let n = libc::getfsstat(v.as_mut_ptr(), bytes, libc::MNT_NOWAIT);
        v.set_len(n.max(0) as usize);
        v
    }
}

fn statfs(path: &str) -> Option<libc::statfs> {
    let c = CString::new(path).ok()?;
    unsafe {
        let mut s: libc::statfs = std::mem::zeroed();
        (libc::statfs(c.as_ptr(), &mut s) == 0).then_some(s)
    }
}

fn text(raw: &[libc::c_char]) -> String {
    unsafe { CStr::from_ptr(raw.as_ptr()) }.to_string_lossy().into_owned()
}

/// `/Volumes` holds a symlink to `/` named after the startup disk.
fn root_volume_name() -> String {
    std::fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| std::fs::read_link(e.path()).is_ok_and(|t| t.as_os_str() == "/"))
        .map_or_else(|| "/".into(), |e| e.file_name().to_string_lossy().into_owned())
}
