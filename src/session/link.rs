//! Delivery tracking and capture gate (`Gate`, `Outstanding`) keyed solely by video frame
//! `version: u32` (no `Sequence`, no audio on the video lane).
//!
//! A lane's gate is `Open` while the oldest unacknowledged video frame was queued no longer
//! ago than `fastest + RESPONSE` (`RESPONSE` before the first `Took`).

use crate::protocol::Coding;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Response-time threshold beyond the path's own fastest RTT (120 ms).
///
/// @limitKind measured
/// @owner skiff: src/session/link.rs (`RESPONSE`)
/// @unit milliseconds
/// @scope extra ACK slack above the lane's measured fastest RTT before `Outstanding::gate` reports `Gate::Late`
/// @evidence live `skiff stats` over a wide-area Wi-Fi connection
/// @observed 2026-12-09
/// @environment tablet on 802.11 Wi-Fi with power-save mode (PSM), QUIC tunnel to a remote host
/// @workload interactive terminal and Claude Code sessions over Wi-Fi
/// @result a single 802.11 100 TU DTIM beacon interval is 102.4 ms, causing 6 false-positive
///   `Gate::Late` stalls at the previous 100 ms threshold on an uncongested link
/// @decision raise `RESPONSE` from 100 ms to 120 ms (~17.6 ms headroom above one 102.4 ms DTIM
///   beacon) while still catching true congestion or radio holes promptly
/// @revalidate if live `skiff stats` on Wi-Fi still logs spurious `gate_wait` stalls or if a
///   multi-DTIM power-save mode is observed
pub const RESPONSE: Duration = Duration::from_millis(120);

/// Whether the lane accepts another video capture now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Open,
    Late,
}

/// The original enqueue time stays with a frame through local writes and
/// acknowledgment, so socket backpressure still counts against the gate.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ticket {
    pub version: u32,
    pub coding: Coding,
    pub at: Instant,
    pub bytes: u64,
}

/// Completely written frames waiting for the viewer, oldest first.
#[derive(Clone, Debug, Default)]
pub struct Outstanding {
    frames: VecDeque<Ticket>,
    fastest: Option<Duration>,
}

/// A frame acknowledged by `Up::Took`: coding, wire byte size, and round-trip flight time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub version: u32,
    pub coding: Coding,
    pub bytes: u64,
    pub time: Duration,
}

/// Maximum initial RTT baseline accepted for `fastest` before tighter samples arrive,
/// preventing a multi-second radio hole on the opening frame from disabling [`Gate::Late`]
/// while still accommodating high-latency intercontinental paths (up to 400 ms RTT).
pub const MAX_FASTEST_BASELINE: Duration = Duration::from_millis(500);

/// `skiff stats` summary of the active lane's link state.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct Stats {
    pub outstanding_bytes: u64,
    pub outstanding_frames: usize,
    /// Includes a partially written first frame. Wire bytes exclude its written prefix.
    pub queued_frames: usize,
    pub queued_wire_bytes: usize,
    pub awaiting_took_frames: usize,
    pub superseded_frames: u64,
    #[serde(rename = "fastest_us", serialize_with = "micros")]
    pub fastest: Option<Duration>,
    pub gate: Gate,
}

fn micros<S: serde::Serializer>(time: &Option<Duration>, to: S) -> Result<S::Ok, S::Error> {
    match time {
        Some(time) => to.serialize_some(&time.as_micros()),
        None => to.serialize_none(),
    }
}

impl Outstanding {
    pub(super) fn sent(&mut self, frame: Ticket) {
        self.frames.push_back(frame);
    }

    /// Acknowledges `version` and every earlier frame in flight on this lane.
    ///
    /// Once a baseline is established, `fastest` only tightens (`min`), and the initial
    /// baseline is clamped to [`MAX_FASTEST_BASELINE`], so a multi-second radio hole on a
    /// solitary frame can never inflate `allowed()` and disable [`Gate::Late`].
    pub fn took(&mut self, version: u32, now: Instant, mut taken: impl FnMut(Taken)) {
        if let Some(at) = self.frames.iter().position(|s| s.version == version) {
            for frame in self.frames.drain(..=at) {
                let time = now.saturating_duration_since(frame.at);
                self.fastest = Some(match self.fastest {
                    None => time.min(MAX_FASTEST_BASELINE),
                    Some(fastest) => fastest.min(time),
                });
                taken(Taken {
                    version: frame.version,
                    coding: frame.coding,
                    bytes: frame.bytes,
                    time,
                });
            }
        }
    }

    pub fn allowed(&self) -> Duration {
        match self.fastest {
            Some(fastest) => fastest.saturating_add(RESPONSE),
            None => RESPONSE,
        }
    }

    pub fn gate(&self, now: Instant, queued_at: Option<Instant>) -> Gate {
        let oldest = self.frames.front().map(|f| f.at).or(queued_at);
        if oldest.is_some_and(|at| now.saturating_duration_since(at) > self.allowed()) {
            Gate::Late
        } else {
            Gate::Open
        }
    }

    pub(super) fn stats<'a>(
        &'a self,
        now: Instant,
        queued: impl ExactSizeIterator<Item = &'a Ticket>,
        queued_wire_bytes: usize,
        superseded_frames: u64,
    ) -> Stats {
        let queued_frames = queued.len();
        let mut queued = queued.peekable();
        let gate = self.gate(now, queued.peek().map(|frame| frame.at));
        Stats {
            outstanding_bytes: self.frames.iter().chain(queued).map(|f| f.bytes).sum(),
            outstanding_frames: self.frames.len() + queued_frames,
            queued_frames,
            queued_wire_bytes,
            awaiting_took_frames: self.frames.len(),
            superseded_frames,
            fastest: self.fastest,
            gate,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Gate, Outstanding};
    use crate::protocol::Coding;
    use crate::xorshift::Xorshift;
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    #[derive(Default)]
    pub(crate) struct Link {
        on: Outstanding,
    }

    impl Link {
        pub(crate) fn sent(&mut self, version: u32, bytes: u64, now: Instant) {
            self.on.sent(super::Ticket {
                version,
                coding: Coding::Delta,
                bytes,
                at: now,
            });
        }

        pub(crate) fn took(&mut self, version: u32, now: Instant) {
            self.on.took(version, now, |_| {});
        }

        pub(crate) fn gate(&self, now: Instant) -> Gate {
            self.on.gate(now, None)
        }

        pub(crate) fn allowed(&self) -> Duration {
            self.on.allowed()
        }

        pub(crate) fn oldest(&self) -> Option<Instant> {
            self.on.frames.front().map(|sent| sent.at)
        }
    }

    /// Simulated network path oracle for delivery/pacing tests.
    pub(crate) struct Simulated {
        pub(crate) rate: u64,
        pub(crate) delay: Duration,
        pub(crate) holes: Option<(Duration, Duration)>,
        epoch: Instant,
        pub(crate) free: Instant,
        pub(crate) tooks: VecDeque<(Instant, u32)>,
    }

    impl Simulated {
        pub(crate) fn new(rate: u64, delay: Duration, now: Instant) -> Simulated {
            Simulated {
                rate,
                delay,
                holes: None,
                epoch: now,
                free: now,
                tooks: VecDeque::new(),
            }
        }

        pub(crate) fn time(&self, bytes: u64) -> Duration {
            let nanos = u128::from(bytes) * 1_000_000_000 / u128::from(self.rate);
            Duration::from_nanos(nanos as u64)
        }

        fn hole(&self, at: Instant) -> Option<(Instant, Instant)> {
            let (period, length) = self.holes?;
            let since = at - self.epoch;
            let n = (since.as_nanos() / period.as_nanos()) as u32;
            let began = self.epoch + period * n;
            (n > 0 && at < began + length).then_some((began, began + length))
        }

        fn next_hole(&self, at: Instant) -> Option<Instant> {
            let (period, _) = self.holes?;
            let since = at - self.epoch;
            let n = (since.as_nanos() / period.as_nanos()) as u32;
            Some(self.epoch + period * (n + 1))
        }

        fn done(&self, from: Instant, work: Duration) -> Instant {
            let (mut at, mut left) = (from, work);
            loop {
                if let Some((_, ends)) = self.hole(at) {
                    at = ends;
                }
                match self.next_hole(at) {
                    Some(next) if at + left > next => {
                        left -= next - at;
                        at = next;
                    }
                    Some(_) | None => return at + left,
                }
            }
        }

        pub(crate) fn send(
            &mut self,
            version: u32,
            bytes: u64,
            jitter: Duration,
            now: Instant,
        ) -> Instant {
            if self.free <= now {
                self.free = now;
            }
            self.free = self.done(self.free, self.time(bytes));
            let told = self.free + self.delay + jitter;
            let told = self.hole(told).map_or(told, |(_, ends)| ends);
            let told = self.tooks.back().map_or(told, |(last, _)| told.max(*last));
            self.tooks.push_back((told, version));
            told
        }

        pub(crate) fn tell(&mut self, now: Instant, mut took: impl FnMut(u32, Instant)) {
            while let Some((at, version)) = self.tooks.front().copied().filter(|(at, _)| *at <= now)
            {
                self.tooks.pop_front();
                took(version, at);
            }
        }
    }

    const INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / crate::video::FRAMERATE as u64);

    fn any_path(rng: &mut Xorshift, now: Instant) -> Simulated {
        let rate = 20_000u64 << rng.below(11);
        let rate = rate + rng.below(rate);
        Simulated::new(rate, Duration::from_micros(rng.range(1_000, 400_000)), now)
    }

    #[test]
    fn a_path_that_carries_the_stream_holds_no_frame_back() {
        let mut rng = Xorshift::new(0x7137_449f_23ef_65cd);
        let start = Instant::now();
        for case in 0..40 {
            let mut path = any_path(&mut rng, start);
            let rate = path.rate;
            let most = (rate / 120).max(2);
            let mut sizes = rng.clone();
            let whole = [rate / 5, rate / 50][case % 2];
            let mut first = Some(1 + sizes.below(whole));
            let mut link = Link::default();
            let mut now = start;
            let mut next = 0u32;
            let mut after_first = 0usize;
            let mut seen_first = false;
            while now < start + Duration::from_secs(10) {
                path.tell(now, |v, at| {
                    link.took(v, at);
                    seen_first = true;
                });
                if link.gate(now) == Gate::Late {
                    if seen_first {
                        after_first += 1;
                    }
                    now += INTERVAL;
                    continue;
                }
                let bytes = first.take().unwrap_or_else(|| 1 + sizes.below(most - 1));
                link.sent(next, bytes, now);
                path.send(next, bytes, Duration::ZERO, now);
                next += 1;
                now += INTERVAL;
            }
            assert_eq!(after_first, 0, "case {case}: held after first took");
        }
    }

    #[test]
    fn whatever_the_path_does_what_is_on_the_way_is_young() {
        let mut rng = Xorshift::new(0x2f0b_4a3c_9e1d_7755);
        let start = Instant::now();
        for case in 0..40 {
            let mut path = any_path(&mut rng, start);
            let period = rng.range(2_000, 5_000);
            path.holes = Some((
                Duration::from_millis(period),
                Duration::from_millis(rng.range(200, period / 2)),
            ));
            let carried = (path.rate / 60).max(2);
            let mut link = Link::default();
            let mut now = start;
            let mut next = 0u32;
            let mut sent = 0usize;
            while now < start + Duration::from_secs(15) {
                path.tell(now, |v, at| link.took(v, at));
                if link.gate(now) == Gate::Open {
                    if let Some(oldest) = link.oldest() {
                        assert!(now - oldest <= link.allowed(), "case {case}");
                    }
                    let bytes = 1 + rng.below(carried * 3);
                    link.sent(next, bytes, now);
                    path.send(next, bytes, Duration::ZERO, now);
                    next += 1;
                    sent += 1;
                }
                now += INTERVAL;
            }
            assert!(sent > 10, "case {case}: lane starved");
        }
    }

    #[test]
    fn radio_hole_on_alone_frame_does_not_disable_gate_late() {
        let t0 = Instant::now();
        let mut link = Link::default();

        // First frame encounters a 5 s radio hole: baseline is clamped to MAX_FASTEST_BASELINE.
        link.sent(0, 1024, t0);
        link.took(0, t0 + Duration::from_secs(5));
        assert!(link.allowed() <= super::MAX_FASTEST_BASELINE + super::RESPONSE);

        // Normal 20 ms RTT frame tightens baseline.
        let t1 = t0 + Duration::from_secs(6);
        link.sent(1, 1024, t1);
        link.took(1, t1 + Duration::from_millis(20));
        assert_eq!(link.allowed(), Duration::from_millis(20) + super::RESPONSE);

        // Subsequent alone frame hits a 5 s radio hole: fastest must NOT inflate!
        let t2 = t1 + Duration::from_secs(1);
        link.sent(2, 1024, t2);
        link.took(2, t2 + Duration::from_secs(5));
        assert_eq!(link.allowed(), Duration::from_millis(20) + super::RESPONSE);

        // Gate still trips Late promptly once allowed() elapses.
        let t3 = t2 + Duration::from_secs(6);
        link.sent(3, 1024, t3);
        assert_eq!(link.gate(t3 + Duration::from_millis(100)), Gate::Open);
        assert_eq!(link.gate(t3 + Duration::from_millis(200)), Gate::Late);
    }
}
