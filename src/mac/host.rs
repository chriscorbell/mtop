//! Static facts: chip, core topology and the clock tables behind it.

use super::cf::{self, Cf};
use super::iokit::Entry;
use super::sysctl;
use crate::model::{Cluster, Host};

/// The chip's DVFS tables, in MHz from slowest to fastest.
#[derive(Default)]
pub struct Clocks {
    /// By position in `Host::clusters`.
    pub clusters: Vec<Vec<u32>>,
    pub gpu: Vec<u32>,
}

/// Cluster type letters as the device tree spells them, fastest first. macOS
/// numbers `hw.perflevel` in the same order but only it knows the marketing
/// names: `P` is "Super" on M5 and "Performance" before that.
const RANK: [char; 3] = ['P', 'M', 'E'];

struct CpuNode {
    logical: usize,
    cluster: i64,
    letter: char,
}

/// The device-tree letter of each cluster, by position in `Host::clusters`.
pub type Letters = Vec<char>;

/// What the IOReport channels need decoding with.
pub struct Chip {
    pub clocks: Clocks,
    pub letters: Letters,
}

pub fn read() -> (Host, Chip) {
    let (clusters, letters, ids) = topology();
    let mut clocks = clock_tables(&letters, &ids);
    let mut clusters = clusters;
    for (c, t) in clusters.iter_mut().zip(&clocks.clusters) {
        c.max_mhz = t.last().copied().unwrap_or(0);
    }
    clocks.clusters.resize(clusters.len(), Vec::new());

    let host = Host {
        hostname: hostname(),
        os_version: sysctl::string("kern.osproductversion").unwrap_or_default(),
        chip: sysctl::string("machdep.cpu.brand_string").unwrap_or_else(|| "Unknown CPU".into()),
        model: sysctl::string("hw.model").unwrap_or_default(),
        mem_total: sysctl::int("hw.memsize").unwrap_or(0),
        gpu_cores: gpu_cores(),
        boot_time: boot_time(),
        clusters,
        uid: unsafe { libc::geteuid() },
    };
    (host, Chip { clocks, letters })
}

fn hostname() -> String {
    let full = sysctl::string("kern.hostname").unwrap_or_default();
    full.split('.').next().unwrap_or("").to_string()
}

fn boot_time() -> u64 {
    // struct timeval
    sysctl::read::<[i64; 2]>("kern.boottime").map_or(0, |t| t[0].max(0) as u64)
}

fn gpu_cores() -> u32 {
    Entry::service(c"AGXAccelerator")
        .or_else(|| Entry::service(c"IOAccelerator"))
        .and_then(|g| cf::int(g.prop(&Cf::str("gpu-core-count"))?.raw()))
        .unwrap_or(0) as u32
}

fn topology() -> (Vec<Cluster>, Letters, Vec<i64>) {
    let ncpu = sysctl::int("hw.logicalcpu").unwrap_or(1) as usize;
    let mut nodes = device_tree_cpus();
    if nodes.len() != ncpu {
        nodes = perflevel_cpus(ncpu);
    }
    nodes.sort_by_key(|n| n.logical);

    let mut present: Vec<char> = RANK.into_iter().filter(|l| nodes.iter().any(|n| n.letter == *l)).collect();
    if present.is_empty() {
        present.push('P');
    }
    let kind_of = |letter: char| -> String {
        let level = present.iter().position(|l| *l == letter).unwrap_or(0);
        sysctl::string(&format!("hw.perflevel{level}.name")).unwrap_or_else(|| {
            match letter {
                'E' => "Efficiency",
                _ => "Performance",
            }
            .into()
        })
    };

    let mut clusters: Vec<Cluster> = Vec::new();
    let mut letters = Vec::new();
    let mut ids: Vec<i64> = Vec::new();
    for n in nodes {
        match ids.iter().position(|id| *id == n.cluster) {
            Some(i) => clusters[i].cores.push(n.logical),
            None => {
                clusters.push(Cluster { kind: kind_of(n.letter), cores: vec![n.logical], max_mhz: 0 });
                letters.push(n.letter);
                ids.push(n.cluster);
            }
        }
    }
    (clusters, letters, ids)
}

fn device_tree_cpus() -> Vec<CpuNode> {
    let (ty, logical, cluster) =
        (Cf::str("cluster-type"), Cf::str("logical-cpu-id"), Cf::str("logical-cluster-id"));
    let Some(cpus) = Entry::path(c"IODeviceTree:/cpus") else { return Vec::new() };
    let Some(children) = cpus.device_tree_children() else { return Vec::new() };
    children
        .filter_map(|c| {
            let t = c.prop(&ty)?;
            let letter = unsafe { cf::bytes(t.raw()) }?.first().map(|b| *b as char)?;
            Some(CpuNode {
                logical: cf::int(c.prop(&logical)?.raw())? as usize,
                cluster: cf::int(c.prop(&cluster)?.raw())?,
                letter,
            })
        })
        .collect()
}

/// Virtual machines have no CPU device tree; go by performance levels instead.
/// The kernel numbers the slowest cores first.
fn perflevel_cpus(ncpu: usize) -> Vec<CpuNode> {
    let levels = sysctl::int("hw.nperflevels").unwrap_or(1) as usize;
    let mut nodes = Vec::new();
    for level in (0..levels).rev() {
        let n = sysctl::int(&format!("hw.perflevel{level}.logicalcpu")).unwrap_or(0) as usize;
        let letter = if level == 0 {
            'P'
        } else if levels > 2 && level == 1 {
            'M'
        } else {
            'E'
        };
        for _ in 0..n {
            nodes.push(CpuNode { logical: nodes.len(), cluster: level as i64, letter });
        }
    }
    while nodes.len() < ncpu {
        nodes.push(CpuNode { logical: nodes.len(), cluster: 0, letter: 'P' });
    }
    nodes.truncate(ncpu);
    nodes
}

fn clock_tables(letters: &[char], ids: &[i64]) -> Clocks {
    let Some(pmgr) = Entry::services(c"AppleARMIODevice").and_then(|mut it| it.find(|e| e.name() == "pmgr"))
    else {
        return Clocks::default();
    };
    let table = |index: u8| -> Vec<u32> {
        ["-sram", ""]
            .iter()
            .find_map(|suffix| {
                let raw = pmgr.prop(&Cf::str(&format!("voltage-states{index}{suffix}")))?;
                let t = parse_clock_table(unsafe { cf::bytes(raw.raw()) }?);
                (!t.is_empty()).then_some(t)
            })
            .unwrap_or_default()
    };

    // `acc-clusters` says which table drives which cluster.
    let map = pmgr
        .prop(&Cf::str("acc-clusters"))
        .and_then(|p| Some(unsafe { cf::bytes(p.raw()) }?.to_vec()))
        .unwrap_or_default();
    let clusters = letters
        .iter()
        .zip(ids)
        .map(|(letter, id)| {
            let mapped = map.as_chunks::<8>().0.iter().find(|e| e[1] as i64 == *id).map(|e| table(e[0]));
            match mapped {
                Some(t) if !t.is_empty() => t,
                _ => table(if *letter == 'E' { 1 } else { 5 }),
            }
        })
        .collect();
    Clocks { clusters, gpu: table(9) }
}

/// Pairs of little-endian (frequency, voltage). Chips up to M3 store Hz, later
/// ones kHz.
fn parse_clock_table(raw: &[u8]) -> Vec<u32> {
    raw.as_chunks::<8>()
        .0
        .iter()
        .map(|e| u32::from_le_bytes([e[0], e[1], e[2], e[3]]))
        .filter(|f| *f > 1)
        .map(|f| if f >= 100_000_000 { f / 1_000_000 } else { f / 1000 })
        .filter(|mhz| *mhz > 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_table_units() {
        // M5 Pro P-cluster entry in kHz, then a GPU entry in Hz.
        let khz = [0x60, 0xf5, 0x13, 0x00, 0xf8, 0x02, 0, 0];
        assert_eq!(parse_clock_table(&khz), vec![1308]);
        let hz = [0, 0, 0, 0, 0x7d, 0, 0, 0, 0x80, 0x78, 0x25, 0x14, 0x5d, 0x02, 0, 0];
        assert_eq!(parse_clock_table(&hz), vec![338]);
    }
}
