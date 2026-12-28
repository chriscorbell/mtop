//! Things mtop can do to a process.

use std::io;

/// Signals offered in the menu, most useful first.
pub const SIGNALS: &[(i32, &str, &str)] = &[
    (libc::SIGTERM, "TERM", "ask it to quit"),
    (libc::SIGKILL, "KILL", "stop it now, unsaved work is lost"),
    (libc::SIGINT, "INT", "same as Ctrl-C"),
    (libc::SIGHUP, "HUP", "hang up, often reloads settings"),
    (libc::SIGQUIT, "QUIT", "quit with a crash report"),
    (libc::SIGSTOP, "STOP", "freeze"),
    (libc::SIGCONT, "CONT", "resume after STOP"),
    (libc::SIGUSR1, "USR1", "defined by the program"),
    (libc::SIGUSR2, "USR2", "defined by the program"),
];

/// `kill` treats 0 and negative numbers as groups of processes, and nothing
/// good comes from signaling launchd.
fn check(pid: i32) -> io::Result<()> {
    if pid > 1 { Ok(()) } else { Err(io::Error::other("macOS needs this process")) }
}

fn result(r: i32) -> io::Result<()> {
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

pub fn signal(pid: i32, sig: i32) -> io::Result<()> {
    check(pid)?;
    result(unsafe { libc::kill(pid, sig) })
}

pub fn renice(pid: i32, nice: i32) -> io::Result<()> {
    check(pid)?;
    result(unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, nice) })
}

/// macOS can push a process into the background band, where it runs on the
/// slower cores at low clocks and its disk and network traffic yields to
/// everything else. This is what `taskpolicy -b` does.
#[cfg(target_os = "macos")]
mod background {
    const PRIO_DARWIN_PROCESS: i32 = 4;
    const PRIO_DARWIN_BG: i32 = 0x1000;

    pub fn get(pid: i32) -> bool {
        unsafe { libc::getpriority(PRIO_DARWIN_PROCESS, pid as libc::id_t) == 1 }
    }

    pub fn set(pid: i32, on: bool) -> std::io::Result<()> {
        super::check(pid)?;
        let v = if on { PRIO_DARWIN_BG } else { 0 };
        super::result(unsafe { libc::setpriority(PRIO_DARWIN_PROCESS, pid as libc::id_t, v) })
    }
}

#[cfg(not(target_os = "macos"))]
mod background {
    pub fn get(_: i32) -> bool {
        false
    }
    pub fn set(_: i32, _: bool) -> std::io::Result<()> {
        Err(std::io::Error::other("only on macOS"))
    }
}

pub use background::{get as in_background, set as set_background};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_signals_groups_or_launchd() {
        for pid in [1, 0, -1, -500] {
            assert!(signal(pid, 0).is_err());
            assert!(renice(pid, 0).is_err());
        }
        // Signal 0 only checks that the process exists.
        assert!(signal(std::process::id() as i32, 0).is_ok());
    }
}
