//! Pure capture scheduling, pacing, wait selection, and gate-hold accounting.

use super::damage::{Band, Damage};
use crate::seat::Audience;
use std::time::{Duration, Instant};

/// Minimum fraction of one frame interval between successive captures (prevents aliasing).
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

/// Whether the capture loop's single I420 buffer is home or currently at the encoder.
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
    pub damage: Damage,
    pub now: Instant,
    pub captured: Instant,
    pub min_interval: Duration,
}

/// Pure capture-loop decision: wait, start a fresh stream, or capture into `buf`.
pub fn step<S, B>(look: Look, encoder: Encoder<S, B>) -> Step<S, B> {
    let Look {
        audience,
        damage,
        now,
        captured,
        min_interval,
    } = look;
    match (audience, damage, &encoder) {
        (
            Audience::Nobody,
            Damage::None | Damage::Rows { .. },
            Encoder::Stopped(_) | Encoder::Running(_),
        ) => return Step::Wait(Wait::Gate, encoder),
        (Audience::Chain, Damage::None, Encoder::Stopped(_) | Encoder::Running(_))
        | (Audience::Chain, Damage::Rows { .. }, Encoder::Stopped(_)) => {
            return Step::Wait(Wait::Change, encoder);
        }
        (
            Audience::Starting,
            Damage::None | Damage::Rows { .. },
            Encoder::Stopped(_) | Encoder::Running(_),
        )
        | (Audience::Chain, Damage::Rows { .. }, Encoder::Running(_)) => {}
    }
    let since = now.saturating_duration_since(captured);
    if since < min_interval {
        return Step::Wait(
            Wait::Interval {
                rest: min_interval - since,
            },
            encoder,
        );
    }
    match encoder {
        Encoder::Stopped(with) => Step::Start(with),
        Encoder::Running(Buffer::Home(buf)) => Step::Capture(buf),
        Encoder::Running(Buffer::Away) => Step::Wait(Wait::Buffer, encoder),
    }
}

/// What a planned capture sends to the encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Key,
    Motion,
}

/// Outcome of matching capture-plan state with taken damage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Planned {
    Send(Plan),
    Empty,
}

/// Decides whether to send a keyframe, motion delta, or nothing.
pub fn plan(needs_key: bool, band: Option<Band>) -> Planned {
    match (needs_key, band) {
        (true, Some(_) | None) => Planned::Send(Plan::Key),
        (false, Some(_)) => Planned::Send(Plan::Motion),
        (false, None) => Planned::Empty,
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

fn shut_for(since: Instant, first: Option<Instant>, until: Instant) -> Duration {
    first.map_or(Duration::ZERO, |first| {
        until.saturating_duration_since(since.max(first))
    })
}

impl Hold {
    pub fn new() -> Self {
        Self {
            held: Duration::ZERO,
            gateway: Gateway::Open,
        }
    }

    pub fn look(&mut self, audience: Audience, first: Option<Instant>, now: Instant) {
        match (self.gateway, audience) {
            (Gateway::Open, Audience::Nobody) => self.gateway = Gateway::Shut { since: now },
            (Gateway::Shut { since }, Audience::Chain | Audience::Starting) => {
                self.held += shut_for(since, first, now);
                self.gateway = Gateway::Open;
            }
            (Gateway::Open, Audience::Chain | Audience::Starting)
            | (Gateway::Shut { .. }, Audience::Nobody) => {}
        }
    }

    pub fn take(&mut self, first: Option<Instant>, t0: Instant) -> Waited {
        let shut = match self.gateway {
            Gateway::Open => Duration::ZERO,
            Gateway::Shut { since } => shut_for(since, first, t0),
        };
        let gate = std::mem::take(&mut self.held) + shut;
        match first {
            Some(first) => Waited {
                gate,
                origin: first + gate,
            },
            None => Waited {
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
