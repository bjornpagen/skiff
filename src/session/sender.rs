//! Video lane buffer queue (`Lane`) and writer handle (`Writer`).
//!
//! Video frames are encoded directly into `Lane`'s reused spare buffers as varint-framed
//! protobuf `skiff.Frame` messages (zero `Arenas`, bounded spare pool, zero steady-state
//! heap allocations).

use super::link::{Gate, Outstanding, Stats, Taken};
use crate::protocol::{encode_varint, Coding};
use crate::seat::resize::{Delivery, Progress};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

/// Maximum recycled wire buffers kept in `Lane::spare`.
pub const MAX_SPARE_BUFFERS: usize = 2;

/// Capacity threshold above which recycled `Lane::spare` buffers shrink back down.
pub const SPARE_SHRINK_CAP: usize = 256 * 1024;

/// A lane writer's handle: notified when new frames are queued or the lane drops.
#[derive(Clone)]
pub struct Writer(Arc<tokio::sync::Notify>);

impl Writer {
    pub(super) async fn woken(&self) {
        self.0.notified().await;
    }

    pub(crate) fn is(&self, other: &Writer) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Next step returned to the lane writer task.
pub(super) enum Next {
    Write,
    Writable,
    Idle,
}

/// An attached video lane holding its spare/queued wire buffers and delivery tracker.
pub struct Lane {
    writer: Writer,
    messages: VecDeque<Vec<u8>>,
    written: usize,
    spare: Vec<Vec<u8>>,
    sent: Outstanding,
    resize: Option<Delivery>,
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.writer.0.notify_one();
    }
}

impl Lane {
    pub fn new() -> (Self, Writer) {
        let writer = Writer(Arc::new(tokio::sync::Notify::new()));
        let lane = Self {
            writer: writer.clone(),
            messages: VecDeque::new(),
            written: 0,
            spare: Vec::new(),
            sent: Outstanding::default(),
            resize: None,
        };
        (lane, writer)
    }

    pub fn writer_matches(&self, writer: &Writer) -> bool {
        self.writer.is(writer)
    }

    pub fn notify_writer(&self) {
        self.writer.0.notify_one();
    }

    pub fn gate(&self, now: Instant) -> Gate {
        self.sent.gate(now)
    }

    /// Takes a recycled wire buffer (or allocates an empty `Vec`) for encoding outside locks.
    pub fn take_spare(&mut self) -> Vec<u8> {
        self.spare.pop().unwrap_or_default()
    }

    /// Returns a buffer to `spare`, capping pool length at [`MAX_SPARE_BUFFERS`] and
    /// shrinking oversized buffers back to [`SPARE_SHRINK_CAP`].
    pub fn recycle_spare(&mut self, mut buf: Vec<u8>) {
        if self.spare.len() >= MAX_SPARE_BUFFERS {
            return;
        }
        buf.clear();
        if buf.capacity() > SPARE_SHRINK_CAP {
            buf.shrink_to(SPARE_SHRINK_CAP);
        }
        self.spare.push(buf);
    }

    /// Pushes an already varint-framed `skiff.Frame` buffer to the socket queue, records it
    /// in `Outstanding`, and wakes the writer.
    pub fn push_encoded(
        &mut self,
        version: u32,
        coding: Coding,
        body_len: usize,
        buf: Vec<u8>,
        now: Instant,
        resize: &mut Progress,
    ) {
        if coding == Coding::Key {
            if let Some(key) = resize.queued(version, self.messages.len()) {
                self.resize = Some(key);
            }
        }
        self.messages.push_back(buf);
        self.sent.sent(version, coding, body_len as u64, now);
        self.writer.0.notify_one();
    }

    pub(crate) fn stop_resize(&mut self, reason: &'static str) {
        if let Some(key) = self.resize.take() {
            key.finish(reason);
        }
    }

    pub fn took(&mut self, version: u32, now: Instant, mut taken: impl FnMut(Taken)) {
        // An acknowledgment of a later version can retire this key as well.
        self.sent.took(version, now, |frame| {
            if let Some(key) = self.resize.take_if(|key| key.version == frame.version) {
                key.took();
            }
            taken(frame);
        });
    }

    pub fn stats(&self, now: Instant) -> Stats {
        self.sent.stats(now)
    }

    /// Writes the front queued buffer into `socket`, recycling completed buffers into `spare`.
    pub(super) fn write(
        &mut self,
        socket: impl FnOnce(&[u8]) -> std::io::Result<usize>,
    ) -> std::io::Result<Next> {
        let Some(front) = self.messages.pop_front() else {
            return Ok(Next::Idle);
        };
        let rest = &front[self.written..];
        match socket(rest) {
            Ok(n) if n == rest.len() => {
                self.written = 0;
                if let Some(key) = &mut self.resize {
                    key.written();
                }
                self.recycle_spare(front);
                Ok(Next::Write)
            }
            Ok(n) => {
                self.written += n;
                self.messages.push_front(front);
                Ok(Next::Write)
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                self.messages.push_front(front);
                Ok(Next::Writable)
            }
            Err(e) => Err(e),
        }
    }
}

/// Writes a canonical varint-prefixed protobuf `skiff.Frame` into `out` with zero extra
/// allocations. Byte-for-byte identical to `protocol::Frame::encode_framed`.
pub(crate) fn encode_framed_video(
    version: u32,
    coding: Coding,
    pipe_us: u32,
    av1: &[u8],
    out: &mut Vec<u8>,
) -> usize {
    let mut hdr = [0u8; 32];
    let mut pos = 0usize;
    let push_varint = |mut v: u64, buf: &mut [u8; 32], pos: &mut usize| {
        while v >= 0x80 {
            buf[*pos] = (v as u8 & 0x7F) | 0x80;
            *pos += 1;
            v >>= 7;
        }
        buf[*pos] = v as u8;
        *pos += 1;
    };
    // Field 1: uint32 version = 1 (wire type 0 -> tag 0x08)
    hdr[pos] = 0x08;
    pos += 1;
    push_varint(u64::from(version), &mut hdr, &mut pos);
    // Field 2: Coding coding = 2 (wire type 0 -> tag 0x10; KEY=1, DELTA=2)
    hdr[pos] = 0x10;
    pos += 1;
    hdr[pos] = match coding {
        Coding::Key => 1,
        Coding::Delta => 2,
    };
    pos += 1;
    // Field 3: uint32 pipe_us = 3 (wire type 0 -> tag 0x18)
    hdr[pos] = 0x18;
    pos += 1;
    push_varint(u64::from(pipe_us), &mut hdr, &mut pos);
    // Field 4: bytes av1 = 4 (wire type 2 -> tag 0x22)
    hdr[pos] = 0x22;
    pos += 1;
    push_varint(av1.len() as u64, &mut hdr, &mut pos);

    let body_len = pos + av1.len();
    encode_varint(body_len as u64, out);
    out.extend_from_slice(&hdr[..pos]);
    out.extend_from_slice(av1);
    body_len
}

#[cfg(test)]
impl Lane {
    pub(crate) fn resize_version(&self) -> Option<u32> {
        self.resize.as_ref().map(|k| k.version)
    }

    pub fn take(&mut self) -> Option<Vec<u8>> {
        let mut taken = None;
        self.write(|bytes| {
            taken = Some(bytes.to_vec());
            Ok(bytes.len())
        })
        .expect("in-memory take");
        taken
    }

    pub fn frames(&mut self) -> Vec<crate::protocol::Frame> {
        use crate::protocol::WireMessage as _;
        std::iter::from_fn(|| self.take())
            .map(|raw| {
                let (frame, rest) = crate::protocol::Frame::decode_framed(&raw)
                    .expect("lane emits valid framed protobuf Frame");
                assert!(rest.is_empty());
                frame
            })
            .collect()
    }

    pub fn delivered(&mut self, now: Instant) -> Vec<crate::protocol::Frame> {
        let frames = self.frames();
        for f in &frames {
            self.took(f.version(), now, |_| {});
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Frame, WireMessage as _};
    use crate::xorshift::Xorshift;

    #[test]
    fn fast_frame_encoder_matches_protocol_frame_encode_framed_byte_for_byte() {
        let mut rng = Xorshift::new(0xA110_CA7E_5AFE_0001);
        let mut fast = Vec::new();
        for _ in 0..2_000 {
            let version = rng.next() as u32;
            let coding = if rng.below(2) == 0 {
                Coding::Key
            } else {
                Coding::Delta
            };
            let pipe_us = rng.next() as u32;
            let len = rng.range(1, 256) as usize;
            let av1: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();

            fast.clear();
            let body_len = encode_framed_video(version, coding, pipe_us, &av1, &mut fast);
            let canonical = Frame::new(version, coding, pipe_us, av1)
                .unwrap()
                .encode_framed()
                .unwrap();
            assert_eq!(fast, canonical);
            assert_eq!(Frame::decode_framed(&fast).unwrap().0.version(), version);
            assert!(body_len < fast.len());
        }
    }

    #[test]
    fn resize_waits_for_the_complete_local_write_and_cumulative_took() {
        use crate::protocol::DisplayWish;
        use crate::seat::resize::Mode;
        let (mut lane, _writer) = Lane::new();
        let mut resize = Progress::default();
        let now = Instant::now();
        lane.push_encoded(u32::MAX, Coding::Delta, 2, vec![1, 2], now, &mut resize);
        resize.request(DisplayWish::new(1024, 768, 120).unwrap());
        let request = resize.begin().unwrap();
        resize.applied(request, Mode::Rebuild);
        resize.rebuilt(Some(Gate::Open));
        resize.planned(u32::MAX); // A newer key is promised before encode finishes.
        resize.planned(0);
        assert!(resize.queued(u32::MAX, 0).is_none());
        lane.push_encoded(0, Coding::Key, 2, vec![3, 4], now, &mut resize);
        lane.push_encoded(1, Coding::Delta, 1, vec![5], now, &mut resize);
        assert_eq!(lane.take(), Some(vec![1, 2]));
        lane.took(u32::MAX, now, |_| {});
        assert!(matches!(
            lane.write(|_| Err(std::io::ErrorKind::WouldBlock.into())),
            Ok(Next::Writable)
        ));
        lane.write(|_| Ok(1)).unwrap();
        assert!(!lane.resize.as_ref().unwrap().sent());
        assert_eq!(lane.take(), Some(vec![4]));
        assert!(lane.resize.as_ref().unwrap().sent());
        assert_eq!(lane.take(), Some(vec![5]));
        lane.took(2, now, |_| panic!("unknown ack"));
        assert_eq!(lane.resize_version(), Some(0));
        let mut retired = Vec::new();
        lane.took(1, now, |f| retired.push(f.version));
        assert_eq!(retired, [0, 1]);
        assert_eq!(lane.resize_version(), None);
    }

    #[test]
    fn lane_spare_pool_is_bounded_and_shrinks_oversized_buffers() {
        let (mut lane, _writer) = Lane::new();
        for _ in 0..5 {
            lane.recycle_spare(vec![0xAA; SPARE_SHRINK_CAP * 4]);
        }
        assert_eq!(lane.spare.len(), MAX_SPARE_BUFFERS);
        for buf in &lane.spare {
            assert!(buf.is_empty());
            assert!(
                buf.capacity() <= SPARE_SHRINK_CAP,
                "expected shrunk spare capacity <= {SPARE_SHRINK_CAP}, got {}",
                buf.capacity()
            );
        }
    }
}
