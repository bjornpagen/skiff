//! Non-blocking close-on-exec wake pipe for polling threads (`capture` and `desktop`).
//!
//! Each polling thread owns its own [`Wake`] instance so waking one thread never steals
//! wake events from another.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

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

/// Blocks until one of `w` is readable or `timeout` elapses (allocation-free `ppoll`).
#[cfg(target_os = "linux")]
pub fn wait_any<const N: usize>(
    w: [Waitable<'_>; N],
    timeout: Option<std::time::Duration>,
) -> nix::Result<()> {
    use nix::poll::{PollFd, PollFlags};
    let mut p = w.map(|fd| PollFd::new(fd, PollFlags::POLLIN));
    match nix::poll::ppoll(
        &mut p,
        timeout.map(nix::sys::time::TimeSpec::from_duration),
        None,
    ) {
        Ok(_) | Err(nix::errno::Errno::EINTR) => Ok(()),
        Err(e) => Err(e),
    }
}
