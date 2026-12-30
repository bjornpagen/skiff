//! Video lane socket: reads one varint-framed `protocol::LaneOpening`, verifies capability
//! against the seated session, zeroes the capability decode buffer immediately, and runs
//! the non-blocking socket writer task.

use super::sender::{Next, Writer};
use crate::protocol::{Capability, Framer, LaneOpening, WireMessage as _, MAX_LANE_OPENING};
use crate::seat::{Desk, SeatToken};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Handshake deadline for reading `LaneOpening` on `$RUNTIME/lane-stream`.
const LANE_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum concurrent unauthenticated `LaneOpening` handshakes on `$RUNTIME/lane-stream`.
const MAX_CONCURRENT_HANDSHAKES: usize = 16;

/// Backoff after a transient `accept` error (e.g. `EMFILE` / `ENFILE`).
const ACCEPT_ERR_BACKOFF: Duration = Duration::from_millis(50);

/// RAII wrapper ensuring `Framer`'s buffered capability bytes are volatile-zeroed on every
/// return path (success, decode error, EOF, timeout, or task cancellation).
struct ScrubbingFramer(Framer);

impl Drop for ScrubbingFramer {
    fn drop(&mut self) {
        self.0.scrub();
    }
}

/// Accepts lane connections on `listener` until the daemon ends.
pub async fn lanes(listener: UnixListener, desk: Arc<Desk>) {
    let handshakes = Arc::new(Semaphore::new(MAX_CONCURRENT_HANDSHAKES));
    loop {
        match listener.accept().await {
            Ok((stream, _)) => match handshakes.clone().try_acquire_owned() {
                Ok(permit) => {
                    tokio::spawn(lane_with_permit(stream, desk.clone(), Some(permit)));
                }
                Err(_) => {
                    log::warn!("lane handshake concurrency cap reached; closing connection");
                    drop(stream);
                }
            },
            Err(e) => {
                log::warn!("lane accept: {e}");
                tokio::time::sleep(ACCEPT_ERR_BACKOFF).await;
            }
        }
    }
}

/// Handles one incoming lane connection: reads `LaneOpening`, attaches, and writes frames.
#[cfg(test)]
pub(super) async fn lane(stream: UnixStream, desk: Arc<Desk>) {
    lane_with_permit(stream, desk, None).await;
}

async fn lane_with_permit(
    mut stream: UnixStream,
    desk: Arc<Desk>,
    permit: Option<OwnedSemaphorePermit>,
) {
    let opening =
        match tokio::time::timeout(LANE_HANDSHAKE_TIMEOUT, read_lane_opening(&mut stream)).await {
            Ok(Ok(o)) => o,
            Ok(Err(why)) => {
                log::warn!("lane handshake failed before attachment: {why}");
                return;
            }
            Err(_) => {
                log::warn!(
                    "lane handshake timed out after {}s waiting for LaneOpening",
                    LANE_HANDSHAKE_TIMEOUT.as_secs()
                );
                return;
            }
        };
    // Release the handshake slot before entering long-lived streaming.
    drop(permit);

    let Some((token, writer)) = desk.attach(&opening) else {
        log::warn!("lane capability rejected (no matching seated session)");
        return;
    };
    let (read, write) = stream.into_split();
    drop(read);
    let weak = Arc::downgrade(&desk);
    write_lane(&desk, token, &writer, &write).await;
    if let Some(desk) = weak.upgrade() {
        desk.wake();
    }
}

async fn read_lane_opening(stream: &mut UnixStream) -> Result<LaneOpening, super::OpeningError> {
    let mut framer = ScrubbingFramer(Framer::with_max_message(MAX_LANE_OPENING));
    let mut buf = [0u8; MAX_LANE_OPENING];
    let mut total = 0usize;
    loop {
        match framer.0.next_frame_max(MAX_LANE_OPENING) {
            Ok(Some(payload)) => {
                let res = LaneOpening::decode_typed(payload).map_err(super::OpeningError::from);
                Capability::scrub(&mut buf);
                return res;
            }
            Ok(None) => {}
            Err(e) => {
                Capability::scrub(&mut buf);
                return Err(e.into());
            }
        }
        if total >= MAX_LANE_OPENING {
            Capability::scrub(&mut buf);
            return Err(super::OpeningError::LaneTooLarge);
        }
        let n = match stream.read(&mut buf[..MAX_LANE_OPENING - total]).await {
            Ok(0) => {
                Capability::scrub(&mut buf);
                return Err(super::OpeningError::LaneEof);
            }
            Err(e) => {
                Capability::scrub(&mut buf);
                return Err(e.into());
            }
            Ok(n) => n,
        };
        total += n;
        framer.0.push(&buf[..n]);
        Capability::scrub(&mut buf[..n]);
    }
}

async fn write_lane(desk: &Desk, token: SeatToken, writer: &Writer, socket: &OwnedWriteHalf) {
    loop {
        let Some(lane) = desk.lane_for_writer(token, writer) else {
            return;
        };
        let step = lane.lock().write(|bytes| socket.try_write(bytes));
        drop(lane);
        match step {
            Ok(Next::Write) => {}
            Ok(Next::Writable) => tokio::select! {
                ready = socket.writable() => if let Err(e) = ready {
                    log::info!("lane writable failed: {:?}", e.kind());
                    desk.lose_lane(token, writer);
                    return;
                },
                () = writer.woken() => {}
            },
            Ok(Next::Idle) => writer.woken().await,
            Err(e) => {
                log::info!("lane write failed: {:?}", e.kind());
                desk.lose_lane(token, writer);
                return;
            }
        }
    }
}
