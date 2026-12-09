//! Capture-loop coordination, double-buffered ping-pong slot ownership (`Slots`), and
//! platform capture/resize seams.

#[cfg(target_os = "linux")]
use super::damage::{ActiveMap, Band, Pending, SlotSync};
#[cfg(target_os = "linux")]
use super::encode::{FramePlan, FrameSlot, Job, Stream};
#[cfg(target_os = "linux")]
use super::pacing::{
    decide, step, Buffer, CaptureAction, ContinueWork, Decision, Encoder, Hold, Look, On, Step,
    Wait,
};
#[cfg(target_os = "linux")]
use super::stats::counted;
#[cfg(target_os = "linux")]
use super::{VideoConfig, FRAMERATE};
#[cfg(target_os = "linux")]
use crate::av1;
#[cfg(target_os = "linux")]
use crate::convert::I420;
use crate::protocol::DisplayWish;
#[cfg(target_os = "linux")]
use crate::seat::{wait_any, Chain, Desk, Waitable};
#[cfg(target_os = "linux")]
use std::sync::{mpsc, Arc};
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

/// Ownership of the capture loop's two ping-pong frame slots (`0`, `1`, or `2` currently home).
///
/// Returned slots are placed at the head (LIFO) so when encoding finishes within one frame
/// interval the capture loop reuses the freshest slot with zero stale-row work, while under
/// sustained 120 fps motion the second slot overlaps conversion with the active encode.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub enum Slots<B> {
    Zero,
    One(B),
    Two(B, B),
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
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
}

/// Platform screen-capture abstraction implemented by `src/x11::Capturer` (and future
/// Quartz/Wayland backends).
#[cfg(target_os = "linux")]
pub trait Capture {
    fn size(&self) -> (u32, u32);
    fn fd(&self) -> Waitable<'_>;
    fn pump(&mut self) -> Result<(), String>;
    fn needs_rebuild(&self) -> bool;
    fn pending(&self) -> Pending;
    fn clear_damage(&mut self);
    fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending;
    fn full(&self) -> Band;
    fn snapshot(&mut self) -> Result<Vec<u8>, String>;
    fn grab(&mut self, band: Band) -> Result<(), String>;
    fn convert(&self, dst: &mut I420, band: Band) -> Result<(), String>;
}

/// Platform dynamic-resolution resize abstraction accepting a scale-aware [`DisplayWish`].
pub trait Resize {
    fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String>;
}

/// Applies a viewer's [`DisplayWish`] to `screen`; returns `true` iff the desktop's actual
/// pixel dimensions changed (requiring a stream rebuild).
pub fn rebuilds_for(screen: &mut impl Resize, wish: DisplayWish, streamed: (u32, u32)) -> bool {
    match screen.resize(wish) {
        Ok(size) => size != streamed,
        Err(e) => {
            log::warn!(
                "resize wish {}x{}@{}/120 failed: {e}",
                wish.width(),
                wish.height(),
                wish.scale_120()
            );
            false
        }
    }
}

#[cfg(target_os = "linux")]
fn wait_for(wait: Wait, cap: &impl Capture, desk: &Desk) -> Result<(), String> {
    let mut waited = Ok(());
    wait.through(|on, timeout| {
        waited = match on {
            On::Event => wait_any([cap.fd(), desk.waker.waitable()], timeout),
            On::Wake => wait_any([desk.waker.waitable()], timeout),
        };
    });
    waited.map_err(|e| format!("the capture loop's wait: {e}"))
}

#[cfg(target_os = "linux")]
pub(crate) fn build(
    cfg: &VideoConfig,
    desk: &Arc<Desk>,
) -> Result<(crate::x11::Capturer, av1::Stream), String> {
    let cap = crate::x11::Capturer::new(&cfg.display, cfg.convert_threads)?;
    let shape = av1::Shape {
        width: cap.width,
        height: cap.height,
    };
    let coded =
        av1::Stream::new(shape, cfg.cores).map_err(|e| format!("no AV1 level holds {:?}", e.0))?;
    log::info!(
        "capturing {}x{} @ {FRAMERATE} fps as {}, {}x{} tiles, {} threads",
        cap.width,
        cap.height,
        coded.codec(),
        coded.tiling.cols(),
        coded.tiling.rows(),
        coded.tiling.threads
    );
    desk.restart();
    Ok((cap, coded))
}

#[cfg(target_os = "linux")]
fn capture_dirty(
    cap: &mut impl Capture,
    hold: &mut Hold,
    slot: &mut FrameSlot,
    sync: &mut SlotSync,
) -> Result<(super::pacing::Waited, Instant, Instant), String> {
    let t0 = Instant::now();
    let taken = cap.take_damage_into(&mut slot.active_map);
    let waited = hold.take(taken, t0);
    let to_convert = sync.prepare_delta(slot.id, slot.active_map.row_spans());
    for band in to_convert.bands() {
        cap.grab(band)?;
    }
    let t1 = Instant::now();
    for band in to_convert.bands() {
        cap.convert(&mut slot.i420, band)?;
    }
    sync.converted(slot.id);
    Ok((waited, t0, t1))
}

#[cfg(target_os = "linux")]
fn flush_clean_slot(
    cap: &mut impl Capture,
    hold: &mut Hold,
    slot: &mut FrameSlot,
    sync: &mut SlotSync,
) -> Result<(super::pacing::Waited, Instant, Instant), String> {
    let t0 = Instant::now();
    let waited = hold.take(Pending::Clean, t0);
    let stale = sync.prepare_clean(slot.id);
    for band in stale.bands() {
        cap.grab(band)?;
    }
    let t1 = Instant::now();
    for band in stale.bands() {
        cap.convert(&mut slot.i420, band)?;
    }
    sync.converted(slot.id);
    Ok((waited, t0, t1))
}

#[cfg(target_os = "linux")]
enum Pipeline {
    Stopped,
    Running {
        slots: Slots<Box<FrameSlot>>,
        sync: SlotSync,
    },
}

#[cfg(target_os = "linux")]
fn restore_pipeline(
    kept: Encoder<(), Box<FrameSlot>>,
    rest: Option<(Slots<Box<FrameSlot>>, SlotSync)>,
) -> Pipeline {
    match (kept, rest) {
        (Encoder::Stopped(()), None) => Pipeline::Stopped,
        (Encoder::Running(Buffer::Home(slot)), Some((slots, sync))) => Pipeline::Running {
            slots: slots.restore(slot),
            sync,
        },
        (Encoder::Running(Buffer::Away), Some((slots, sync))) => Pipeline::Running { slots, sync },
        (Encoder::Stopped(()), Some(_))
        | (Encoder::Running(Buffer::Home(_) | Buffer::Away), None) => {
            unreachable!("encoder view and pipeline state stay in lockstep")
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn capture_loop(
    cap: &mut impl Capture,
    coded: av1::Stream,
    desk: Arc<Desk>,
    screen: &mut impl Resize,
) -> Result<(), String> {
    let (w, h) = cap.size();
    let interval = Duration::from_secs_f64(1.0 / f64::from(FRAMERATE));
    let min_interval = interval.mul_f64(super::pacing::MIN_INTERVAL_SHARE);
    let mut captured = Instant::now() - interval;
    let stream = Stream::start(&desk, coded)?;
    let mut pipeline = Pipeline::Stopped;
    let mut chain = Chain::default();
    let mut hold = Hold::new();

    loop {
        desk.drain_wake();
        if cap.needs_rebuild() {
            return Ok(());
        }
        if let Some(wish) = desk.resize_req.lock().take() {
            if rebuilds_for(screen, wish, cap.size()) {
                return Ok(());
            }
        }
        cap.pump()?;
        if cap.needs_rebuild() {
            return Ok(());
        }
        let snaps = std::mem::take(&mut *desk.snapshots.lock());
        if !snaps.is_empty() {
            let shot = Arc::new(crate::session::query::Snapshot {
                width: w as usize,
                height: h as usize,
                bgrx: cap.snapshot()?,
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
                    pipeline = match pipeline {
                        Pipeline::Running { slots, sync } => Pipeline::Running {
                            slots: slots.give_back(slot),
                            sync,
                        },
                        Pipeline::Stopped => unreachable!("slots exist only once running"),
                    };
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Err("encoder gone".into()),
            }
        }

        let now = Instant::now();
        let seen = desk.look();
        let audience = chain.audience(seen);
        let pending = cap.pending();
        hold.look(audience, pending, now);
        // Zero timer wakes when seat is empty or viewer is not watching.
        let Some((_, gate)) = seen else {
            wait_for(Wait::Change, cap, &desk)?;
            continue;
        };

        let look = Look {
            audience,
            pending,
            now,
            captured,
            min_interval,
        };
        let (enc_view, rest_pipeline) = match pipeline {
            Pipeline::Stopped => (Encoder::Stopped(()), None),
            Pipeline::Running { slots, sync } => match slots.take_one() {
                (Some(slot), rest) => (Encoder::Running(Buffer::Home(slot)), Some((rest, sync))),
                (None, rest) => (Encoder::Running(Buffer::Away), Some((rest, sync))),
            },
        };
        let action = match step(look, enc_view) {
            Step::Wait(wait, kept) => {
                pipeline = restore_pipeline(kept, rest_pipeline);
                wait_for(wait, cap, &desk)?;
                continue;
            }
            Step::Start(()) => CaptureAction::Start,
            Step::Capture(slot) => CaptureAction::Continue(slot),
        };

        // Commit viewer participation BEFORE consuming damage or hold timers so
        // `Part::Skipped` never discards accumulated dirty rows.
        let part = desk.plan(gate, chain.head);
        let (slot, plan, waited, t0, t1) = match decide(action, part, pending) {
            Decision::Abort(kept) => {
                pipeline = restore_pipeline(kept, rest_pipeline);
                continue;
            }
            Decision::StartKey => {
                let t0 = Instant::now();
                let waited = hold.take(cap.pending(), t0);
                cap.clear_damage();
                let full = cap.full();
                cap.grab(full)?;
                let t1 = Instant::now();
                let mut slot0 = Box::new(FrameSlot::new(0, w, h));
                cap.convert(&mut slot0.i420, full)?;
                let slot1 = Box::new(FrameSlot::new(1, w, h));
                pipeline = Pipeline::Running {
                    slots: Slots::One(slot1),
                    sync: SlotSync::after_start(w, h),
                };
                (slot0, FramePlan::Key, waited, t0, t1)
            }
            Decision::Continue(mut slot, ContinueWork::KeyClean) => {
                let Some((rest, mut sync)) = rest_pipeline else {
                    unreachable!("Continue implies running pipeline");
                };
                let (waited, t0, t1) = flush_clean_slot(cap, &mut hold, &mut slot, &mut sync)?;
                pipeline = Pipeline::Running { slots: rest, sync };
                (slot, FramePlan::Key, waited, t0, t1)
            }
            Decision::Continue(mut slot, ContinueWork::KeyWithDamage) => {
                let Some((rest, mut sync)) = rest_pipeline else {
                    unreachable!("Continue implies running pipeline");
                };
                let (waited, t0, t1) = capture_dirty(cap, &mut hold, &mut slot, &mut sync)?;
                pipeline = Pipeline::Running { slots: rest, sync };
                (slot, FramePlan::Key, waited, t0, t1)
            }
            Decision::Continue(mut slot, ContinueWork::Delta) => {
                let Some((rest, mut sync)) = rest_pipeline else {
                    unreachable!("Continue implies running pipeline");
                };
                let (waited, t0, t1) = capture_dirty(cap, &mut hold, &mut slot, &mut sync)?;
                pipeline = Pipeline::Running { slots: rest, sync };
                (slot, FramePlan::Delta, waited, t0, t1)
            }
        };

        counted(&desk.stats, waited, [t0, t1, Instant::now()]);
        captured = t0;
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
            return Err("encoder gone".into());
        }
    }
}
