//! Platform-neutral capture-loop coordination and double-buffered ping-pong slot ownership (`Slots`).

use super::damage::{Band, Pending, SlotId, SlotSync};
use super::encode::{FramePlan, FrameSlot, Job, Stream};
use super::pacing::{
    decide, step, Buffer, CaptureAction, ContinueWork, Decision, Encoder, Hold, Look, On, Step,
    Wait,
};
use super::stats::counted;
use super::{VideoConfig, VideoError, FRAMERATE};
use crate::av1;
pub use crate::backend::{Capture, CaptureFactory, EventSource, Resize};
use crate::protocol::DisplayWish;
use crate::seat::{resize::Mode, wait_slice, Chain, Desk};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Ownership of the capture loop's two ping-pong frame slots (`0`, `1`, or `2` currently home).
///
/// Returned slots are placed at the head (LIFO) so when encoding finishes within one frame
/// interval the capture loop reuses the freshest slot with zero stale-row work, while under
/// sustained 120 fps motion the second slot overlaps conversion with the active encode.
#[derive(Debug, PartialEq, Eq)]
pub enum Slots<B> {
    Zero,
    One(B),
    Two(B, B),
}

impl<B> Slots<B> {
    /// Returns a freshly encoded slot to the head of the home pool.
    pub fn give_back(self, slot: B) -> Self {
        match self {
            Slots::Zero => Slots::One(slot),
            Slots::One(a) => Slots::Two(slot, a),
            Slots::Two(..) => unreachable!("only two frame slots exist"),
        }
    }

    /// Restores a home slot whose capture was aborted or deferred.
    #[cfg(test)]
    pub fn restore(self, slot: B) -> Self {
        match self {
            Slots::Zero => Slots::One(slot),
            Slots::One(b) => Slots::Two(slot, b),
            Slots::Two(..) => unreachable!("only two frame slots exist"),
        }
    }

    /// Takes the head home slot (if any), leaving the remaining pool intact.
    pub fn take_one(self) -> (Option<B>, Self) {
        match self {
            Slots::Zero => (None, Slots::Zero),
            Slots::One(a) => (Some(a), Slots::Zero),
            Slots::Two(a, b) => (Some(a), Slots::One(b)),
        }
    }

    /// Whether at least one frame slot is currently home.
    pub fn has_home(&self) -> bool {
        !matches!(self, Slots::Zero)
    }

    /// Returns a freshly encoded slot to the head of the home pool in place.
    pub fn give_back_in_place(&mut self, slot: B) {
        let prev = std::mem::replace(self, Slots::Zero);
        *self = prev.give_back(slot);
    }

    /// Takes the head home slot in place, if one is currently home.
    pub fn take_home(&mut self) -> Option<B> {
        let prev = std::mem::replace(self, Slots::Zero);
        let (taken, rest) = prev.take_one();
        *self = rest;
        taken
    }
}

/// Apply the requested mode and distinguish no change from a backend error.
pub(super) fn apply_mode(
    screen: &mut impl Resize,
    wish: DisplayWish,
    streamed: (u32, u32),
) -> Mode {
    match screen.resize_typed(wish) {
        Ok(size) if size != streamed => Mode::Rebuild,
        Ok(_) => Mode::Unchanged,
        Err(e) => {
            log::warn!(
                "resize wish {}x{}@{}/120 failed: {e}",
                wish.width(),
                wish.height(),
                wish.scale_120()
            );
            Mode::Failed
        }
    }
}

fn wait_for(wait: Wait, cap: &impl Capture, desk: &Desk) -> Result<(), VideoError> {
    let mut waited = Ok(());
    wait.through(|on, timeout| {
        waited = match (on, cap.event_source()) {
            (On::Event, EventSource::Ready) => Ok(()),
            (On::Event, EventSource::Poll(fd)) => wait_slice(&[fd, desk.waker.waitable()], timeout),
            (On::Event, EventSource::Push) | (On::Wake, _) => {
                wait_slice(&[desk.waker.waitable()], timeout)
            }
        };
    });
    waited.map_err(VideoError::Wait)
}

pub(crate) fn build<F: CaptureFactory>(
    cfg: &VideoConfig,
    desk: &Arc<Desk>,
    factory: &mut F,
) -> Result<(F::Capturer, av1::Stream), VideoError> {
    let cap = factory.build_typed(cfg.convert_threads)?;
    let (width, height) = cap.size();
    let shape = av1::Shape { width, height };
    let coded = av1::Stream::new(shape, cfg.cores)?;
    log::info!(
        "capturing {}x{} @ {FRAMERATE} fps as {}, {}x{} tiles, {} threads, row_mt={}",
        width,
        height,
        coded.codec(),
        coded.tiling.cols(),
        coded.tiling.rows(),
        coded.tiling.threads,
        coded.tiling.row_mt
    );
    desk.restart();
    Ok((cap, coded))
}

fn capture_dirty(
    cap: &mut impl Capture,
    hold: &mut Hold,
    slot: &mut FrameSlot,
    sync: &mut SlotSync,
    bands: &mut Vec<Band>,
) -> Result<(super::pacing::Waited, Instant), VideoError> {
    let t0 = Instant::now();
    let taken = cap.take_damage_into(&mut slot.active_map);
    let waited = hold.take(taken, t0);
    let to_convert = sync.prepare_delta(slot.id, slot.active_map.row_spans());
    bands.clear();
    bands.extend(to_convert.bands());
    if !bands.is_empty() {
        cap.capture_into_typed(&mut slot.i420, bands)?;
    }
    sync.converted(slot.id);
    Ok((waited, t0))
}

fn flush_clean_slot(
    cap: &mut impl Capture,
    hold: &mut Hold,
    slot: &mut FrameSlot,
    sync: &mut SlotSync,
    bands: &mut Vec<Band>,
) -> Result<(super::pacing::Waited, Instant), VideoError> {
    let t0 = Instant::now();
    let waited = hold.take(Pending::Clean, t0);
    let stale = sync.prepare_clean(slot.id);
    bands.clear();
    bands.extend(stale.bands());
    if !bands.is_empty() {
        cap.capture_into_typed(&mut slot.i420, bands)?;
    }
    sync.converted(slot.id);
    Ok((waited, t0))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureActivity {
    Unknown,
    Paused,
    Active,
}

enum Pipeline {
    Stopped,
    Running {
        slots: Slots<Box<FrameSlot>>,
        sync: SlotSync,
    },
}

impl Pipeline {
    fn encoder_view(&self) -> Encoder<(), ()> {
        match self {
            Pipeline::Stopped => Encoder::Stopped(()),
            Pipeline::Running { slots, .. } => {
                if slots.has_home() {
                    Encoder::Running(Buffer::Home(()))
                } else {
                    Encoder::Running(Buffer::Away)
                }
            }
        }
    }
}

pub(crate) fn capture_loop(
    cap: &mut impl Capture,
    coded: av1::Stream,
    desk: Arc<Desk>,
    screen: &mut impl Resize,
) -> Result<(), VideoError> {
    let (w, h) = cap.size();
    let interval = Duration::from_secs_f64(1.0 / f64::from(FRAMERATE));
    let min_interval = interval.mul_f64(super::pacing::MIN_INTERVAL_SHARE);
    let mut captured: Option<Instant> = None;
    let stream = Stream::start(&desk, coded)?;
    let mut pipeline = Pipeline::Stopped;
    let mut chain = Chain::default();
    let mut hold = Hold::new();
    let mut activity = CaptureActivity::Unknown;
    let mut bands: Vec<Band> = Vec::with_capacity(16);

    loop {
        desk.drain_wake();
        if cap.needs_rebuild() {
            return Ok(());
        }
        if let Some(request) = desk.begin_resize() {
            let mode = apply_mode(screen, request.wish, cap.size());
            let rebuild = mode == Mode::Rebuild;
            desk.applied_resize(request, mode);
            if rebuild {
                return Ok(());
            }
        }
        cap.pump_typed()?;
        if cap.needs_rebuild() {
            return Ok(());
        }
        let snaps = std::mem::take(&mut *desk.snapshots.lock());
        if !snaps.is_empty() {
            let shot = Arc::new(crate::session::query::Snapshot {
                width: w as usize,
                height: h as usize,
                bgrx: cap.snapshot_typed()?,
            });
            for tx in snaps {
                if tx.send(shot.clone()).is_err() {
                    log::info!("a screenshot's asker left before its answer");
                }
            }
        }
        loop {
            match stream.ret_rx.try_recv() {
                Ok(slot) => {
                    if let Pipeline::Running { slots, .. } = &mut pipeline {
                        slots.give_back_in_place(slot);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Err(VideoError::EncoderGone),
            }
        }

        let now = Instant::now();
        let seen = desk.look();
        let audience = chain.audience(seen);
        // Zero timer wakes and pause backend damage tracking when seat is empty or unwatched.
        let Some((_, gate)) = seen else {
            if activity != CaptureActivity::Paused {
                cap.set_active_typed(false)?;
                activity = CaptureActivity::Paused;
            }
            let pending = cap.pending();
            hold.look(audience, pending, now);
            wait_for(Wait::Change, cap, &desk)?;
            continue;
        };
        if activity != CaptureActivity::Active {
            cap.set_active_typed(true)?;
            activity = CaptureActivity::Active;
            // Drain any initial damage or resize event produced by resuming capture (e.g.
            // XDamageCreate's initial full-screen DamageNotify buffered during `.check()`)
            // before computing `pending` so `watching_holding` resumes never sleep forever.
            cap.pump_typed()?;
            if cap.needs_rebuild() {
                return Ok(());
            }
        }
        let pending = cap.pending();
        hold.look(audience, pending, now);

        let look = Look {
            audience,
            pending,
            now,
            captured,
            min_interval,
        };
        let action = match step(look, pipeline.encoder_view()) {
            Step::Wait(wait, _) => {
                wait_for(wait, cap, &desk)?;
                continue;
            }
            Step::Start(()) => CaptureAction::Start,
            Step::Capture(()) => CaptureAction::Continue(()),
        };

        // Commit viewer participation BEFORE consuming damage or hold timers so
        // `Part::Skipped` never discards accumulated dirty rows.
        let part = desk.plan(gate, chain.head);
        let (slot, plan, waited, t0) = match (&mut pipeline, decide(action, part, pending)) {
            (_, Decision::Abort(_)) => continue,
            (_, Decision::StartKey) => {
                let t0 = Instant::now();
                let waited = hold.take(cap.pending(), t0);
                cap.clear_damage();
                let full = [cap.full()];
                let mut slot_a = Box::new(FrameSlot::new(SlotId::A, w, h));
                cap.capture_into_typed(&mut slot_a.i420, &full)?;
                let slot_b = Box::new(FrameSlot::clone_i420_as(SlotId::B, &slot_a.i420, w, h));
                pipeline = Pipeline::Running {
                    slots: Slots::One(slot_b),
                    sync: SlotSync::clean(w, h),
                };
                (slot_a, FramePlan::Key, waited, t0)
            }
            (Pipeline::Running { slots, sync }, Decision::Continue((), work)) => {
                let Some(mut slot) = slots.take_home() else {
                    continue;
                };
                match work {
                    ContinueWork::KeyClean => {
                        let (waited, t0) =
                            flush_clean_slot(cap, &mut hold, &mut slot, sync, &mut bands)?;
                        (slot, FramePlan::Key, waited, t0)
                    }
                    ContinueWork::KeyWithDamage => {
                        let (waited, t0) =
                            capture_dirty(cap, &mut hold, &mut slot, sync, &mut bands)?;
                        (slot, FramePlan::Key, waited, t0)
                    }
                    ContinueWork::Delta => {
                        let (waited, t0) =
                            capture_dirty(cap, &mut hold, &mut slot, sync, &mut bands)?;
                        (slot, FramePlan::Delta, waited, t0)
                    }
                }
            }
            (Pipeline::Stopped, Decision::Continue(..)) => continue,
        };

        counted(&desk.stats, waited, [t0, Instant::now()]);
        captured = Some(t0);
        let version = chain.name(desk.next_version());
        if stream
            .job_tx
            .send(Job {
                slot,
                version,
                plan,
                origin: waited.origin,
            })
            .is_err()
        {
            return Err(VideoError::EncoderGone);
        }
    }
}
