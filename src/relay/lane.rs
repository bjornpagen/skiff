//! Per-session lane socket and 1-frame video delivery gate.
//!
//! The lane carries video `Frame`s only (audio travels on the control stream and is never
//! gated here). [`Lane`] makes illegal states unrepresentable: a 1-frame [`Gate`] and read
//! buffer exist only while a lane socket is open.

use super::{envelope, ws};
use crate::protocol::{write_framed_bytes, Framer, ProtocolError, RelayEnded};
use bytes::Bytes;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

/// Buffer size per read of the control pipe and lane socket (64 KiB, kernel pipe capacity).
pub const READ_BUF: usize = 64 << 10;

/// Maximum time allowed to connect to `--lane-socket` and write `LaneOpening`.
pub const LANE_OPEN_TIMEOUT: Duration = Duration::from_secs(10);

struct ScrubVec(Vec<u8>);

impl Drop for ScrubVec {
    fn drop(&mut self) {
        ws::zeroize(&mut self.0);
    }
}

/// Absolute path to the local Unix socket carrying the lane (`--lane-socket`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Socket(PathBuf);

impl Socket {
    pub fn parse(v: &str) -> Result<Socket, String> {
        match Path::new(v).is_absolute() {
            true => Ok(Socket(PathBuf::from(v))),
            false => Err(format!("--lane-socket {v:?}: not an absolute path")),
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Connects one lane byte stream (a Unix socket in production; mockable in tests).
pub trait Door: Clone + Send {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    fn connect(self) -> impl Future<Output = Result<Self::Stream, std::io::Error>> + Send;
}

/// Production [`Door`] connecting to the Unix socket named by `--lane-socket`.
#[derive(Clone, Copy)]
pub struct Socketed<'a>(pub &'a Socket);

impl Door for Socketed<'_> {
    type Stream = UnixStream;

    async fn connect(self) -> Result<UnixStream, std::io::Error> {
        UnixStream::connect(self.0.path()).await
    }
}

/// 1-frame video delivery gate on an open lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Ready to deliver the next video `Frame` to the page.
    Ready,
    /// Video frame `version` is in flight; lane reading pauses until `Up::Took(version)`.
    InFlight { version: u32 },
}

/// Active lane socket paired with its streaming varint framer and 1-frame gate.
pub struct OpenLane<S> {
    stream: S,
    framer: Framer,
    read_buf: Vec<u8>,
    gate: Gate,
}

impl<S> OpenLane<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            framer: Framer::new(),
            read_buf: vec![0u8; READ_BUF],
            gate: Gate::Ready,
        }
    }
}

/// Per-session lane state machine: either closed or open with a 1-frame video gate.
pub enum Lane<S> {
    Closed,
    Open(OpenLane<S>),
}

impl<S: AsyncRead + AsyncWrite + Unpin> Lane<S> {
    /// Opens a lane from [`Lane::Closed`] by connecting `door` and writing varint-framed
    /// `raw_open_lane` verbatim, zeroing the transient framing buffer immediately afterward.
    ///
    /// Calling `open` while already [`Lane::Open`] is a protocol violation (`RelayEnded::Malformed`).
    pub async fn open<D>(self, door: D, raw_open_lane: &[u8]) -> Result<Self, RelayEnded>
    where
        D: Door<Stream = S>,
    {
        match self {
            Lane::Open(_) => Err(RelayEnded::Malformed(ws::failure(
                "open_lane while a lane is already open",
            ))),
            Lane::Closed => {
                let mut framed =
                    ScrubVec(Vec::with_capacity(raw_open_lane.len().saturating_add(5)));
                if let Err(e) = write_framed_bytes(raw_open_lane, &mut framed.0) {
                    return Err(RelayEnded::Malformed(ws::failure(format!(
                        "lane_opening framing: {e}"
                    ))));
                }
                let open_fut = async {
                    let mut stream = door.connect().await.map_err(|e| {
                        RelayEnded::LaneRefused(ws::failure(format!("connecting lane socket: {e}")))
                    })?;
                    stream.write_all(&framed.0).await.map_err(|e| {
                        RelayEnded::LaneRefused(ws::failure(format!("writing lane_opening: {e}")))
                    })?;
                    stream.flush().await.map_err(|e| {
                        RelayEnded::LaneRefused(ws::failure(format!("writing lane_opening: {e}")))
                    })?;
                    Ok(stream)
                };
                let stream = tokio::time::timeout(LANE_OPEN_TIMEOUT, open_fut)
                    .await
                    .map_err(|_| {
                        RelayEnded::LaneRefused(ws::failure("timed out opening lane socket"))
                    })??;
                drop(framed);
                Ok(Lane::Open(OpenLane::new(stream)))
            }
        }
    }

    /// True iff the lane is open and no video frame is currently in flight.
    pub fn is_ready(&self) -> bool {
        matches!(
            self,
            Lane::Open(OpenLane {
                gate: Gate::Ready,
                ..
            })
        )
    }

    /// Pops at most one buffered `Frame` when open and [`Gate::Ready`], wrapping it verbatim
    /// into `ToPage.frame` and arming [`Gate::InFlight`].
    pub fn next_frame(&mut self) -> Result<Option<Bytes>, ProtocolError> {
        let Lane::Open(open) = self else {
            return Ok(None);
        };
        match open.gate {
            Gate::InFlight { .. } => return Ok(None),
            Gate::Ready => {}
        }
        let Some(raw_frame) = open.framer.next_frame()? else {
            return Ok(None);
        };
        let version = envelope::inspect_frame(raw_frame)?;
        let wrapped = envelope::wrap_to_page_frame(raw_frame)?;
        open.gate = Gate::InFlight { version };
        Ok(Some(wrapped))
    }

    /// Reads newly arrived bytes from an open lane into its framer (cancel-safe).
    ///
    /// Call only when [`Lane::is_ready`] is true.
    pub async fn read(&mut self) -> Result<(), String> {
        let Lane::Open(open) = self else {
            return std::future::pending().await;
        };
        match open.stream.read(&mut open.read_buf).await {
            Ok(0) => Err("lane closed by peer".to_string()),
            Ok(n) => {
                open.framer.push(&open.read_buf[..n]);
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Releases the 1-frame gate when `version` matches the currently in-flight video frame.
    ///
    /// Stale, duplicate, or mismatched `Took` messages (including after lane EOF / close) are
    /// cleanly ignored rather than failing the session.
    pub fn on_took(&mut self, version: u32) {
        match self {
            Lane::Closed => {}
            Lane::Open(open) => match open.gate {
                Gate::Ready => {}
                Gate::InFlight { version: held } if held == version => {
                    open.gate = Gate::Ready;
                }
                Gate::InFlight { .. } => {}
            },
        }
    }

    /// Closes any open lane socket immediately.
    pub fn close(&mut self) {
        *self = Lane::Closed;
    }
}
