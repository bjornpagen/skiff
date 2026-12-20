//! Per-WebSocket relay session: zero-copy transport between the browser page, the
//! `ssh ... skiff attach` control stream, and the optional video lane socket.
//!
//! - Control stream (`Down` / `Up`, including `Down::Audio`, `Down::AudioStatus`,
//!   `Down::MicStatus`, `Up::Audio`, `Up::Mic`, `Up::MicPacket`) NEVER blocks on video's
//!   1-frame gate.
//! - Outbound `to_daemon` writes run on a bounded writer task so a 16 MiB `Up::Selection`
//!   can never deadlock bidirectional SSH pipes while `control` stdout keeps draining.
//! - `tokio::select! { biased; ... }` strictly prioritizes control delivery ahead of lane EOF
//!   so `Down::Open`, `Down::LaneAttached`, and `Down::Ended` are never dropped on lane close.
//! - Stale `Up::Took` arriving after lane close or with a mismatched version is forwarded to
//!   the daemon without failing the session.

use super::envelope::{self, DownKind, PageFrame};
use super::lane::{Door, Lane, LaneOpenError, Socket, Socketed, READ_BUF};
use super::ssh::{self, ControlError};
use super::ws::{self, Page};
use crate::protocol::{write_framed_bytes, Framer, RelayEnded};
use axum::extract::ws::{Message, WebSocket};
use futures_util::{Stream, StreamExt};
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, Semaphore};

/// Bounded queue depth between the WebSocket reader loop and the `to_daemon` writer task.
const MAX_UP_QUEUE: usize = 8;

/// Shared relay configuration for every incoming WebSocket session.
pub struct Config {
    pub lane: Socket,
    pub ssh: ssh::Destination,
    pub daemon: ssh::Daemon,
    pub ws_permits: Arc<Semaphore>,
}

impl Config {
    pub fn new(lane: Socket, ssh: ssh::Destination, daemon: ssh::Daemon) -> Self {
        Self {
            lane,
            ssh,
            daemon,
            ws_permits: Arc::new(Semaphore::new(ws::MAX_CONCURRENT_SESSIONS)),
        }
    }
}

/// Whether the control stream has delivered its first `Down` message yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStage {
    /// No `Down` message arrived yet; EOF classifies ssh failure (`NoDoor` vs `Ssh`).
    Unopened,
    /// At least one `Down` message arrived; unexpected EOF without `Down::Ended` is `ControlEnded`.
    Opened,
}

impl ControlStage {
    pub fn stream(self) -> &'static str {
        match self {
            Self::Unopened => "ssh",
            Self::Opened => "control stream",
        }
    }
}

/// Inbound daemon control stream abstraction (`SshControl` in production; mockable in tests).
pub trait Control {
    fn read(&mut self, buf: &mut [u8]) -> impl Future<Output = std::io::Result<usize>> + Send;
    fn on_eof(&mut self, stage: ControlStage) -> impl Future<Output = ControlError> + Send;
    fn on_write_error(
        &mut self,
        stage: ControlStage,
        err: std::io::Error,
    ) -> impl Future<Output = ControlError> + Send;
}

/// Keep the cause until the final log and ToPage::Ended conversion. Only
/// the wire format applies the Failure length limit and SSH exit policy.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("{1}")]
    Control(ControlStage, #[source] ControlError),
    #[error("{0}")]
    Lane(#[from] LaneOpenError),
    #[error("{0}: {1}")]
    Malformed(&'static str, #[source] envelope::EnvelopeError),
    #[error("text WebSocket messages are not allowed")]
    Text,
}

impl RelayError {
    pub fn wire(&self) -> RelayEnded {
        let detail = || ws::failure(self.to_string());
        match self {
            Self::Control(ControlStage::Unopened, ControlError::Exited { status, .. })
                if ssh::Unopened::of(*status) == ssh::Unopened::NoDoor =>
            {
                RelayEnded::NoDoor
            }
            Self::Control(ControlStage::Unopened, _) => RelayEnded::Ssh(detail()),
            Self::Control(ControlStage::Opened, _) => RelayEnded::ControlEnded(detail()),
            Self::Lane(
                LaneOpenError::Connect(_) | LaneOpenError::Write(_) | LaneOpenError::Timeout(_),
            ) => RelayEnded::LaneRefused(detail()),
            Self::Lane(LaneOpenError::AlreadyOpen | LaneOpenError::Framing(_))
            | Self::Malformed(..)
            | Self::Text => RelayEnded::Malformed(detail()),
        }
    }
}

/// Why a relay session terminated.
#[derive(Debug, thiserror::Error)]
pub enum SessionEnd {
    #[error("page closed WebSocket")]
    PageClosed,
    #[error("page WebSocket failed: {0}")]
    PageLost(#[source] axum::Error),
    #[error("daemon ended session")]
    DaemonEnded,
    #[error("{}", Diagnostic(.0.wire()))]
    Relay(#[source] RelayError),
}

struct Diagnostic(RelayEnded);

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            RelayEnded::NoDoor => write!(f, "ssh has no active master connection (no door)"),
            RelayEnded::Ssh(why) => write!(f, "ssh failed: {}", why.detail()),
            RelayEnded::ControlEnded(why) => write!(f, "control stream ended: {}", why.detail()),
            RelayEnded::LaneRefused(why) => write!(f, "lane refused: {}", why.detail()),
            RelayEnded::Malformed(why) => write!(f, "malformed message: {}", why.detail()),
        }
    }
}

/// Runs one production WebSocket session by spawning `ssh ... skiff attach [--runtime=DIR]`.
pub async fn run(socket: WebSocket, cfg: Arc<Config>) {
    let (mut page, from_page) = socket.split();
    let end = match ssh::attach(&cfg.ssh, &cfg.daemon) {
        Ok((control, to_daemon)) => {
            converse(
                Socketed(&cfg.lane),
                control,
                to_daemon,
                from_page,
                &mut page,
            )
            .await
        }
        Err(e) => SessionEnd::Relay(RelayError::Control(
            ControlStage::Unopened,
            ControlError::Start(e),
        )),
    };
    finish(&mut page, end).await;
}

/// Runs one WebSocket session against injected `door`, `control`, and `to_daemon` streams.
#[cfg(test)]
pub async fn run_with<D, C, W>(socket: WebSocket, door: D, control: C, to_daemon: W) -> SessionEnd
where
    D: Door,
    C: Control,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (mut page, from_page) = socket.split();
    let end = converse(door, control, to_daemon, from_page, &mut page).await;
    finish(&mut page, end).await
}

fn malformed(context: &'static str, err: impl Into<envelope::EnvelopeError>) -> SessionEnd {
    SessionEnd::Relay(RelayError::Malformed(context, err.into()))
}

/// Flushes final `ToPage::Ended` (when relay-initiated) and WebSocket Close frame.
async fn finish(page: &mut impl Page, end: SessionEnd) -> SessionEnd {
    log::info!("session ended: {end}");
    match &end {
        SessionEnd::PageClosed | SessionEnd::PageLost(_) => {}
        SessionEnd::DaemonEnded => {
            if page.send(Message::Close(None)).await.is_err() {
                log::debug!("page disconnected before close frame completed");
            }
        }
        SessionEnd::Relay(why) => {
            let encoded = envelope::encode_relay_ended(why.wire());
            if page.send(Message::Binary(encoded)).await.is_ok()
                && page.send(Message::Close(None)).await.is_err()
            {
                log::debug!("page disconnected before close frame completed");
            }
        }
    }
    end
}

struct ScrubbingFramer(Framer);

impl Drop for ScrubbingFramer {
    fn drop(&mut self) {
        self.0.scrub();
    }
}

struct WriterGuard(tokio::task::JoinHandle<()>);

impl Drop for WriterGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Drains all complete `Down` frames buffered in `framer` to `page` with highest priority,
/// scrubbing `Down::Open` capability bytes from `framer` immediately after framing.
async fn drain_control(
    framer: &mut Framer,
    stage: &mut ControlStage,
    page: &mut impl Page,
) -> Result<(), SessionEnd> {
    loop {
        let (kind, wrapped) = {
            let Some(raw_down) = framer
                .next_frame()
                .map_err(|e| malformed("control framing", e))?
            else {
                return Ok(());
            };
            let kind =
                envelope::inspect_down(raw_down).map_err(|e| malformed("control message", e))?;
            let wrapped = envelope::wrap_to_page_down(raw_down)
                .map_err(|e| malformed("control message", e))?;
            (kind, wrapped)
        };
        if kind == DownKind::Open {
            framer.scrub_consumed();
        }
        *stage = ControlStage::Opened;
        page.send(Message::Binary(wrapped)).await?;
        match kind {
            DownKind::Ended => return Err(SessionEnd::DaemonEnded),
            DownKind::Open | DownKind::Other => {}
        }
    }
}

/// Runs the core multiplexed relay event loop until the session terminates.
pub async fn converse<D, C, W, F, P>(
    door: D,
    mut control: C,
    mut to_daemon: W,
    mut from_page: F,
    page: &mut P,
) -> SessionEnd
where
    D: Door,
    C: Control,
    W: AsyncWrite + Unpin + Send + 'static,
    F: Stream<Item = Result<Message, axum::Error>> + Unpin,
    P: Page,
{
    let mut control_framer = ScrubbingFramer(Framer::new());
    let mut control_buf = vec![0u8; READ_BUF];
    let mut stage = ControlStage::Unopened;
    let mut lane: Lane<D::Stream> = Lane::Closed;

    // Decouple `to_daemon` writes from the main select loop so a 16 MiB `Up::Selection`
    // can never deadlock bidirectional SSH pipes while `control` stdout is draining.
    let (up_tx, mut up_rx) = mpsc::channel::<Vec<u8>>(MAX_UP_QUEUE);
    let (write_err_tx, mut write_err_rx) = oneshot::channel::<std::io::Error>();
    let _writer = WriterGuard(tokio::spawn(async move {
        while let Some(buf) = up_rx.recv().await {
            if let Err(e) = to_daemon.write_all(&buf).await {
                let _ = write_err_tx.send(e);
                return;
            }
            if up_rx.is_empty() {
                if let Err(e) = to_daemon.flush().await {
                    let _ = write_err_tx.send(e);
                    return;
                }
            }
        }
        let _ = to_daemon.shutdown().await;
    }));
    let mut pending_up: Option<(Vec<u8>, Option<u32>)> = None;

    loop {
        if let Err(end) = drain_control(&mut control_framer.0, &mut stage, page).await {
            return end;
        }
        match lane.next_frame() {
            Ok(Some(frame)) => {
                if let Err(end) = page.send(Message::Binary(frame)).await {
                    return end;
                }
            }
            Ok(None) => {}
            Err(e) => return malformed("lane frame", e),
        }

        tokio::select! {
            biased;

            read = control.read(&mut control_buf) => match read {
                Ok(0) => {
                    if let Err(e) = control_framer.0.finish() {
                        return malformed("control stream truncated", e);
                    }
                    return SessionEnd::Relay(RelayError::Control(stage,control.on_eof(stage).await));
                }
                Ok(n) => {
                    control_framer.0.push(&control_buf[..n]);
                    if stage == ControlStage::Unopened {
                        ws::zeroize(&mut control_buf[..n]);
                    }
                }
                Err(e) => return SessionEnd::Relay(RelayError::Control(stage, ControlError::Read {stream:stage.stream(),source:e})),
            },

            err = &mut write_err_rx => {
                let io_err = err.unwrap_or_else(|_| {
                    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "control writer exited")
                });
                return SessionEnd::Relay(RelayError::Control(stage,control.on_write_error(stage, io_err).await));
            }

            permit = up_tx.reserve(), if pending_up.is_some() => match permit {
                Ok(permit) => {
                    let (buf, took) = pending_up.take().expect("pending_up checked is_some");
                    permit.send(buf);
                    if let Some(version) = took {
                        lane.on_took(version);
                    }
                }
                Err(_) => {
                    let io_err = write_err_rx.await.unwrap_or_else(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "control writer closed",
                        )
                    });
                    return SessionEnd::Relay(RelayError::Control(stage,control.on_write_error(stage, io_err).await));
                }
            },

            msg = from_page.next(), if pending_up.is_none() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    let mut was_open_lane = false;
                    let outcome = match envelope::parse_from_page(&bytes) {
                        Ok(PageFrame::Up { raw, took }) => {
                            let mut buf = Vec::with_capacity(raw.len().saturating_add(5));
                            match write_framed_bytes(raw, &mut buf) {
                                Ok(()) => Ok(Some((buf, took))),
                                Err(e) => Err(malformed("up message", e)),
                            }
                        }
                        Ok(PageFrame::OpenLane { raw }) => {
                            was_open_lane = true;
                            match std::mem::replace(&mut lane, Lane::Closed)
                                .open(door.clone(), raw)
                                .await
                            {
                                Ok(open) => {
                                    lane = open;
                                    Ok(None)
                                }
                                Err(ended) => Err(SessionEnd::Relay(ended.into())),
                            }
                        }
                        Err(e) => Err(malformed("from_page", e)),
                    };
                    if was_open_lane {
                        if let Ok(mut owned) = bytes.try_into_mut() {
                            ws::zeroize(&mut owned);
                        }
                    }
                    match outcome {
                        Ok(Some((buf, took))) => match up_tx.try_send(buf) {
                            Ok(()) => {
                                if let Some(version) = took {
                                    lane.on_took(version);
                                }
                            }
                            Err(mpsc::error::TrySendError::Full(buf)) => {
                                pending_up = Some((buf, took));
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => {
                                let io_err = write_err_rx.await.unwrap_or_else(|_| {
                                    std::io::Error::new(
                                        std::io::ErrorKind::BrokenPipe,
                                        "control writer closed",
                                    )
                                });
                                return SessionEnd::Relay(RelayError::Control(stage,control.on_write_error(stage, io_err).await));
                            }
                        },
                        Ok(None) => {}
                        Err(end) => return end,
                    }
                }
                Some(Ok(Message::Text(_))) => {
                    return SessionEnd::Relay(RelayError::Text);
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => return SessionEnd::PageClosed,
                Some(Err(e)) => return SessionEnd::PageLost(e),
            },

            read = lane.read(), if lane.is_ready() => match read {
                Ok(()) => {}
                Err(why) => {
                    log::debug!("lane ended: {why}");
                    lane.close();
                    let ended = envelope::encode_lane_ended();
                    if let Err(end) = page.send(Message::Binary(ended)).await {
                        return end;
                    }
                }
            },
        }
    }
}
