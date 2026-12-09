//! Video lane socket: reads one varint-framed `protocol::LaneOpening`, verifies capability
//! against the seated session, zeroes the capability decode buffer immediately, and runs
//! the non-blocking socket writer task.

use super::sender::{Next, Writer};
use crate::protocol::{Framer, LaneOpening, WireMessage as _};
use crate::seat::{Desk, SeatToken};
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::net::unix::OwnedWriteHalf;
#[cfg(target_os = "linux")]
use tokio::net::UnixListener;

/// Maximum reasonable size of a framed `LaneOpening` (32-byte capability + small `Holds`).
const MAX_OPENING_READ: usize = 256;

#[cfg(target_os = "linux")]
/// Accepts lane connections on `listener` until the daemon ends.
pub async fn lanes(listener: UnixListener, desk: Arc<Desk>) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(lane(stream, desk.clone()));
            }
            Err(e) => log::warn!("lane accept: {e}"),
        }
    }
}

/// Handles one incoming lane connection: reads `LaneOpening`, attaches, and writes frames.
pub(super) async fn lane(mut stream: tokio::net::UnixStream, desk: Arc<Desk>) {
    let mut framer = Framer::new();
    let mut buf = [0u8; MAX_OPENING_READ];
    let mut total = 0usize;
    let opening = loop {
        match framer.next_frame() {
            Ok(Some(payload)) => {
                let res = LaneOpening::decode(payload);
                zero(&mut buf);
                match res {
                    Ok(o) => break o,
                    Err(_) => return,
                }
            }
            Ok(None) => {}
            Err(_) => {
                zero(&mut buf);
                return;
            }
        }
        if total >= MAX_OPENING_READ {
            zero(&mut buf);
            return;
        }
        let n = match stream.read(&mut buf[..MAX_OPENING_READ - total]).await {
            Ok(0) | Err(_) => {
                zero(&mut buf);
                return;
            }
            Ok(n) => n,
        };
        total += n;
        framer.push(&buf[..n]);
        zero(&mut buf[..n]);
    };
    drop(framer);

    let Some((token, writer)) = desk.attach(&opening) else {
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

fn zero(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: valid mutable reference into caller-owned buffer; volatile prevents elision.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

async fn write_lane(desk: &Desk, token: SeatToken, writer: &Writer, socket: &OwnedWriteHalf) {
    loop {
        let step = desk.with_writer_lane(token, writer, |lane| {
            match lane.write(|bytes| socket.try_write(bytes)) {
                Ok(next) => Ok(next),
                Err(_) => Err(()),
            }
        });
        match step {
            Some(Ok(Next::Write)) => {}
            Some(Ok(Next::Writable)) => tokio::select! {
                ready = socket.writable() => if ready.is_err() {
                    desk.lose_lane(token, writer);
                    return;
                },
                () = writer.woken() => {}
            },
            Some(Ok(Next::Idle)) => writer.woken().await,
            None => return,
            Some(Err(())) => {
                desk.lose_lane(token, writer);
                return;
            }
        }
    }
}
