//! `skiff attach`: connects to `$RUNTIME/control`, writes varint-framed `Opening::Join`
//! itself, and only then splices viewer bytes.
//!
//! Because `skiff attach` owns `Opening::Join`, remote viewers speak pure `Down`/`Up`
//! from byte 0 and can never issue local queries (`stats`, `screenshot`, `open`).
//!
//! Supports two transport modes ([`Mode`]):
//! - [`Mode::Stdio`]: single viewer on stdin/stdout (`ssh ... skiff attach`).
//! - [`Mode::Accept`]: persistent systemd socket-activated acceptor (`Accept=no`,
//!   `LISTEN_FDS=1`, fd 3) that accepts viewer connections in one resident process with
//!   zero per-connection fork, exec, or mount-namespace overhead.

use crate::protocol::{Opening, WireMessage as _};
use std::future::Future;
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;

/// How `skiff attach` receives viewer control connections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// One viewer control stream on stdin/stdout (`ssh ... skiff attach`).
    Stdio,
    /// Persistent socket-activated acceptor (`Accept=no`, systemd `LISTEN_FDS=1` on fd 3).
    Accept,
}

/// First file descriptor passed by systemd socket activation (`SD_LISTEN_FDS_START`).
const SD_LISTEN_FDS_START: libc::c_int = 3;

/// Maximum concurrent active viewer splices held by `skiff attach --accept`.
/// The daemon is single-seat and displaces prior viewers immediately, so 16 accommodates
/// reconnect bursts and displacement drains while bounding file descriptor usage.
const MAX_CONCURRENT_ATTACHES: usize = 16;

/// Backoff after a transient `accept` error (e.g. `EMFILE` / `ENFILE`) to avoid busy-spinning.
const ACCEPT_ERR_BACKOFF: Duration = Duration::from_millis(50);

/// Runs `skiff attach` in `mode` against the daemon control socket `control` and exits.
pub fn run(control: &Path, mode: Mode) -> ! {
    match mode {
        Mode::Stdio => run_stdio(control),
        Mode::Accept => run_accept(control),
    }
}

fn run_stdio(control: &Path) -> ! {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("skiff attach: no runtime: {e}");
            std::process::exit(1)
        }
    };
    let result = rt.block_on(async {
        let socket = UnixStream::connect(control).await?;
        attach_over(tokio::io::stdin(), tokio::io::stdout(), socket).await
    });
    match result {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("skiff attach: {}: {e}", control.display());
            std::process::exit(1)
        }
    }
}

fn run_accept(control: &Path) -> ! {
    let std_listener = match adopt_systemd_unix_listener() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("skiff attach --accept: {e}");
            std::process::exit(1)
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("skiff attach --accept: no runtime: {e}");
            std::process::exit(1)
        }
    };
    let result = rt.block_on(async {
        let listener = UnixListener::from_std(std_listener)?;
        serve_listener(listener, control.to_path_buf(), stop_signal()).await;
        Ok::<(), std::io::Error>(())
    });
    match result {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("skiff attach --accept: {e}");
            std::process::exit(1)
        }
    }
}

async fn stop_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let Ok(mut term) = signal(SignalKind::terminate()) else {
        std::future::pending::<()>().await;
        return;
    };
    let Ok(mut int) = signal(SignalKind::interrupt()) else {
        let _ = term.recv().await;
        return;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
}

#[derive(Debug, thiserror::Error)]
enum ActivationError {
    #[error("LISTEN_PID is not set (must be socket-activated with Accept=no)")]
    MissingPid(#[source] std::env::VarError),
    #[error("LISTEN_PID is not a valid PID")]
    InvalidPid(#[source] std::num::ParseIntError),
    #[error("LISTEN_PID={listen_pid} does not match pid {me}")]
    WrongPid { listen_pid: u32, me: u32 },
    #[error("LISTEN_FDS is not set")]
    MissingFds(#[source] std::env::VarError),
    #[error("LISTEN_FDS is not a valid count")]
    InvalidFds(#[source] std::num::ParseIntError),
    #[error("expected LISTEN_FDS=1, got {0}")]
    WrongCount(usize),
    #[error("inherited fd {fd} is not open: {source}")]
    NotOpen {
        fd: libc::c_int,
        source: std::io::Error,
    },
    #[error("failed to set FD_CLOEXEC on fd {fd}: {source}")]
    CloseOnExec {
        fd: libc::c_int,
        source: std::io::Error,
    },
    #[error("inherited fd {fd} is not a socket: {source}")]
    NotSocket {
        fd: libc::c_int,
        source: std::io::Error,
    },
    #[error("inherited fd {fd} has socket type {sock_type}, expected SOCK_STREAM")]
    WrongType {
        fd: libc::c_int,
        sock_type: libc::c_int,
    },
    #[error("getsockname on fd {fd} failed: {source}")]
    SocketName {
        fd: libc::c_int,
        source: std::io::Error,
    },
    #[error("inherited fd {fd} has address family {family}, expected AF_UNIX")]
    WrongFamily {
        fd: libc::c_int,
        family: libc::sa_family_t,
    },
    #[error("failed to set fd {fd} non-blocking: {source}")]
    NonBlocking {
        fd: libc::c_int,
        source: std::io::Error,
    },
}

/// Validates systemd socket activation (`LISTEN_PID` / `LISTEN_FDS=1`) and adopts fd 3
/// as a non-blocking `AF_UNIX` `SOCK_STREAM` listener.
fn adopt_systemd_unix_listener() -> Result<std::os::unix::net::UnixListener, ActivationError> {
    let listen_pid: u32 = std::env::var("LISTEN_PID")
        .map_err(ActivationError::MissingPid)?
        .parse()
        .map_err(ActivationError::InvalidPid)?;
    let me = std::process::id();
    if listen_pid != me {
        return Err(ActivationError::WrongPid { listen_pid, me });
    }
    let listen_fds: usize = std::env::var("LISTEN_FDS")
        .map_err(ActivationError::MissingFds)?
        .parse()
        .map_err(ActivationError::InvalidFds)?;
    if listen_fds != 1 {
        return Err(ActivationError::WrongCount(listen_fds));
    }
    validate_and_adopt_unix_listener_fd(SD_LISTEN_FDS_START)
}

fn validate_and_adopt_unix_listener_fd(
    fd: libc::c_int,
) -> Result<std::os::unix::net::UnixListener, ActivationError> {
    // SAFETY: fcntl(F_GETFD / F_SETFD) only inspects and sets close-on-exec on `fd`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(ActivationError::NotOpen {
            fd,
            source: std::io::Error::last_os_error(),
        });
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(ActivationError::CloseOnExec {
            fd,
            source: std::io::Error::last_os_error(),
        });
    }

    let mut sock_type: libc::c_int = 0;
    let mut sock_type_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `sock_type` and `sock_type_len` are valid writable out-parameters.
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&raw mut sock_type).cast(),
            &raw mut sock_type_len,
        )
    } < 0
    {
        return Err(ActivationError::NotSocket {
            fd,
            source: std::io::Error::last_os_error(),
        });
    }
    if sock_type != libc::SOCK_STREAM {
        return Err(ActivationError::WrongType { fd, sock_type });
    }

    let mut addr: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut addr_len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: `addr` and `addr_len` are valid writable out-parameters.
    if unsafe { libc::getsockname(fd, (&raw mut addr).cast(), &raw mut addr_len) } < 0 {
        return Err(ActivationError::SocketName {
            fd,
            source: std::io::Error::last_os_error(),
        });
    }
    if i32::from(addr.ss_family) != libc::AF_UNIX {
        return Err(ActivationError::WrongFamily {
            fd,
            family: addr.ss_family,
        });
    }

    // SAFETY: fd was validated as an open AF_UNIX SOCK_STREAM listener passed by systemd;
    // transferring ownership into UnixListener closes it cleanly on drop.
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
    listener
        .set_nonblocking(true)
        .map_err(|source| ActivationError::NonBlocking { fd, source })?;
    Ok(listener)
}

#[cfg(test)]
#[test]
fn invalid_inherited_descriptor_keeps_the_os_error() {
    let err = validate_and_adopt_unix_listener_fd(-1).unwrap_err();
    let ActivationError::NotOpen { fd, source } = &err else {
        panic!("unexpected activation error: {err}");
    };
    assert_eq!(*fd, -1);
    assert_eq!(source.raw_os_error(), Some(libc::EBADF));
    assert_eq!(
        err.to_string(),
        format!("inherited fd -1 is not open: {source}")
    );
}

/// Accepts viewer streams on `listener`, connects each to `control`, writes `Opening::Join`,
/// and splices both directions concurrently until `shutdown` resolves.
pub(crate) async fn serve_listener(
    listener: UnixListener,
    control: PathBuf,
    shutdown: impl Future<Output = ()>,
) {
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_ATTACHES));
    let control = Arc::new(control);
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            biased;
            () = &mut shutdown => break,
            accepted = listener.accept() => match accepted {
                Ok((peer, _)) => match permits.clone().try_acquire_owned() {
                    Ok(permit) => {
                        let control = control.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            match UnixStream::connect(&*control).await {
                                Ok(daemon) => {
                                    let (peer_read, peer_write) = peer.into_split();
                                    if let Err(e) = attach_over(peer_read, peer_write, daemon).await {
                                        eprintln!("skiff attach --accept: relay failed: {:?}", e.kind());
                                    }
                                }
                                Err(e) => {
                                    eprintln!("skiff attach --accept: {}: {e}", control.display());
                                }
                            }
                        });
                    }
                    Err(_) => {
                        eprintln!("skiff attach --accept: concurrency cap reached; closing stream");
                        drop(peer);
                    }
                },
                Err(e) => {
                    eprintln!("skiff attach --accept: accept failed: {e}");
                    tokio::time::sleep(ACCEPT_ERR_BACKOFF).await;
                }
            }
        }
    }
}

/// Writes varint-framed `Opening::Join` onto `socket`, then splices `input`/`output`.
pub(crate) async fn attach_over(
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin,
    mut socket: UnixStream,
) -> std::io::Result<()> {
    let join = Opening::Join
        .encode_framed()
        .expect("Opening::Join always fits within MAX_MESSAGE");
    socket.write_all(&join).await?;
    pipe(input, output, socket).await
}

/// Copies `input -> socket` and `socket -> output` until the daemon closes the socket.
async fn pipe(
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    socket: UnixStream,
) -> std::io::Result<()> {
    let (mut from_daemon, mut to_daemon) = socket.into_split();
    let up = async {
        tokio::io::copy(&mut input, &mut to_daemon).await?;
        to_daemon.shutdown().await
    };
    let down = async {
        tokio::io::copy(&mut from_daemon, &mut output).await?;
        output.flush().await
    };
    tokio::pin!(down);
    tokio::select! {
        r = &mut down => return r,
        r = up => r?,
    }
    down.await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{decode_framed_slice, Down, Ended, Framer};
    use crate::seat::Desk;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn attach_writes_opening_join_before_splicing_both_ways() {
        let (daemon, theirs) = UnixStream::pair().unwrap();
        let (relay_in, mut relay_writes) = tokio::io::duplex(1 << 16);
        let (mut relay_reads, relay_out) = tokio::io::duplex(1 << 16);
        let piped = tokio::spawn(attach_over(relay_in, relay_out, theirs));

        let up: Vec<u8> = (0..10_000u32).map(|i| (i * 7 + i / 300) as u8).collect();
        let down: Vec<u8> = (0..8_000u32).map(|i| (i * 13 + i / 77) as u8).collect();
        let (mut d_read, mut d_write) = daemon.into_split();
        let to_relay = down.clone();
        let daemon_side = tokio::spawn(async move {
            d_write.write_all(&to_relay).await.unwrap();
            let mut got = Vec::new();
            d_read.read_to_end(&mut got).await.unwrap();
            drop(d_write);
            got
        });

        relay_writes.write_all(&up).await.unwrap();
        drop(relay_writes);

        let mut got_down = Vec::new();
        relay_reads.read_to_end(&mut got_down).await.unwrap();
        assert_eq!(got_down, down);

        let daemon_got = daemon_side.await.unwrap();
        let (opening_bytes, rest) = decode_framed_slice(&daemon_got).unwrap();
        assert_eq!(Opening::decode(opening_bytes).unwrap(), Opening::Join);
        assert_eq!(rest, up.as_slice());

        piped.await.unwrap().unwrap();
    }

    async fn read_down(stream: &mut UnixStream, framer: &mut Framer) -> Option<Down> {
        loop {
            if let Some(payload) = framer.next_frame().unwrap() {
                return Some(Down::decode(payload).unwrap());
            }
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            if n == 0 {
                return None;
            }
            framer.push(&buf[..n]);
        }
    }

    #[tokio::test]
    async fn accept_mode_serves_multiple_displacing_viewers_and_survives_unavailable_daemon() {
        let dir = std::env::temp_dir().join(format!("skiff-aa-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let door_path = dir.join("d");
        let control_path = dir.join("c");

        let door_listener = UnixListener::bind(&door_path).unwrap();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let acceptor = tokio::spawn(serve_listener(door_listener, control_path.clone(), async {
            let _ = stop_rx.await;
        }));

        // 1. Before the daemon binds `control`, a viewer stream closes cleanly without killing the acceptor.
        let mut early = UnixStream::connect(&door_path).await.unwrap();
        let mut buf = [0u8; 16];
        assert_eq!(early.read(&mut buf).await.unwrap(), 0);

        // 2. Start daemon control listener on `control_path`.
        let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
        let control_listener = UnixListener::bind(&control_path).unwrap();
        let control_task = tokio::spawn(super::super::control::serve(control_listener, desk));

        // 3. First viewer connects through the persistent door -> gets Down::Open with zero fork.
        let mut v1 = UnixStream::connect(&door_path).await.unwrap();
        let mut f1 = Framer::new();
        let Some(Down::Open(open1)) = read_down(&mut v1, &mut f1).await else {
            panic!("viewer 1 expected Down::Open");
        };

        // 4. Second viewer connects through the same door -> displaces viewer 1 cleanly.
        let mut v2 = UnixStream::connect(&door_path).await.unwrap();
        let mut f2 = Framer::new();
        let Some(Down::Open(open2)) = read_down(&mut v2, &mut f2).await else {
            panic!("viewer 2 expected Down::Open");
        };
        assert_ne!(open1.capability, open2.capability);
        assert_eq!(
            read_down(&mut v1, &mut f1).await,
            Some(Down::Ended(Ended::Displaced))
        );
        assert_eq!(read_down(&mut v1, &mut f1).await, None);

        drop(v2);
        let _ = stop_tx.send(());
        acceptor.await.unwrap();
        control_task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
