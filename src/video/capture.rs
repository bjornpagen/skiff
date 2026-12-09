//! Capture-loop coordination and platform capture/resize seams.

#[cfg(target_os = "linux")]
use super::damage::{Band, Damage};
#[cfg(target_os = "linux")]
use super::encode::{Job, Stream};
#[cfg(target_os = "linux")]
use super::pacing::{plan, step, Buffer, Encoder, Hold, Look, On, Plan, Planned, Step, Wait};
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
use crate::seat::{wait_any, Chain, Desk, Part, Waitable};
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
    fn damage(&mut self) -> &mut Damage;
    fn take_damage(&mut self) -> Option<Band>;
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
        "capturing {}x{} @ {FRAMERATE} fps as {}, {} threads",
        cap.width,
        cap.height,
        coded.codec(),
        coded.threads
    );
    desk.restart();
    Ok((cap, coded))
}

#[cfg(target_os = "linux")]
pub(crate) fn capture_loop(
    cap: &mut impl Capture,
    coded: av1::Stream,
    desk: Arc<Desk>,
    screen: &mut impl Resize,
) -> Result<(), String> {
    let (w, h) = cap.size();
    let (w, h) = (w as usize, h as usize);
    let interval = Duration::from_secs_f64(1.0 / f64::from(FRAMERATE));
    let min_interval = interval.mul_f64(super::pacing::MIN_INTERVAL_SHARE);
    let mut captured = Instant::now() - interval;
    let stream = Stream::start(&desk, coded)?;
    let mut encoder: Encoder<(), Box<I420>> = Encoder::Stopped(());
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
                width: w,
                height: h,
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
                Ok(buf) => encoder = Encoder::Running(Buffer::Home(buf)),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Err("encoder gone".into()),
            }
        }

        let now = Instant::now();
        let seen = desk.look();
        let audience = chain.audience(seen);
        hold.look(audience, cap.damage().first(), now);
        // Zero timer wakes when seat is empty or viewer is not watching.
        let Some((_, gate)) = seen else {
            wait_for(Wait::Change, cap, &desk)?;
            continue;
        };

        let look = Look {
            audience,
            damage: *cap.damage(),
            now,
            captured,
            min_interval,
        };
        let current = std::mem::replace(&mut encoder, Encoder::Running(Buffer::Away));
        let (mut buf, starting) = match step(look, current) {
            Step::Wait(wait, kept) => {
                encoder = kept;
                wait_for(wait, cap, &desk)?;
                continue;
            }
            Step::Start(()) => (Box::new(I420::new(w, h)), true),
            Step::Capture(buf) => (buf, false),
        };

        let t0 = Instant::now();
        let waited = hold.take(cap.damage().first(), t0);
        let band = match starting {
            true => {
                cap.take_damage();
                Some(cap.full())
            }
            false => cap.take_damage(),
        };
        if let Some(b) = band {
            cap.grab(b)?;
        }
        let t1 = Instant::now();

        let part = desk.plan(gate, chain.head);
        let frame = match (starting, part, plan(part == Part::Starts, band)) {
            (true, Part::Starts, Planned::Send(Plan::Key)) => Plan::Key,
            (
                true,
                Part::Starts | Part::Sent | Part::Skipped,
                Planned::Send(Plan::Key | Plan::Motion) | Planned::Empty,
            ) => {
                encoder = Encoder::Stopped(());
                continue;
            }
            (false, Part::Skipped, Planned::Send(Plan::Key | Plan::Motion) | Planned::Empty)
            | (false, Part::Sent | Part::Starts, Planned::Empty) => {
                encoder = Encoder::Running(Buffer::Home(buf));
                continue;
            }
            (false, Part::Sent | Part::Starts, Planned::Send(frame)) => frame,
        };
        if let Some(b) = band {
            cap.convert(&mut buf, b.y0 as usize, b.y1 as usize)?;
        }
        counted(&desk.stats, waited, [t0, t1, Instant::now()]);
        captured = t0;
        let version = chain.name(desk.next_version());
        if stream
            .job_tx
            .send(Job {
                buf,
                version,
                frame,
                origin: waited.origin,
            })
            .is_err()
        {
            return Err("encoder gone".into());
        }
    }
}
