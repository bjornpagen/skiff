//! Pure capture scheduling, pacing, wait selection, commit decision, and gate-hold accounting.

use super::damage::Pending;
use crate::seat::{Audience, Part};
use std::time::{Duration, Instant};

/// Minimum fraction of one frame interval between successive captures (prevents timer
/// aliasing against the nominal frame cadence).
///
/// @limitKind provisional
/// @owner skiff: src/video/pacing.rs (`MIN_INTERVAL_SHARE`)
/// @unit fraction of one frame interval (`1 / FRAMERATE`)
/// @scope minimum spacing between two capture starts
/// @guards without a floor below 1.0, wake jitter near 1/FRAMERATE misses every other beat;
///   without a floor above 0.0, rapid XDamage bursts would encode above FRAMERATE
/// @measure inspect inter-frame interval histogram on the server at 120 fps under steady scroll
/// @origin carried from the initial pacing loop (8a2e301)
/// @recorded 2026-12-09
pub const MIN_INTERVAL_SHARE: f64 = 0.85;

/// Next capture-loop action chosen by [`step`].
#[derive(Debug, PartialEq, Eq)]
pub enum Step<S, B> {
    Wait(Wait, Encoder<S, B>),
    Start(S),
    Capture(B),
}

/// What the capture loop blocks on before looking again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Change,
    Interval { rest: Duration },
    Gate,
    Buffer,
}

/// Event sources waited on in [`Wait::through`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Event,
    Wake,
}

impl Wait {
    pub fn through(self, poll: impl FnOnce(On, Option<Duration>)) {
        match self {
            Wait::Change => poll(On::Event, None),
            Wait::Interval { rest } => poll(On::Wake, Some(rest)),
            Wait::Gate => poll(On::Event, None),
            Wait::Buffer => poll(On::Wake, None),
        }
    }
}

/// Whether the capture loop's single recycled frame slot is home or currently at the encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffer<B> {
    Home(B),
    Away,
}

/// Capture loop's view of the encoder stream state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder<S, B> {
    Stopped(S),
    Running(Buffer<B>),
}

/// Inputs to one capture scheduling decision.
#[derive(Clone, Copy)]
pub struct Look {
    pub audience: Audience,
    pub pending: Pending,
    pub now: Instant,
    pub captured: Option<Instant>,
    pub min_interval: Duration,
}

/// Pure capture-loop decision: wait, start a fresh stream, or capture into `buf`.
pub fn step<S, B>(look: Look, encoder: Encoder<S, B>) -> Step<S, B> {
    let Look {
        audience,
        pending,
        now,
        captured,
        min_interval,
    } = look;
    match (audience, pending, &encoder) {
        (
            Audience::Nobody,
            Pending::Clean | Pending::Dirty { .. },
            Encoder::Stopped(_) | Encoder::Running(_),
        ) => return Step::Wait(Wait::Gate, encoder),
        (Audience::Chain, Pending::Clean, Encoder::Stopped(_) | Encoder::Running(_))
        | (Audience::Chain, Pending::Dirty { .. }, Encoder::Stopped(_)) => {
            return Step::Wait(Wait::Change, encoder);
        }
        (
            Audience::Starting,
            Pending::Clean | Pending::Dirty { .. },
            Encoder::Stopped(_) | Encoder::Running(_),
        )
        | (Audience::Chain, Pending::Dirty { .. }, Encoder::Running(_)) => {}
    }
    if let Some(captured) = captured {
        let since = now.saturating_duration_since(captured);
        if since < min_interval {
            return Step::Wait(
                Wait::Interval {
                    rest: min_interval - since,
                },
                encoder,
            );
        }
    }
    match encoder {
        Encoder::Stopped(with) => Step::Start(with),
        Encoder::Running(Buffer::Home(buf)) => Step::Capture(buf),
        Encoder::Running(Buffer::Away) => Step::Wait(Wait::Buffer, encoder),
    }
}

/// Capture state handed from [`step`] into [`decide`] once pacing permits a capture.
#[derive(Debug, PartialEq, Eq)]
pub enum CaptureAction<B> {
    Start,
    Continue(B),
}

/// Work performed on a running stream's recycled slot once [`decide`] commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContinueWork {
    /// Resync keyframe when no damage arrived since the previous frame (`slot.i420` is fresh).
    KeyClean,
    /// Resync keyframe with pending damage: convert dirty bands into `slot.i420`, encode key.
    KeyWithDamage,
    /// Delta frame with pending damage: convert dirty bands and encode with active map.
    Delta,
}

/// Final commit decision after [`crate::seat::Desk::plan`], evaluated BEFORE consuming
/// damage or gate-hold timers so `Part::Skipped` never loses dirty pixels.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision<B> {
    /// Abort without touching damage or hold state; restore the returned encoder state.
    Abort(Encoder<(), B>),
    /// Start the stream: clear damage, convert the full framebuffer, encode initial keyframe.
    StartKey,
    /// Reuse `buf` for the committed [`ContinueWork`].
    Continue(B, ContinueWork),
}

/// Pure commit decision combining the paced [`CaptureAction`], viewer [`Part`], and current
/// [`Pending`] damage state.
pub fn decide<B>(action: CaptureAction<B>, part: Part, pending: Pending) -> Decision<B> {
    match (action, part, pending) {
        (CaptureAction::Start, Part::Starts, Pending::Clean | Pending::Dirty { .. }) => {
            Decision::StartKey
        }
        (
            CaptureAction::Start,
            Part::Sent | Part::Skipped,
            Pending::Clean | Pending::Dirty { .. },
        ) => Decision::Abort(Encoder::Stopped(())),
        (CaptureAction::Continue(buf), Part::Skipped, Pending::Clean | Pending::Dirty { .. })
        | (CaptureAction::Continue(buf), Part::Sent, Pending::Clean) => {
            Decision::Abort(Encoder::Running(Buffer::Home(buf)))
        }
        (CaptureAction::Continue(buf), Part::Starts, Pending::Clean) => {
            Decision::Continue(buf, ContinueWork::KeyClean)
        }
        (CaptureAction::Continue(buf), Part::Starts, Pending::Dirty { .. }) => {
            Decision::Continue(buf, ContinueWork::KeyWithDamage)
        }
        (CaptureAction::Continue(buf), Part::Sent, Pending::Dirty { .. }) => {
            Decision::Continue(buf, ContinueWork::Delta)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gateway {
    Open,
    Shut { since: Instant },
}

/// Tracks time during which damage waited solely because the gate was shut / seat empty,
/// excluding link wait from the pipeline's own capture-to-send latency (`pipe_us`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold {
    held: Duration,
    gateway: Gateway,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waited {
    pub gate: Duration,
    pub origin: Instant,
}

fn shut_for(since: Instant, pending: Pending, until: Instant) -> Duration {
    match pending {
        Pending::Dirty { first } => until.saturating_duration_since(since.max(first)),
        Pending::Clean => Duration::ZERO,
    }
}

impl Hold {
    pub fn new() -> Self {
        Self {
            held: Duration::ZERO,
            gateway: Gateway::Open,
        }
    }

    pub fn look(&mut self, audience: Audience, pending: Pending, now: Instant) {
        match (self.gateway, audience) {
            (Gateway::Open, Audience::Nobody) => self.gateway = Gateway::Shut { since: now },
            (Gateway::Shut { since }, Audience::Chain | Audience::Starting) => {
                self.held += shut_for(since, pending, now);
                self.gateway = Gateway::Open;
            }
            (Gateway::Open, Audience::Chain | Audience::Starting)
            | (Gateway::Shut { .. }, Audience::Nobody) => {}
        }
    }

    pub fn take(&mut self, pending: Pending, t0: Instant) -> Waited {
        let shut = match self.gateway {
            Gateway::Open => Duration::ZERO,
            Gateway::Shut { since } => shut_for(since, pending, t0),
        };
        let gate = std::mem::take(&mut self.held) + shut;
        match pending {
            Pending::Dirty { first } => Waited {
                gate,
                origin: first + gate,
            },
            Pending::Clean => Waited {
                gate: Duration::ZERO,
                origin: t0,
            },
        }
    }
}

impl Default for Hold {
    fn default() -> Self {
        Self::new()
    }
}
