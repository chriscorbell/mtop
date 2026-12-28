//! Raw mode, signals and waiting for input.

use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

const ENTER: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?2004h";
const LEAVE: &[u8] = b"\x1b[?1002l\x1b[?1006l\x1b[?1000l\x1b[?2004l\x1b[?7h\x1b[?25h\x1b[0m\x1b[?1049l";
const MOUSE_ON: &[u8] = b"\x1b[?1000h\x1b[?1006h";
const ASK_BACKGROUND: &[u8] = b"\x1b]11;?\x07";

static ACTIVE: AtomicBool = AtomicBool::new(false);
static RESIZED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);
static CONTINUED: AtomicBool = AtomicBool::new(false);
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);
static mut SAVED: Option<libc::termios> = None;

pub struct Tty {
    wake_read: OwnedFd,
    wake_write: OwnedFd,
    mouse: bool,
}

/// Lets another thread interrupt `Tty::wait`.
pub struct Waker(OwnedFd);

impl Waker {
    pub fn wake(&self) {
        // A full pipe already guarantees a wakeup.
        unsafe { libc::write(self.0.as_raw_fd(), c"w".as_ptr().cast(), 1) };
    }
}

#[derive(Default, Debug)]
pub struct Woken {
    pub input: bool,
    pub resized: bool,
    pub quit: bool,
    /// Back from a suspend; the screen needs setting up again.
    pub continued: bool,
}

extern "C" fn on_signal(sig: libc::c_int) {
    match sig {
        libc::SIGWINCH => &RESIZED,
        libc::SIGCONT => &CONTINUED,
        _ => &QUIT,
    }
    .store(true, Ordering::Relaxed);
    unsafe { libc::write(WAKE_FD.load(Ordering::Relaxed), c"s".as_ptr().cast(), 1) };
}

impl Tty {
    /// Take over the terminal. It is given back when the `Tty` is dropped, or
    /// if the program panics.
    pub fn open(mouse: bool, ask_background: bool) -> io::Result<Tty> {
        let mut fds = [0; 2];
        let (wake_read, wake_write) = unsafe {
            if libc::pipe(fds.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            for fd in fds {
                libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
        };
        WAKE_FD.store(wake_write.as_raw_fd(), Ordering::Relaxed);
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) != 0 {
                return Err(io::Error::last_os_error());
            }
            SAVED = Some(t);
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as *const () as usize;
            sa.sa_flags = libc::SA_RESTART;
            for sig in [libc::SIGWINCH, libc::SIGCONT, libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
                libc::sigaction(sig, &sa, std::ptr::null_mut());
            }
        }
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            default_hook(info);
        }));
        let tty = Tty { wake_read, wake_write, mouse };
        tty.enter()?;
        if ask_background {
            tty.write(ASK_BACKGROUND)?;
        }
        Ok(tty)
    }

    pub fn enter(&self) -> io::Result<()> {
        unsafe {
            #[allow(static_mut_refs)]
            let Some(saved) = SAVED else { return Ok(()) };
            let mut raw = saved;
            libc::cfmakeraw(&mut raw);
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        ACTIVE.store(true, Ordering::Relaxed);
        self.write(ENTER)?;
        if self.mouse { self.write(MOUSE_ON) } else { Ok(()) }
    }

    /// Stop like any other program does on Ctrl-Z.
    pub fn suspend(&self) {
        restore();
        unsafe { libc::raise(libc::SIGSTOP) };
    }

    pub fn waker(&self) -> io::Result<Waker> {
        Ok(Waker(self.wake_write.try_clone()?))
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    }

    pub fn size(&self) -> (u16, u16) {
        size()
    }

    /// Sleep until there is input, a signal, a wake-up, or the timeout.
    pub fn wait(&self, timeout: Option<Duration>) -> Woken {
        let wake = self.wake_read.as_raw_fd();
        // select rather than poll: macOS can't poll terminals opened as /dev/tty.
        let input = unsafe {
            let mut set: libc::fd_set = std::mem::zeroed();
            libc::FD_SET(libc::STDIN_FILENO, &mut set);
            libc::FD_SET(wake, &mut set);
            let mut tv =
                timeout.map(|d| libc::timeval { tv_sec: d.as_secs() as _, tv_usec: d.subsec_micros() as _ });
            let tv = tv.as_mut().map_or(std::ptr::null_mut(), |t| t as *mut _);
            let n = libc::select(wake + 1, &mut set, std::ptr::null_mut(), std::ptr::null_mut(), tv);
            if n > 0 && libc::FD_ISSET(wake, &set) {
                let mut sink = [0u8; 64];
                while libc::read(wake, sink.as_mut_ptr().cast(), sink.len()) > 0 {}
            }
            n > 0 && libc::FD_ISSET(libc::STDIN_FILENO, &set)
        };
        Woken {
            input,
            resized: RESIZED.swap(false, Ordering::Relaxed),
            quit: QUIT.swap(false, Ordering::Relaxed),
            continued: CONTINUED.swap(false, Ordering::Relaxed),
        }
    }

    /// Read what's available. `None` once the terminal is gone.
    pub fn read<'a>(&self, buf: &'a mut [u8]) -> Option<&'a [u8]> {
        let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            Some(&buf[..n as usize])
        } else if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            Some(&[])
        } else {
            None
        }
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        restore();
    }
}

fn restore() {
    if !ACTIVE.swap(false, Ordering::Relaxed) {
        return;
    }
    let mut out = io::stdout().lock();
    let _ = out.write_all(LEAVE);
    let _ = out.flush();
    unsafe {
        #[allow(static_mut_refs)]
        if let Some(t) = &SAVED {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, t);
        }
    }
}

pub fn size() -> (u16, u16) {
    for fd in [libc::STDOUT_FILENO, libc::STDIN_FILENO] as [RawFd; 2] {
        unsafe {
            let mut ws: libc::winsize = std::mem::zeroed();
            if libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
                return (ws.ws_col, ws.ws_row);
            }
        }
    }
    (80, 24)
}

pub fn is_tty() -> bool {
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 && libc::isatty(libc::STDOUT_FILENO) == 1 }
}
