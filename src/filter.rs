//! The process filter.
//!
//! Space-separated terms that must all match. A plain word matches the name,
//! command line, user or pid. `user:root` and `pid:42` match one field,
//! `cpu>10`, `mem>1g`, `gpu>0`, `power>0.5` compare numbers, and `!` negates.

use crate::model::Proc;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    terms: Vec<Term>,
}

#[derive(Clone, Debug, PartialEq)]
struct Term {
    negate: bool,
    test: Test,
}

#[derive(Clone, Debug, PartialEq)]
enum Test {
    Any(String),
    Name(String),
    User(String),
    Pid(i32),
    Number { field: Field, greater: bool, value: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    Cpu,
    Gpu,
    Mem,
    Power,
    Net,
    Disk,
    Threads,
}

impl Filter {
    pub fn parse(s: &str) -> Filter {
        let terms = s
            .split_whitespace()
            .filter_map(|word| {
                let (negate, word) = match word.strip_prefix('!') {
                    Some(rest) => (true, rest),
                    None => (false, word),
                };
                if word.is_empty() { None } else { Some(Term { negate, test: Test::parse(word) }) }
            })
            .collect();
        Filter { terms }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// `cores` make up 100% of CPU, so that numbers mean what the list shows.
    pub fn matches(&self, p: &Proc, cores: f32) -> bool {
        self.terms.iter().all(|t| t.test.matches(p, cores) != t.negate)
    }
}

impl Test {
    fn parse(word: &str) -> Test {
        if let Some(at) = word.find(['>', '<']) {
            let field = match &word[..at].to_lowercase()[..] {
                "cpu" => Some(Field::Cpu),
                "gpu" => Some(Field::Gpu),
                "mem" => Some(Field::Mem),
                "power" | "w" => Some(Field::Power),
                "net" => Some(Field::Net),
                "disk" | "io" => Some(Field::Disk),
                "threads" | "thr" => Some(Field::Threads),
                _ => None,
            };
            let base = if field == Some(Field::Mem) { 1024.0 } else { 1000.0 };
            let value = word[at + 1..].trim_start_matches('=');
            // While someone is still typing the number, compare against zero.
            let value = if value.is_empty() { Some(0.0) } else { quantity(value, base) };
            if let (Some(field), Some(value)) = (field, value) {
                return Test::Number { field, greater: word.as_bytes()[at] == b'>', value };
            }
        }
        match word.split_once(':') {
            Some(("user" | "u", v)) => Test::User(v.to_lowercase()),
            Some(("name" | "n", v)) => Test::Name(v.to_lowercase()),
            Some(("pid" | "p", v)) if v.parse::<i32>().is_ok() => Test::Pid(v.parse().unwrap_or(0)),
            _ => Test::Any(word.to_lowercase()),
        }
    }

    fn matches(&self, p: &Proc, cores: f32) -> bool {
        match self {
            Test::Any(s) => {
                contains(&p.info.name, s)
                    || contains(&p.info.args, s)
                    || contains(&p.info.user, s)
                    || p.pid.to_string() == *s
            }
            Test::Name(s) => contains(&p.info.name, s),
            Test::User(s) => contains(&p.info.user, s),
            Test::Pid(n) => p.pid == *n,
            Test::Number { field, greater, value } => {
                let v = match field {
                    Field::Cpu => (p.cpu / cores) as f64,
                    Field::Gpu => p.gpu as f64,
                    Field::Mem => p.mem as f64,
                    Field::Power => p.watts.unwrap_or(0.0) as f64,
                    Field::Net => p.net_rx + p.net_tx,
                    Field::Disk => p.disk_read + p.disk_write,
                    Field::Threads => p.threads as f64,
                };
                if *greater { v > *value } else { v < *value }
            }
        }
    }
}

/// `10`, `1.5g`, `200k`.
fn quantity(s: &str, base: f64) -> Option<f64> {
    let s = s.trim_end_matches(['b', 'B']);
    let (num, power) = match s.chars().last()?.to_ascii_lowercase() {
        'k' => (&s[..s.len() - 1], 1),
        'm' => (&s[..s.len() - 1], 2),
        'g' => (&s[..s.len() - 1], 3),
        't' => (&s[..s.len() - 1], 4),
        _ => (s, 0),
    };
    Some(num.parse::<f64>().ok()? * base.powi(power))
}

/// Case-insensitive substring search; `needle` is already lowercase.
fn contains(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle.as_bytes());
        return h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ProcInfo;
    use std::sync::Arc;

    fn proc() -> Proc {
        Proc {
            pid: 42,
            cpu: 12.5,
            mem: 2 << 30,
            info: Arc::new(ProcInfo {
                name: "WindowServer".into(),
                args: "/usr/bin/WindowServer -daemon".into(),
                user: "_windowserver".into(),
                ..ProcInfo::default()
            }),
            ..Proc::default()
        }
    }

    #[test]
    fn terms() {
        let p = proc();
        for yes in [
            "",
            "window",
            "WINDOW",
            "42",
            "pid:42",
            "-daemon",
            "user:_win",
            "name:server",
            "cpu>10",
            "cpu>=10",
            "mem>1.5g",
            "mem<3G",
            "window cpu>1",
            "!chrome",
            "gpu<1",
            "cpu>",
        ] {
            assert!(Filter::parse(yes).matches(&p, 1.0), "{yes}");
        }
        for no in [
            "chrome",
            "4",
            "pid:4",
            "cpu>50",
            "mem>2g",
            "!window",
            "window gpu>0",
            "user:root",
            "name:daemon",
        ] {
            assert!(!Filter::parse(no).matches(&p, 1.0), "{no}");
        }
        assert!(Filter::parse("  ! ").is_empty());
        let most = Filter::parse(&format!("cpu>{}", p.cpu * 0.9));
        assert!(most.matches(&p, 1.0) && !most.matches(&p, 10.0));
    }

    #[test]
    fn odd_input_is_plain_text() {
        assert_eq!(Filter::parse("foo>3").terms[0].test, Test::Any("foo>3".into()));
        assert_eq!(Filter::parse("cpu>x").terms[0].test, Test::Any("cpu>x".into()));
        assert_eq!(Filter::parse("pid:x").terms[0].test, Test::Any("pid:x".into()));
        assert!(contains("Größe", "größ"));
    }
}
