//! Control socket acceptor and per-session `Down`/`Up` protobuf loop.
//!
//! Each connection begins with one varint-framed `Opening`:
//! - `Opening::Join` (written by `skiff attach`) takes the single [`Desk`] seat.
//! - `Opening::Stats | Screenshot | Open` receives one `Answer` and closes.
//!
//! On displacement, the old reader exits immediately via `cancel_rx` **without aborting
//! its writer task**, so `Down::Ended(Displaced)` is guaranteed to flush before close.
//! Conversely, if the writer exits first (`ControlSink::Overflowed` or write error), the
//! reader is cancelled immediately and `desk.leave(token)` vacates the seat.

use super::OpeningError;
use crate::event::DesktopInput;
use crate::protocol::{
    Capability, Down, Framer, Opening, Up, WatchState, WireMessage as _, MAX_OPENING, MAX_UP,
};
use crate::seat::{ControlReceiver, Desk, InputRefused, InputState, SeatToken};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::oneshot;

/// Handshake deadline for reading the initial `Opening` frame on `$RUNTIME/control`.
const OPENING_TIMEOUT: Duration = Duration::from_secs(10);

/// Backoff after a transient `accept` error (e.g. `EMFILE` / `ENFILE`) to avoid busy-spinning.
const ACCEPT_ERR_BACKOFF: Duration = Duration::from_millis(50);

/// Accepts control connections on `listener` until the daemon ends.
pub async fn serve(listener: UnixListener, desk: Arc<Desk>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(connection(stream, desk.clone()));
            }
            Err(e) => {
                log::warn!("control accept: {e}");
                tokio::time::sleep(ACCEPT_ERR_BACKOFF).await;
            }
        }
    }
}

/// Handles one control socket connection after checking peer UID (`Peer::Ours`).
pub(super) async fn connection(stream: UnixStream, desk: Arc<Desk>) {
    match super::listen::peer(&stream) {
        super::listen::Peer::Ours => {}
        super::listen::Peer::Theirs(uid) => {
            log::warn!("control connection from uid {uid}, closed unread");
            return;
        }
        super::listen::Peer::Untold(e) => {
            log::warn!("control connection with unknown peer ({e}), closed unread");
            return;
        }
    }

    let (mut read, write) = stream.into_split();
    let mut framer = Framer::with_max_message(MAX_OPENING);
    let opening =
        match tokio::time::timeout(OPENING_TIMEOUT, read_opening(&mut read, &mut framer)).await {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                log::warn!("control connection opened without valid Opening: {e}");
                return;
            }
            Err(_) => {
                log::warn!("control connection timed out waiting for Opening");
                return;
            }
        };

    match opening {
        Opening::Join => {
            framer.set_max_message(MAX_UP);
            session(read, write, framer, desk).await;
        }
        other @ (Opening::Stats | Opening::Screenshot | Opening::Open(_)) => {
            super::query::answer(other, write, desk).await;
        }
    }
}

async fn read_opening(
    read: &mut tokio::net::unix::OwnedReadHalf,
    framer: &mut Framer,
) -> Result<Opening, OpeningError> {
    let mut buf = [0u8; 4096];
    loop {
        if let Some(payload) = framer.next_frame_max(MAX_OPENING)? {
            return Ok(Opening::decode_typed(payload)?);
        }
        let n = read.read(&mut buf).await?;
        if n == 0 {
            return Err(OpeningError::ControlEof);
        }
        framer.push(&buf[..n]);
    }
}

/// Runs one seated session from `Opening::Join` until disconnect, refusal, write failure, or displacement.
async fn session(
    mut read: tokio::net::unix::OwnedReadHalf,
    write: tokio::net::unix::OwnedWriteHalf,
    mut framer: Framer,
    desk: Arc<Desk>,
) {
    let joined = match desk.join() {
        Ok(j) => j,
        Err(e) => {
            log::error!("no capability for session: random source failed: {e}");
            return;
        }
    };
    let token = joined.token;
    log::info!("session opened");

    let mut writer = tokio::spawn(control_writer(joined.control_rx, write));
    let why = tokio::select! {
        why = read_control(&mut read, &mut framer, &desk, token, joined.cancel_rx) => {
            match &why {
                ReadEnd::Displaced => {
                    // Displacement already queued Down::Ended(Displaced), released inputs, and
                    // vacated/replaced the seat; await writer so Displaced flushes cleanly.
                }
                ReadEnd::Refused(detail) => {
                    desk.refuse(token, detail);
                }
                ReadEnd::Closed | ReadEnd::Io(_) | ReadEnd::WriteEnded => {
                    desk.leave(token);
                }
            }
            // Never abort the writer: let it flush Down::Ended(Displaced | Refused) before closing.
            let _ = writer.await;
            why
        }
        _ = &mut writer => {
            // Writer exited first (ControlSink::Overflowed, socket write error, or completed
            // flush after displacement): cancel reader and vacate the seat if still seated.
            desk.leave(token);
            ReadEnd::WriteEnded
        }
    };

    log::info!("session closed: {why}");
}

async fn control_writer(mut rx: ControlReceiver, mut write: tokio::net::unix::OwnedWriteHalf) {
    let mut out = Vec::with_capacity(256);
    while let Some(msg) = rx.recv().await {
        let is_open = matches!(msg, Down::Open(_));
        out.clear();
        let encoded = msg.encode_framed_into(&mut out);
        if encoded.is_err() {
            if is_open {
                Capability::scrub(&mut out);
            }
            continue;
        }
        let res = write.write_all(&out).await;
        if is_open {
            Capability::scrub(&mut out);
        }
        if res.is_err() {
            return;
        }
    }
    let _ = write.flush().await;
    let _ = write.shutdown().await;
}

#[derive(Debug, thiserror::Error)]
enum Refusal {
    #[error("{0}")]
    Decode(#[from] crate::protocol::MessageDecodeError),
    #[error("{0}")]
    Protocol(#[from] crate::protocol::ProtocolError),
    #[error("{0}")]
    Input(#[from] InputRefused),
}

enum ReadEnd {
    Displaced,
    Closed,
    WriteEnded,
    Io(std::io::Error),
    Refused(Refusal),
}

impl std::fmt::Display for ReadEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadEnd::Displaced => write!(f, "displaced by a newer session"),
            ReadEnd::Closed => write!(f, "control stream closed"),
            ReadEnd::WriteEnded => write!(f, "control output closed or overflowed"),
            ReadEnd::Io(e) => write!(f, "control read error: {e}"),
            ReadEnd::Refused(detail) => write!(f, "refused: {detail}"),
        }
    }
}

async fn read_control(
    read: &mut tokio::net::unix::OwnedReadHalf,
    framer: &mut Framer,
    desk: &Desk,
    token: SeatToken,
    mut cancel_rx: oneshot::Receiver<()>,
) -> ReadEnd {
    let mut input = InputState::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        if let Some(end) = drain_frames(framer, desk, token, &mut input) {
            return end;
        }
        tokio::select! {
            biased;
            _ = &mut cancel_rx => return ReadEnd::Displaced,
            res = read.read(&mut buf) => match res {
                Ok(0) => return match framer.finish() {
                    Ok(()) => ReadEnd::Closed,
                    Err(e) => ReadEnd::Refused(e.into()),
                },
                Ok(n) => framer.push(&buf[..n]),
                Err(e) => return ReadEnd::Io(e),
            }
        }
    }
}

fn drain_frames(
    framer: &mut Framer,
    desk: &Desk,
    token: SeatToken,
    input: &mut InputState,
) -> Option<ReadEnd> {
    loop {
        let payload = match framer.next_frame() {
            Ok(Some(p)) => p,
            Ok(None) => return None,
            Err(e) => return Some(ReadEnd::Refused(e.into())),
        };
        let up = match Up::decode_typed(payload) {
            Ok(u) => u,
            Err(e) => return Some(ReadEnd::Refused(e.into())),
        };
        if let Err(detail) = dispatch_up(desk, token, input, up) {
            return Some(ReadEnd::Refused(detail.into()));
        }
    }
}

fn dispatch_up(
    desk: &Desk,
    token: SeatToken,
    input: &mut InputState,
    up: Up,
) -> Result<(), InputRefused> {
    match up {
        Up::Pointer(frame) => {
            input.on_pointer(&frame)?;
            desk.send_input(token, DesktopInput::Pointer(frame));
        }
        Up::KeyboardEnter(enter) => {
            input.on_keyboard_enter(&enter)?;
            desk.send_input(token, DesktopInput::KeyboardEnter(enter));
        }
        Up::Key(key) => {
            input.on_key(key)?;
            desk.send_input(token, DesktopInput::Key(key));
        }
        Up::Leave => {
            input.on_leave();
            desk.send_input(token, DesktopInput::ReleaseAll);
        }
        Up::TextCommit(commit) => {
            input.on_text_commit(&commit)?;
            desk.send_input(token, DesktopInput::TextCommit(commit));
        }
        Up::TextDelete(delete) => {
            input.on_text_delete(&delete)?;
            desk.send_input(token, DesktopInput::TextDelete(delete));
        }
        Up::Selection(sel) => {
            desk.send_selection(token, sel);
        }
        Up::Display(wish) => {
            desk.resize(token, wish);
        }
        Up::Watch(WatchState::Watching(holds)) => {
            desk.watch(token, holds);
        }
        Up::Watch(WatchState::Off) => {
            desk.unwatch(token);
        }
        Up::Took(version) => {
            desk.took(token, version);
        }
        Up::Audio(wish) => {
            desk.set_audio(token, wish);
        }
        Up::Mic(wish) => {
            desk.set_mic(token, wish);
        }
        Up::MicPacket(pkt) => {
            desk.mic_packet(token, pkt);
        }
        Up::Tablet(frame) => {
            input.on_tablet(&frame)?;
            desk.send_input(token, DesktopInput::Tablet(frame));
        }
        Up::Deliver(deliver) => {
            input.on_deliver(&deliver)?;
            desk.send_input(token, DesktopInput::Deliver(deliver));
        }
    }
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn malformed_opening_retains_the_parser_source() {
    use std::error::Error;
    let (mut peer, stream) = UnixStream::pair().unwrap();
    peer.write_all(&[1, 0x80]).await.unwrap();
    drop(peer);
    let (mut read, _write) = stream.into_split();
    let err = read_opening(&mut read, &mut Framer::with_max_message(MAX_OPENING))
        .await
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        Opening::decode(&[0x80]).unwrap_err().to_string()
    );
    let parser = err.source().unwrap().source().unwrap();
    assert_eq!(
        parser.downcast_ref::<buffa::DecodeError>(),
        Some(&buffa::DecodeError::UnexpectedEof)
    );
}
