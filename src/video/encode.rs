//! Dedicated AV1 encode thread writing directly into the seated lane's spare buffer.
//!
//! `Arenas` and `ARENA_BYTES` are completely gone: libaom writes into one reused `Vec<u8>`
//! and `Desk::deliver_frame` frames it straight into the lane's recycled spare buffer.

use super::damage::{ActiveMap, SlotId};
use super::stats::pipe_us;
use super::VideoError;
use crate::av1::{self, FrameCoding};
use crate::convert::I420;
use crate::protocol::Coding;
use crate::seat::Desk;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::Instant;

/// Number of ping-pong frame slots shared between the capture and encode threads.
///
/// @limitKind derived
/// @owner skiff: src/video/encode.rs (`SLOT_COUNT`)
/// @unit recycled frame slots
/// @scope capture-to-encode pipeline depth (`1` encoding + `1` converting/ready)
/// @derivation 1 slot serializes BGRX -> I420 conversion with libaom encode; 2 slots overlap
///   conversion of frame N+1 with encoding of frame N while bounding queued depth to at most 1
/// @recorded 2026-12-09
pub(crate) const SLOT_COUNT: usize = 2;

/// Recycled picture + active-map buffers passed back and forth between the capture and
/// encode threads with zero per-frame heap allocations.
pub(crate) struct FrameSlot {
    pub id: SlotId,
    pub i420: I420,
    pub active_map: ActiveMap,
}

impl FrameSlot {
    pub(crate) fn new(id: SlotId, width: u32, height: u32) -> Self {
        Self {
            id,
            i420: I420::new(width as usize, height as usize),
            active_map: ActiveMap::new(width, height),
        }
    }

    pub(crate) fn clone_i420_as(id: SlotId, src: &I420, width: u32, height: u32) -> Self {
        Self {
            id,
            i420: src.clone(),
            active_map: ActiveMap::new(width, height),
        }
    }
}

/// Frame type handed from the capture loop to the encode thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FramePlan {
    /// Forced keyframe over the entire picture (active map disabled).
    Key,
    /// Inter-predicted delta (uses `slot.active_map` unless the entire picture changed).
    Delta,
}

/// One captured frame slot handed from the capture loop to the encode thread.
pub(crate) struct Job {
    pub slot: Box<FrameSlot>,
    pub version: u32,
    pub plan: FramePlan,
    pub origin: Instant,
}

/// Running encode thread handle; dropping closes `job_tx` and joins the thread cleanly.
pub(crate) struct Stream {
    pub job_tx: mpsc::SyncSender<Job>,
    pub ret_rx: mpsc::Receiver<Box<FrameSlot>>,
    _encode: Stopped,
}

/// Join guard waiting on thread exit when dropped.
pub(crate) struct Stopped(mpsc::Receiver<std::convert::Infallible>);

impl Stopped {
    pub(crate) fn spawn(
        name: &'static str,
        work: impl FnOnce() + Send + 'static,
    ) -> Result<Self, VideoError> {
        let (running, stopped) = mpsc::channel();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _running = running;
                work()
            })
            .map_err(|source| VideoError::Spawn { name, source })?;
        Ok(Self(stopped))
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        if let Ok(never) = self.0.recv() {
            match never {}
        }
    }
}

struct Woken(Arc<Desk>);

impl Drop for Woken {
    fn drop(&mut self) {
        self.0.wake();
    }
}

fn encoder_thread(
    desk: Arc<Desk>,
    run: impl FnOnce() + Send + 'static,
) -> Result<Stopped, VideoError> {
    let woken = Woken(desk);
    Stopped::spawn("encode", move || {
        let _woken = woken;
        run()
    })
}

impl Stream {
    /// Spawns the encode thread for `coded`; libaom initializes lazily on the first job.
    pub(crate) fn start(desk: &Arc<Desk>, coded: av1::Stream) -> Result<Self, VideoError> {
        let (job_tx, job_rx) = mpsc::sync_channel::<Job>(1);
        let (ret_tx, ret_rx) = mpsc::sync_channel::<Box<FrameSlot>>(SLOT_COUNT);
        let desk = desk.clone();
        let encode = encoder_thread(desk.clone(), move || {
            if let Err(e) = encode_frames(coded, job_rx, ret_tx, &desk) {
                log::error!("the encoder is gone: {e}");
            }
        })?;
        Ok(Self {
            job_tx,
            ret_rx,
            _encode: encode,
        })
    }
}

struct Coder {
    enc: av1::Encoder,
    out: Vec<u8>,
}

impl Coder {
    fn start(coded: av1::Stream, first: &I420) -> Result<(Self, Coding), av1::Failed> {
        let mut out = Vec::with_capacity(64 << 10);
        let enc = av1::Encoder::start(&coded, &planes(first), &mut out)?;
        Ok((Self { enc, out }, Coding::Key))
    }

    fn code(&mut self, slot: &FrameSlot, plan: FramePlan) -> Result<Coding, av1::Failed> {
        self.out.clear();
        let coding = match plan {
            FramePlan::Key => FrameCoding::Key,
            FramePlan::Delta if slot.active_map.is_full() => FrameCoding::DeltaFull,
            FramePlan::Delta => FrameCoding::DeltaActive(slot.active_map.as_ref()),
        };
        self.enc.encode(&planes(&slot.i420), coding, &mut self.out)
    }
}

fn planes(buf: &I420) -> av1::Planes<'_> {
    av1::Planes {
        y: buf.y(),
        u: buf.u(),
        v: buf.v(),
        stride_y: buf.stride_y(),
        stride_uv: buf.stride_uv(),
    }
}

fn encode_frames(
    coded: av1::Stream,
    rx: mpsc::Receiver<Job>,
    ret: mpsc::SyncSender<Box<FrameSlot>>,
    desk: &Desk,
) -> Result<(), av1::Failed> {
    let Ok(first) = rx.recv() else {
        return Ok(());
    };
    log::info!("streaming");

    let home = |slot: Box<FrameSlot>| {
        if ret.send(slot).is_ok() {
            desk.wake();
        }
    };

    let t0 = Instant::now();
    let (mut coder, first_coding) = Coder::start(coded, &first.slot.i420)?;

    let deliver = |job: Job, coding: Coding, av1_bytes: &[u8], t0: Instant| {
        let coded_in = t0.elapsed();
        let elapsed = job.origin.elapsed();
        let was_key = job.plan == FramePlan::Key;
        desk.stats.encode.took(coded_in);
        if let Some(delivered_len) =
            desk.deliver_frame(job.version, coding, pipe_us(elapsed), av1_bytes, was_key)
        {
            desk.stats.encoded.fetch_add(1, Ordering::Relaxed);
            desk.stats
                .bytes
                .fetch_add(delivered_len as u64, Ordering::Relaxed);
            desk.stats.update_bytes.size(coding, delivered_len as u64);
            if was_key {
                desk.stats.keyframes.fetch_add(1, Ordering::Relaxed);
            }
            home(job.slot);
            desk.stats.send.took(job.origin.elapsed());
        } else {
            home(job.slot);
        }
    };

    deliver(first, first_coding, &coder.out, t0);

    while let Ok(job) = rx.recv() {
        let t0 = Instant::now();
        let coding = coder.code(&job.slot, job.plan)?;
        deliver(job, coding, &coder.out, t0);
    }
    Ok(())
}
