//! Capture-loop coordination and platform capture/resize seams.

#[cfg(target_os = "linux")]
use super::damage::{ActiveMap, Band, Pending};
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
    fn convert(&self, dst: &mut I420, y0: usize, y1: usize) -> Result<(), String>;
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
) -> Result<(super::pacing::Waited, Instant, Instant), String> {
    let t0 = Instant::now();
    let taken = cap.take_damage_into(&mut slot.active_map);
    let waited = hold.take(taken, t0);
    for band in slot.active_map.dirty_bands() {
        cap.grab(band)?;
    }
    let t1 = Instant::now();
    for band in slot.active_map.dirty_bands() {
        cap.convert(&mut slot.i420, band.y0 as usize, band.y1 as usize)?;
    }
    Ok((waited, t0, t1))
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
    let mut encoder: Encoder<(), Box<FrameSlot>> = Encoder::Stopped(());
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
                Ok(slot) => encoder = Encoder::Running(Buffer::Home(slot)),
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
        let current = std::mem::replace(&mut encoder, Encoder::Running(Buffer::Away));
        let action = match step(look, current) {
            Step::Wait(wait, kept) => {
                encoder = kept;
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
                encoder = kept;
                continue;
            }
            Decision::StartKey => {
                let t0 = Instant::now();
                let waited = hold.take(cap.pending(), t0);
                cap.clear_damage();
                let full = cap.full();
                cap.grab(full)?;
                let t1 = Instant::now();
                let mut slot = Box::new(FrameSlot::new(w, h));
                cap.convert(&mut slot.i420, full.y0 as usize, full.y1 as usize)?;
                (slot, FramePlan::Key, waited, t0, t1)
            }
            Decision::Continue(slot, ContinueWork::KeyClean) => {
                let t0 = Instant::now();
                let waited = hold.take(Pending::Clean, t0);
                (slot, FramePlan::Key, waited, t0, t0)
            }
            Decision::Continue(mut slot, ContinueWork::KeyWithDamage) => {
                let (waited, t0, t1) = capture_dirty(cap, &mut hold, &mut slot)?;
                (slot, FramePlan::Key, waited, t0, t1)
            }
            Decision::Continue(mut slot, ContinueWork::Delta) => {
                let (waited, t0, t1) = capture_dirty(cap, &mut hold, &mut slot)?;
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
