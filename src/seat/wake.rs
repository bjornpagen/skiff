//! Non-blocking close-on-exec wake pipe for polling threads (`capture` and `desktop`).
//!
//! Each polling thread owns its own [`Wake`] instance so waking one thread never steals
//! wake events from another.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::Duration;

/// A file descriptor suitable for polling in [`wait_any`].
pub type Waitable<'a> = BorrowedFd<'a>;

/// Non-blocking, close-on-exec pipe for waking a thread blocked in `poll`/`ppoll`.
pub struct Wake {
    r: OwnedFd,
    w: OwnedFd,
}

/// Creates a non-blocking, close-on-exec pipe (works identically on Linux and macOS).
pub fn wake_pipe() -> nix::Result<(OwnedFd, OwnedFd)> {
    use nix::fcntl::{fcntl, FcntlArg, FdFlag, OFlag};
    let (r, w) = nix::unistd::pipe()?;
    for fd in [&r, &w] {
        fcntl(fd, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
        fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
    }
    Ok((r, w))
}

impl Wake {
    pub fn new() -> std::io::Result<Self> {
        let (r, w) = wake_pipe()?;
        Ok(Self { r, w })
    }

    /// Signals the polling thread (non-blocking; a full pipe already holds a wake).
    pub fn signal(&self) {
        match nix::unistd::write(&self.w, &[1u8]) {
            Ok(_) | Err(nix::errno::Errno::EAGAIN) => {}
            Err(e) => log::error!("a wake not given: {e}"),
        }
    }

    /// Drains all pending wake bytes before re-reading shared state.
    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        while matches!(nix::unistd::read(&self.r, &mut buf), Ok(n) if n > 0) {}
    }

    /// Returns the readable end for polling.
    pub fn waitable(&self) -> Waitable<'_> {
        self.r.as_fd()
    }
}

/// Blocks until one of `w` is readable or `timeout` elapses (allocation-free `ppoll` on
/// Linux; sub-millisecond `kqueue` with `timespec` on macOS).
#[cfg_attr(not(test), allow(dead_code))]
pub fn wait_any<const N: usize>(
    w: [Waitable<'_>; N],
    timeout: Option<Duration>,
) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use nix::poll::{PollFd, PollFlags};
        let mut p = w.map(|fd| PollFd::new(fd, PollFlags::POLLIN));
        match nix::poll::ppoll(
            &mut p,
            timeout.map(nix::sys::time::TimeSpec::from_duration),
            None,
        ) {
            Ok(_) | Err(nix::errno::Errno::EINTR) => Ok(()),
            Err(e) => Err(std::io::Error::from(e)),
        }
    }
    #[cfg(target_os = "macos")]
    {
        wait_slice(&w, timeout)
    }
}

/// Blocks until any descriptor in `fds` is readable or `timeout` elapses.
///
/// Uses `ppoll` on Linux and `kqueue` (`timespec`) on macOS for sub-millisecond 120 Hz pacing.
pub fn wait_slice(fds: &[Waitable<'_>], timeout: Option<Duration>) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use nix::poll::{PollFd, PollFlags};
        match fds {
            [] => wait_any([], timeout),
            [a] => wait_any([*a], timeout),
            [a, b] => wait_any([*a, *b], timeout),
            [a, b, c] => wait_any([*a, *b, *c], timeout),
            [a, b, c, d] => wait_any([*a, *b, *c, *d], timeout),
            many => {
                let mut p: Vec<PollFd<'_>> = many
                    .iter()
                    .map(|&fd| PollFd::new(fd, PollFlags::POLLIN))
                    .collect();
                match nix::poll::ppoll(
                    &mut p,
                    timeout.map(nix::sys::time::TimeSpec::from_duration),
                    None,
                ) {
                    Ok(_) | Err(nix::errno::Errno::EINTR) => Ok(()),
                    Err(e) => Err(std::io::Error::from(e)),
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::{AsRawFd, FromRawFd};

        // SAFETY: kqueue() takes no pointers and returns a new fd or -1 on error.
        let raw_kq = unsafe { libc::kqueue() };
        if raw_kq < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: raw_kq is a freshly opened unique fd owned by this function.
        let kq = unsafe { OwnedFd::from_raw_fd(raw_kq) };
        let _ = nix::fcntl::fcntl(
            &kq,
            nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
        );

        let make_ev = |fd: Waitable<'_>| libc::kevent {
            ident: fd.as_raw_fd() as libc::uintptr_t,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };

        let ts = timeout.map(|d| libc::timespec {
            tv_sec: d.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
            tv_nsec: d.subsec_nanos() as libc::c_long,
        });
        let ts_ptr = ts
            .as_ref()
            .map_or(std::ptr::null(), |t| t as *const libc::timespec);

        let mut stack = [libc::kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        }; 8];
        let heap: Vec<libc::kevent>;
        let changes: &[libc::kevent] = if fds.len() <= stack.len() {
            for (slot, &fd) in stack.iter_mut().zip(fds.iter()) {
                *slot = make_ev(fd);
            }
            &stack[..fds.len()]
        } else {
            heap = fds.iter().copied().map(make_ev).collect();
            &heap
        };

        let mut out = libc::kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: `changes` and `out` are valid initialized buffers; `ts_ptr` is either
        // null or points to `ts` alive across the call.
        let rc = unsafe {
            libc::kevent(
                kq.as_raw_fd(),
                changes.as_ptr(),
                changes.len() as libc::c_int,
                &mut out,
                1,
                ts_ptr,
            )
        };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                return Ok(());
            }
            return Err(err);
        }
        if rc > 0 && (out.flags & libc::EV_ERROR) != 0 && out.data != 0 {
            return Err(std::io::Error::from_raw_os_error(out.data as i32));
        }
        Ok(())
    }
}
