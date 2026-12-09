//! Per-WebSocket relay session: zero-copy transport between the browser page, the
//! `ssh ... voxl attach` control stream, and the optional video lane socket.
//!
//! - Control stream (`Down` / `Up`, including `Down::Audio`, `Down::AudioStatus`,
//!   `Down::MicStatus`, `Up::Audio`, `Up::Mic`, `Up::MicPacket`) NEVER blocks on video's
//!   1-frame gate.
//! - `tokio::select! { biased; ... }` strictly prioritizes control delivery ahead of lane EOF
//!   so `Down::Open`, `Down::LaneAttached`, and `Down::Ended` are never dropped on lane close.
//! - Stale `Up::Took` arriving after lane close or with a mismatched version is forwarded to
//!   the daemon without failing the session.

use super::envelope::{self, DownKind, PageFrame};
use super::lane::{Door, Lane, Socket, Socketed, READ_BUF};
use super::ssh;
use super::ws::{self, Page};
use crate::protocol::{write_framed_bytes, Framer, RelayEnded};
use axum::extract::ws::{Message, WebSocket};
use futures_util::{Stream, StreamExt};
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use tokio::io::{AsyncWrite, AsyncWriteExt};

/// Shared relay configuration for every incoming WebSocket session.
pub struct Config {
    pub lane: Socket,
    pub ssh: ssh::Destination,
    pub daemon: ssh::Daemon,
}

/// Whether the control stream has delivered its first `Down` message yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStage {
    /// No `Down` message arrived yet; EOF classifies ssh failure (`NoDoor` vs `Ssh`).
    Unopened,
    /// At least one `Down` message arrived; unexpected EOF without `Down::Ended` is `ControlEnded`.
    Opened,
}

/// Inbound daemon control stream abstraction (`SshControl` in production; mockable in tests).
pub trait Control {
    fn read(&mut self, buf: &mut [u8]) -> impl Future<Output = std::io::Result<usize>> + Send;
    fn on_eof(&mut self, stage: ControlStage) -> impl Future<Output = RelayEnded> + Send;
    fn on_read_error(
        &mut self,
        stage: ControlStage,
        err: std::io::Error,
    ) -> impl Future<Output = RelayEnded> + Send;
    fn on_write_error(
        &mut self,
        stage: ControlStage,
        err: std::io::Error,
    ) -> impl Future<Output = RelayEnded> + Send;
}

/// Why a relay session terminated.
#[derive(Debug)]
pub enum SessionEnd {
    /// Browser closed the WebSocket cleanly.
    PageClosed,
    /// Browser WebSocket errored.
    PageLost(axum::Error),
    /// Daemon sent `Down::Ended`, already flushed to the browser before closing.
    DaemonEnded,
    /// Relay ended the session and will send `ToPage::Ended(why)` before closing.
    Relay(RelayEnded),
}

impl fmt::Display for SessionEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionEnd::PageClosed => write!(f, "page closed WebSocket"),
            SessionEnd::PageLost(e) => write!(f, "page WebSocket failed: {e}"),
            SessionEnd::DaemonEnded => write!(f, "daemon ended session"),
            SessionEnd::Relay(RelayEnded::NoDoor) => {
                write!(f, "ssh has no active master connection (no door)")
            }
            SessionEnd::Relay(RelayEnded::Ssh(why)) => write!(f, "ssh failed: {}", why.detail()),
            SessionEnd::Relay(RelayEnded::ControlEnded(why)) => {
                write!(f, "control stream ended: {}", why.detail())
            }
            SessionEnd::Relay(RelayEnded::LaneRefused(why)) => {
                write!(f, "lane refused: {}", why.detail())
            }
            SessionEnd::Relay(RelayEnded::Malformed(why)) => {
                write!(f, "malformed message: {}", why.detail())
            }
        }
    }
}

/// Runs one production WebSocket session by spawning `ssh <dest> voxl attach [--runtime=DIR]`.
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
        Err(e) => SessionEnd::Relay(RelayEnded::Ssh(ws::failure(format!(
            "ssh could not start: {e}"
        )))),
    };
    finish(&mut page, end).await;
}

/// Runs one WebSocket session against injected `door`, `control`, and `to_daemon` streams.
#[cfg(test)]
pub async fn run_with<D, C, W>(socket: WebSocket, door: D, control: C, to_daemon: W) -> SessionEnd
where
    D: Door,
    C: Control,
    W: AsyncWrite + Unpin,
{
    let (mut page, from_page) = socket.split();
    let end = converse(door, control, to_daemon, from_page, &mut page).await;
    finish(&mut page, end).await
}

fn malformed(context: &str, err: impl fmt::Display) -> SessionEnd {
    SessionEnd::Relay(RelayEnded::Malformed(ws::failure(format!(
        "{context}: {err}"
    ))))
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
            let encoded = envelope::encode_relay_ended(why.clone());
            if page.send(Message::Binary(encoded)).await.is_ok()
                && page.send(Message::Close(None)).await.is_err()
            {
                log::debug!("page disconnected before close frame completed");
            }
        }
    }
    end
}

/// Drains all complete `Down` frames buffered in `framer` to `page` with highest priority.
async fn drain_control(
    framer: &mut Framer,
    stage: &mut ControlStage,
    page: &mut impl Page,
) -> Result<(), SessionEnd> {
    while let Some(raw_down) = framer
        .next_frame()
        .map_err(|e| malformed("control framing", e))?
    {
        let kind = envelope::inspect_down(raw_down).map_err(|e| malformed("control message", e))?;
        let wrapped =
            envelope::wrap_to_page_down(raw_down).map_err(|e| malformed("control message", e))?;
        *stage = ControlStage::Opened;
        page.send(Message::Binary(wrapped)).await?;
        match kind {
            DownKind::Ended => return Err(SessionEnd::DaemonEnded),
            DownKind::Open | DownKind::Other => {}
        }
    }
    Ok(())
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
    W: AsyncWrite + Unpin,
    F: Stream<Item = Result<Message, axum::Error>> + Unpin,
    P: Page,
{
    let mut control_framer = Framer::new();
    let mut control_buf = vec![0u8; READ_BUF];
    let mut stage = ControlStage::Unopened;
    let mut lane: Lane<D::Stream> = Lane::Closed;
    let mut up_buf = Vec::new();

    loop {
        if let Err(end) = drain_control(&mut control_framer, &mut stage, page).await {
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
                    if let Err(e) = control_framer.finish() {
                        return malformed("control stream truncated", e);
                    }
                    return SessionEnd::Relay(control.on_eof(stage).await);
                }
                Ok(n) => control_framer.push(&control_buf[..n]),
                Err(e) => return SessionEnd::Relay(control.on_read_error(stage, e).await),
            },

            msg = from_page.next() => match msg {
                Some(Ok(Message::Binary(bytes))) => match envelope::parse_from_page(&bytes) {
                    Ok(PageFrame::Up { raw, took }) => {
                        up_buf.clear();
                        if let Err(e) = write_framed_bytes(raw, &mut up_buf) {
                            return malformed("up message", e);
                        }
                        if let Err(e) = to_daemon.write_all(&up_buf).await {
                            return SessionEnd::Relay(control.on_write_error(stage, e).await);
                        }
                        if up_buf.capacity() > READ_BUF {
                            up_buf.clear();
                            up_buf.shrink_to(READ_BUF);
                        }
                        if let Some(version) = took {
                            lane.on_took(version);
                        }
                    }
                    Ok(PageFrame::OpenLane { raw }) => {
                        lane = match lane.open(door.clone(), raw).await {
                            Ok(open) => open,
                            Err(ended) => return SessionEnd::Relay(ended),
                        };
                    }
                    Err(e) => return malformed("from_page", e),
                },
                Some(Ok(Message::Text(_))) => {
                    return SessionEnd::Relay(RelayEnded::Malformed(ws::failure(
                        "text WebSocket messages are not allowed",
                    )));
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
