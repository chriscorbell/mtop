//! Filters, sorts and nests the process list.

use crate::config::{Config, Sort};
use crate::filter::Filter;
use crate::model::{Proc, Snapshot};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// One line of the table.
#[derive(Clone, Debug)]
pub struct Row {
    /// Position in `Snapshot::procs`.
    pub index: usize,
    pub pid: i32,
    pub depth: u16,
    /// Bit `d` is set when the ancestor at depth `d` has more siblings below,
    /// so its branch line continues past this row.
    pub guides: u64,
    pub last: bool,
    pub has_children: bool,
    pub collapsed: bool,
    /// Only here because a descendant matched the filter.
    pub context: bool,
    pub load: Load,
}

/// The numbers in a row: the process's own, or its whole subtree's when it's
/// collapsed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    pub cpu: f32,
    pub gpu: f32,
    pub mem: u64,
    pub watts: Option<f32>,
    pub net: f64,
    pub disk: f64,
    pub threads: u32,
    pub time: f64,
}

impl Load {
    fn of(p: &Proc) -> Load {
        Load {
            cpu: p.cpu,
            gpu: p.gpu,
            mem: p.mem,
            watts: p.watts,
            net: p.net_rx + p.net_tx,
            disk: p.disk_read + p.disk_write,
            threads: p.threads,
            time: p.cpu_time,
        }
    }

    fn add(&mut self, o: &Load) {
        self.cpu += o.cpu;
        self.gpu += o.gpu;
        self.mem += o.mem;
        self.watts = match (self.watts, o.watts) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
        self.net += o.net;
        self.disk += o.disk;
        self.threads += o.threads;
        self.time += o.time;
    }
}

pub fn build(s: &Snapshot, cfg: &Config, filter: &Filter, collapsed: &HashSet<i32>) -> Vec<Row> {
    let wanted = |p: &Proc| (!cfg.only_mine || p.info.uid == s.host.uid) && filter.matches(p);
    let descending = cfg.sort.descends() != cfg.reverse;
    if cfg.tree {
        return tree(s, cfg.sort, descending, &wanted, collapsed);
    }
    let mut rows: Vec<Row> = s
        .procs
        .iter()
        .enumerate()
        .filter(|(_, p)| wanted(p))
        .map(|(index, p)| Row {
            index,
            pid: p.pid,
            depth: 0,
            guides: 0,
            last: false,
            has_children: false,
            collapsed: false,
            context: false,
            load: Load::of(p),
        })
        .collect();
    rows.sort_unstable_by(|a, b| {
        compare(cfg.sort, descending, (&s.procs[a.index], &a.load), (&s.procs[b.index], &b.load))
    });
    rows
}

fn compare(sort: Sort, descending: bool, a: (&Proc, &Load), b: (&Proc, &Load)) -> Ordering {
    let ((pa, la), (pb, lb)) = (a, b);
    let text = |a: &str, b: &str| {
        a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
    };
    let order = match sort {
        Sort::Cpu => la.cpu.total_cmp(&lb.cpu),
        Sort::Gpu => la.gpu.total_cmp(&lb.gpu),
        Sort::Mem => la.mem.cmp(&lb.mem),
        // Unknown sorts below zero.
        Sort::Power => la.watts.unwrap_or(-1.0).total_cmp(&lb.watts.unwrap_or(-1.0)),
        Sort::Net => la.net.total_cmp(&lb.net),
        Sort::Disk => la.disk.total_cmp(&lb.disk),
        Sort::Threads => la.threads.cmp(&lb.threads),
        Sort::Time => la.time.total_cmp(&lb.time),
        Sort::Pid => pa.pid.cmp(&pb.pid),
        Sort::Name => text(&pa.info.name, &pb.info.name),
        Sort::User => text(&pa.info.user, &pb.info.user),
    };
    let order = if descending { order.reverse() } else { order };
    // Ties go to the bigger process, then the older one, so rows hold still.
    order.then(lb.cpu.total_cmp(&la.cpu)).then(lb.mem.cmp(&la.mem)).then(pa.pid.cmp(&pb.pid))
}

fn tree(
    s: &Snapshot,
    sort: Sort,
    descending: bool,
    wanted: &dyn Fn(&Proc) -> bool,
    collapsed: &HashSet<i32>,
) -> Vec<Row> {
    let procs = &s.procs;
    let by_pid: HashMap<i32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    // Nearly everything on macOS descends from launchd, so nesting under it
    // would only waste two columns. Its children are the roots.
    let parent = |i: usize| -> Option<usize> {
        let p = &procs[i];
        if p.ppid <= 1 || p.ppid == p.pid { None } else { by_pid.get(&p.ppid).copied() }
    };
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); procs.len()];
    let mut roots = Vec::new();
    for i in 0..procs.len() {
        match parent(i) {
            Some(p) => children[p].push(i),
            None => roots.push(i),
        }
    }

    // Visit parents before children; a reused pid could make a cycle, and
    // anything in one is unreachable from the roots and simply left out.
    let mut order = Vec::with_capacity(procs.len());
    let mut stack = roots.clone();
    while let Some(i) = stack.pop() {
        order.push(i);
        stack.extend(&children[i]);
    }
    let matched: Vec<bool> = procs.iter().map(wanted).collect();
    let mut keep = matched.clone();
    let mut total: Vec<Load> = procs.iter().map(Load::of).collect();
    for &i in order.iter().rev() {
        if let Some(p) = parent(i) {
            let sum = total[i];
            total[p].add(&sum);
            keep[p] |= keep[i];
        }
    }

    // Siblings are ordered by what their whole branch uses.
    let sorted = |v: &[usize]| -> Vec<usize> {
        let mut v: Vec<usize> = v.iter().copied().filter(|i| keep[*i]).collect();
        v.sort_unstable_by(|a, b| {
            compare(sort, descending, (&procs[*a], &total[*a]), (&procs[*b], &total[*b]))
        });
        v
    };
    let mut rows = Vec::with_capacity(order.len());
    let mut stack: Vec<(usize, u16, u64, bool)> = Vec::new();
    let push = |stack: &mut Vec<_>, kids: Vec<usize>, depth: u16, guides: u64| {
        let n = kids.len();
        for (k, i) in kids.into_iter().enumerate().rev() {
            stack.push((i, depth, guides, k + 1 == n));
        }
    };
    push(&mut stack, sorted(&roots), 0, 0);
    while let Some((i, depth, guides, last)) = stack.pop() {
        let kids = sorted(&children[i]);
        let is_collapsed = !kids.is_empty() && collapsed.contains(&procs[i].pid);
        rows.push(Row {
            index: i,
            pid: procs[i].pid,
            depth,
            guides,
            last,
            has_children: !kids.is_empty(),
            collapsed: is_collapsed,
            context: !matched[i],
            load: if is_collapsed { total[i] } else { Load::of(&procs[i]) },
        });
        if !is_collapsed {
            let more = if !last && depth > 0 && depth < 64 { guides | 1 << depth } else { guides };
            push(&mut stack, kids, depth + 1, more);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, ProcInfo};
    use std::sync::Arc;

    fn snapshot(list: &[(i32, i32, &str, f32)]) -> Snapshot {
        let mut s = Snapshot::empty(Arc::new(Host::default()));
        s.procs = list
            .iter()
            .map(|(pid, ppid, name, cpu)| Proc {
                pid: *pid,
                ppid: *ppid,
                cpu: *cpu,
                info: Arc::new(ProcInfo { name: (*name).into(), ..ProcInfo::default() }),
                ..Proc::default()
            })
            .collect();
        s
    }
    fn pids(rows: &[Row]) -> Vec<i32> {
        rows.iter().map(|r| r.pid).collect()
    }

    const LIST: &[(i32, i32, &str, f32)] = &[
        (0, 0, "kernel_task", 5.0),
        (1, 0, "launchd", 0.0),
        (10, 1, "shell", 0.0),
        (11, 10, "make", 1.0),
        (12, 11, "clang", 90.0),
        (13, 10, "vim", 2.0),
        (20, 1, "Browser", 30.0),
    ];

    #[test]
    fn flat_sorting() {
        let (s, none) = (snapshot(LIST), HashSet::new());
        let mut c = Config::default();
        assert_eq!(pids(&build(&s, &c, &Filter::default(), &none))[..3], [12, 20, 0]);
        c.reverse = true;
        assert_eq!(*pids(&build(&s, &c, &Filter::default(), &none)).last().unwrap(), 12);
        c.reverse = false;
        c.sort = Sort::Name;
        assert_eq!(pids(&build(&s, &c, &Filter::default(), &none))[..2], [20, 12]);
    }

    #[test]
    fn tree_order_and_guides() {
        let c = Config { tree: true, ..Config::default() };
        let rows = build(&snapshot(LIST), &c, &Filter::default(), &HashSet::new());
        // The shell's branch burns the most, so it comes first.
        assert_eq!(pids(&rows), [10, 11, 12, 13, 20, 0, 1]);
        assert_eq!(rows.iter().map(|r| r.depth).collect::<Vec<_>>(), [0, 1, 2, 1, 0, 0, 0]);
        assert_eq!(rows[2].guides, 1 << 1, "make has a sibling, so its line continues past clang");
        assert!(rows[3].last && !rows[1].last);
    }

    #[test]
    fn collapsing_adds_up_the_branch() {
        let c = Config { tree: true, ..Config::default() };
        let rows = build(&snapshot(LIST), &c, &Filter::default(), &HashSet::from([10]));
        assert_eq!(pids(&rows), [10, 20, 0, 1]);
        assert_eq!(rows[0].load.cpu, 93.0);
        assert!(rows[0].collapsed);
    }

    #[test]
    fn filtering_a_tree_keeps_ancestors() {
        let c = Config { tree: true, ..Config::default() };
        let rows = build(&snapshot(LIST), &c, &Filter::parse("clang"), &HashSet::new());
        assert_eq!(pids(&rows), [10, 11, 12]);
        assert_eq!(rows.iter().map(|r| r.context).collect::<Vec<_>>(), [true, true, false]);
    }

    #[test]
    fn parent_cycles_dont_hang() {
        let s = snapshot(&[(5, 6, "a", 0.0), (6, 5, "b", 0.0), (7, 7, "c", 0.0)]);
        let c = Config { tree: true, ..Config::default() };
        assert_eq!(pids(&build(&s, &c, &Filter::default(), &HashSet::new())), [7]);
    }
}
