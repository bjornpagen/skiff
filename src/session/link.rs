//! Delivery, as it is told: what a session's lane was sent and has not been told taken, the
//! least time a frame of the lane was on the way, and whether a capture may start.
//!
//! The daemon's socket says nothing of what arrived: the transport's flow-control window
//! accepts megabytes past a hole in the stream. So the page says when it took each of the
//! lane's frames (a video update or an Opus packet: both cross the same path), the relay
//! says so on the control stream (`wire::Up::Took`), and what is on the way is exactly what
//! was sent and no took has named yet ([`Outstanding`]).
//!
//! A lane's gate ([`Gate`], [`Outstanding::gate`]) is open, and the lane takes the next
//! capture, while the oldest frame on the way went onto the lane no longer ago than the
//! lane's fastest frame was on the way, and [`RESPONSE`]. That is the whole rule. Nothing
//! states the lane's path and nothing is configured: all that is known of it is what the
//! tooks show, and on a path that delivers what it is sent no frame is far behind the
//! fastest. A path that stalls, or carries less than it is sent, shows as a frame later
//! than that: the gate shuts, the captures planned meanwhile go on without the lane, and
//! it opens at the took that leaves nothing so late on the way, to the screen as it then
//! is.
//!
//! The fastest is the least time a frame was on the way, from its going onto the lane to
//! its took, since the lane last had nothing on the way: a frame that goes onto a lane at
//! rest waits behind nothing of the lane's own, so its time is the path's as it now is,
//! and it is taken in place of whatever the lane showed before. So a path whose round trip
//! grows is held to the old one for one flight, which empties the lane, and to its own
//! from then (held to the least ever seen, such a lane ran at half its rate for good:
//! `video`'s simulated sessions). Before a lane's first took its fastest is no time at
//! all: a new lane is sent what [`RESPONSE`] lets go, and then waits for a took.
//!
//! So what is on the way was all sent within the fastest time and [`RESPONSE`] of the
//! oldest of it, whatever the path does; and a shut gate opens only at a took, never by
//! time passing, which is why the capture loop waits on it with no time. Each lane's gate
//! is its own: a capture goes while any watching lane's is open, and is sent only to those
//! (`hub::planned`); a lane whose gate is shut is passed by, and holds no other back.
//!
//! Every frame is coded whole, at one quality (`av1`): the gate alone bounds what is in
//! flight on its lane, by passing the lane by while it is shut, never by shrinking a frame.
//!
//! Everything here is a function of state and one event, with the time an argument:
//! nothing reads a clock. A lane's events come in time order: each is given a time no
//! earlier than the one before it. The session's lock orders them and the clock is read
//! under it (`hub::Client`), so a later time less an earlier one is taken as it is.

use crate::wire::{Coding, Sequence, Track};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long a change may take to appear, beyond the path's own time, before it reads as
/// lag: how far past the fastest frame's time on the way a frame may be before the lane is
/// late.
///
/// @limitKind published
/// @owner the response-time literature (Miller 1968; Card, Robertson and Mackinlay 1991), as
/// Nielsen states it
/// @unit milliseconds
/// @scope every lane's lateness
/// @constraint advisory threshold: the limit of a response that feels instantaneous
/// @source https://www.nngroup.com/articles/response-times-3-important-limits/ "0.1 second
/// is about the limit for having the user feel that the system is reacting instantaneously"
/// @verified 2026-11-18
pub const RESPONSE: Duration = Duration::from_millis(100);

/// Whether a lane takes a capture now: a capture planned while it is open is sent it, and
/// goes for it; one planned while it is late goes on without it (`hub::planned`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    /// Nothing on the way is late.
    Open,
    /// A frame has been on the way longer than the lane's fastest frame was, and
    /// [`RESPONSE`]: the path has stalled, or carries less than it was sent.
    Late,
}

/// What a lane carried: a video update, coded as it was, or an Opus packet. An update's
/// time to its took and a packet's are told apart, and a keyframe's from the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carried {
    Update(Coding),
    Packet,
}

impl Carried {
    /// The track the lane carries it on.
    pub fn track(self) -> Track {
        match self {
            Carried::Update(_) => Track::Video,
            Carried::Packet => Track::Audio,
        }
    }
}

/// A frame (a video update or an Opus packet) sent on a lane and not yet told taken.
#[derive(Clone, Copy, Debug)]
pub struct Sent {
    pub sequence: Sequence,
    pub carried: Carried,
    pub at: Instant,
    pub bytes: u64,
    /// It went onto a lane with nothing on the way: its time to its took is the path's as
    /// it then is, behind nothing of the lane's own.
    pub alone: bool,
}

/// What a lane was sent and has not been told taken, oldest first, and its fastest frame's
/// time on the way. It is the lane's: a new lane starts with nothing on the way and no
/// took, whatever the lane before it was sent and showed.
#[derive(Clone, Debug, Default)]
pub struct Outstanding {
    frames: VecDeque<Sent>,
    /// The least time a frame was on the way, from its going onto the lane to its took,
    /// since the lane last had nothing on the way; none before the lane's first took.
    fastest: Option<Duration>,
}

/// A frame a took took: what it was, its bytes, and how long it was on the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub carried: Carried,
    pub bytes: u64,
    pub time: Duration,
}

/// What `voxl stats` says of a lane's link.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct Stats {
    pub outstanding_bytes: u64,
    pub outstanding_frames: usize,
    /// The lane's fastest frame's time on the way; null before its first took.
    #[serde(rename = "fastest_us", serialize_with = "micros")]
    pub fastest: Option<Duration>,
    pub gate: Gate,
}

/// A time as `voxl stats` says it: in microseconds.
fn micros<S: serde::Serializer>(time: &Option<Duration>, to: S) -> Result<S::Ok, S::Error> {
    match time {
        Some(time) => to.serialize_some(&time.as_micros()),
        None => to.serialize_none(),
    }
}

impl Outstanding {
    /// A frame that is `carried` of `bytes`, named `sequence`, went onto the lane at `now`.
    pub fn sent(&mut self, sequence: Sequence, carried: Carried, bytes: u64, now: Instant) {
        let alone = self.frames.is_empty();
        self.frames.push_back(Sent {
            sequence,
            carried,
            at: now,
            bytes,
            alone,
        });
    }

    /// The page took the frame named `sequence`, and so every frame the lane carried before
    /// it: they are on the way no longer. If no frame on the way has that name, nothing
    /// is taken: a took of a lane since replaced, or of nothing ever sent. The took came at
    /// `now`: `taken` is told each frame it took, what it was, its bytes and how long it was
    /// on the way, from its going onto the lane to this took (`voxl stats`' `took`). This is
    /// where a took
    /// meets its send, so it is the one place that time is known, and where the lane's
    /// fastest is kept: the time of a frame that went onto the lane at rest, or the least
    /// since.
    pub fn took(&mut self, sequence: Sequence, now: Instant, mut taken: impl FnMut(Taken)) {
        if let Some(at) = self.frames.iter().position(|s| s.sequence == sequence) {
            for frame in self.frames.drain(..=at) {
                let time = now - frame.at;
                self.fastest = Some(match (frame.alone, self.fastest) {
                    (true, _) | (false, None) => time,
                    (false, Some(fastest)) => fastest.min(time),
                });
                taken(Taken {
                    carried: frame.carried,
                    bytes: frame.bytes,
                    time,
                });
            }
        }
    }

    /// The bytes on the way.
    pub fn bytes(&self) -> u64 {
        self.frames.iter().map(|s| s.bytes).sum()
    }

    /// How long a frame may be on the way before the lane is late: the fastest frame's time
    /// and [`RESPONSE`]; [`RESPONSE`] alone before the lane's first took.
    pub fn allowed(&self) -> Duration {
        match self.fastest {
            Some(fastest) => fastest.saturating_add(RESPONSE),
            None => RESPONSE,
        }
    }

    /// Whether a capture may start at `now`. With nothing on the way, it may; with frames
    /// on the way, while the oldest of them has been on the way no longer than is allowed
    /// ([`Outstanding::allowed`]). Time alone only ever shuts it: what opens a shut gate is
    /// the took of the frame that is late.
    pub fn gate(&self, now: Instant) -> Gate {
        match self.frames.front() {
            None => Gate::Open,
            Some(oldest) => match now - oldest.at > self.allowed() {
                true => Gate::Late,
                false => Gate::Open,
            },
        }
    }

    /// What `voxl stats` says of it at `now`.
    pub fn stats(&self, now: Instant) -> Stats {
        Stats {
            outstanding_bytes: self.bytes(),
            outstanding_frames: self.frames.len(),
            fastest: self.fastest,
            gate: self.gate(now),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Carried, Gate, Outstanding, RESPONSE};
    use crate::wire::{Coding, Sequence};
    use crate::xorshift::Xorshift;
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    /// A lane's link as its sender holds it.
    #[derive(Default)]
    pub(crate) struct Link {
        on: Outstanding,
    }

    impl Link {
        /// An update goes onto the lane.
        pub(crate) fn sent(&mut self, sequence: Sequence, bytes: u64, now: Instant) {
            self.on
                .sent(sequence, Carried::Update(Coding::Delta), bytes, now);
        }

        pub(crate) fn took(&mut self, sequence: Sequence, now: Instant) {
            self.on.took(sequence, now, |_| {});
        }

        pub(crate) fn gate(&self, now: Instant) -> Gate {
            self.on.gate(now)
        }

        /// How long a frame may be on the way before the lane is late.
        pub(crate) fn allowed(&self) -> std::time::Duration {
            self.on.allowed()
        }

        /// When the oldest frame on the way went.
        pub(crate) fn oldest(&self) -> Option<Instant> {
            self.on.frames.front().map(|sent| sent.at)
        }
    }

    /// A path a test sends frames through: it takes bytes at `rate`, one frame after
    /// another, and each is told taken `delay` after its last byte is through (the round
    /// trip, both ways), later by the frame's own jitter, and never before the frame before.
    /// With `holes`, it goes silent both ways for a length of time every period: nothing
    /// moves through it then, and nothing is told. It is the tests' oracle of a path, apart
    /// from whatever the link knows of it. Every time it is given is no earlier than its
    /// `epoch`, and each no earlier than the one before.
    pub(crate) struct Simulated {
        /// Bytes a second.
        pub(crate) rate: u64,
        pub(crate) delay: Duration,
        /// How often it goes silent, and for how long, counted from `epoch`.
        pub(crate) holes: Option<(Duration, Duration)>,
        epoch: Instant,
        /// When the path is through with what it was given.
        pub(crate) free: Instant,
        /// The tooks to come, in order: when, and of which frame.
        pub(crate) tooks: VecDeque<(Instant, Sequence)>,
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

        /// The time `bytes` take of it.
        pub(crate) fn time(&self, bytes: u64) -> Duration {
            let nanos = u128::from(bytes) * 1_000_000_000 / u128::from(self.rate);
            Duration::from_nanos(nanos as u64)
        }

        /// The silence `at` falls in, if any: when it began and when it ends.
        fn hole(&self, at: Instant) -> Option<(Instant, Instant)> {
            let (period, length) = self.holes?;
            let since = at - self.epoch;
            let n = (since.as_nanos() / period.as_nanos()) as u32;
            let began = self.epoch + period * n;
            (n > 0 && at < began + length).then_some((began, began + length))
        }

        /// The silence that begins next after `at`.
        fn next_hole(&self, at: Instant) -> Option<Instant> {
            let (period, _) = self.holes?;
            let since = at - self.epoch;
            let n = (since.as_nanos() / period.as_nanos()) as u32;
            Some(self.epoch + period * (n + 1))
        }

        /// When `work` of the path's time is done, begun at `from`: silences add to it.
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

        /// How much of the time from `from` to `to` the path was silent.
        pub(crate) fn silent(&self, from: Instant, to: Instant) -> Duration {
            let Some((period, length)) = self.holes else {
                return Duration::ZERO;
            };
            let first = ((from - self.epoch).as_nanos() / period.as_nanos()) as u32;
            // The silences that overlap `from..to`: each counts for the part within it.
            (first.max(1)..)
                .map(|n| self.epoch + period * n)
                .take_while(|began| *began < to)
                .filter(|began| *began + length > from)
                .map(|began| (began + length).min(to) - began.max(from))
                .sum()
        }

        /// A frame is given to it at `now`: its took is to come, at the time returned.
        pub(crate) fn send(
            &mut self,
            sequence: Sequence,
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
            self.tooks.push_back((told, sequence));
            told
        }

        /// The tooks due by `now` are told to `took`, each with its time, in order.
        pub(crate) fn tell(&mut self, now: Instant, mut took: impl FnMut(Sequence, Instant)) {
            while let Some((at, sequence)) =
                self.tooks.front().copied().filter(|(at, _)| *at <= now)
            {
                self.tooks.pop_front();
                took(sequence, at);
            }
        }
    }

    /// A frame a test sent: when, when it was told taken, its bytes, and by the path's own
    /// word how many frames were on the way as it went and how long one might then be.
    struct Frame {
        sent: Instant,
        took: Instant,
        bytes: u64,
        ahead: usize,
        allowed: Duration,
    }

    /// What a viewer that wants every frame saw of its lane: the frames that went, and how
    /// its gate stood at the looks that sent none.
    struct Streamed {
        frames: Vec<Frame>,
        /// Looks the gate was shut at before the lane's first took, and after it.
        held: (usize, usize),
    }

    /// The time between a viewer's frames, in these tests: a sixtieth of a second.
    const INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

    /// A viewer that wants every frame: a frame of `size()` at every [`INTERVAL`] the gate
    /// is open at, from `from` for `long`, over `path`, whose own word is the oracle. At
    /// every look:
    /// - with nothing on the way, the gate is open: a lane is never worse off than sent one
    ///   frame at a time;
    /// - a frame goes only while everything on the way went within the least time the path
    ///   has told a frame taken in since it last had none of the lane's, and [`RESPONSE`]
    ///   (within [`RESPONSE`], before it has told any);
    /// - a shut gate is still shut the instant before the next took comes: nothing opens it
    ///   but a took, so the capture loop, which waits on it with no time, misses nothing.
    fn stream(
        path: &mut Simulated,
        (from, long): (Instant, Duration),
        mut size: impl FnMut() -> u64,
    ) -> Streamed {
        let mut link = Link::default();
        let mut frames: Vec<Frame> = Vec::new();
        // The frames on the way, by the path's word: when each went, and whether nothing
        // was on the way then.
        let mut on: VecDeque<(Sequence, Instant, bool)> = VecDeque::new();
        // The least time the path has told a frame taken in, since it last had none.
        let mut fastest: Option<Duration> = None;
        let mut held = (0, 0);
        let (mut now, mut next) = (from, 0);
        while now < from + long {
            path.tell(now, |sequence, at| {
                link.took(sequence, at);
                while let Some((name, sent, alone)) = on.pop_front() {
                    fastest = Some(match (alone, fastest) {
                        (true, _) | (false, None) => at - sent,
                        (false, Some(f)) => f.min(at - sent),
                    });
                    if name == sequence {
                        break;
                    }
                }
            });
            let allowed = fastest.map_or(RESPONSE, |f| f + RESPONSE);
            assert_eq!(link.allowed(), allowed, "the fastest, by the path's word");
            match (link.gate(now), on.front()) {
                (Gate::Open, None) => {}
                (Gate::Open, Some((_, oldest, _))) => {
                    assert!(now - *oldest <= allowed, "{:?} on the way", now - *oldest);
                }
                (Gate::Late, None) => panic!("a gate shut with nothing on the way"),
                (Gate::Late, Some(_)) => {
                    let (told, _) = *path.tooks.front().expect("a took to come");
                    assert!(told > now, "a took the path was not asked for");
                    let before = told - Duration::from_nanos(1);
                    assert_eq!(link.gate(before), Gate::Late, "time opened a shut gate");
                    match fastest {
                        None => held.0 += 1,
                        Some(_) => held.1 += 1,
                    }
                    now += INTERVAL;
                    continue;
                }
            }
            let (sequence, bytes) = (Sequence(next), size());
            next += 1;
            link.sent(sequence, bytes, now);
            let ahead = on.len();
            on.push_back((sequence, now, ahead == 0));
            let took = path.send(sequence, bytes, Duration::ZERO, now);
            frames.push(Frame {
                sent: now,
                took,
                bytes,
                ahead,
                allowed,
            });
            now += INTERVAL;
        }
        Streamed { frames, held }
    }

    /// A path of any rate from 20 KB/s to 40 MB/s and any round trip from 1 to 400 ms.
    fn any_path(rng: &mut Xorshift, now: Instant) -> Simulated {
        let rate = 20_000u64 << rng.below(11);
        let rate = rate + rng.below(rate);
        Simulated::new(rate, Duration::from_micros(rng.range(1_000, 400_000)), now)
    }

    /// A path that carries the stream holds no frame of it back, and shows each within its
    /// own time and the response time. A viewer wants every frame of a desktop that never
    /// stops moving, over generated paths (20 KB/s to 40 MB/s, round trips of 1 to 400 ms),
    /// none of which is told to the link: a first frame, a whole screen, of up to a fifth
    /// of a second of the path (or a fiftieth), then a frame every sixtieth of a second, each of up to half
    /// of what the path carries in that time. On a virtual clock, with the path's own word
    /// as the oracle:
    /// - once the lane's first frame is told taken, the gate is never shut again: every
    ///   frame wanted goes;
    /// - before that, it is shut only at looks more than the response time after the first
    ///   frame went, on the paths that take longer than that to show a whole screen;
    /// - every frame sent after the first took is told taken within the path's round trip
    ///   and the response time.
    #[test]
    fn a_path_that_carries_the_stream_holds_no_frame_back() {
        let mut rng = Xorshift::new(0x7137_449f_23ef_65cd);
        let start = Instant::now();
        let (mut waited, mut at_once, mut sent) = (0, 0, 0);
        for case in 0..80 {
            let mut path = any_path(&mut rng, start);
            let (rate, delay) = (path.rate, path.delay);
            // Half of what the path carries in the time between two frames.
            let most = (rate / 120).max(2);
            let mut sizes = rng.clone();
            // A whole screen: of up to a fifth of a second of the path, or a tenth of that.
            let whole = [rate / 5, rate / 50][case % 2];
            let mut first = Some(1 + sizes.below(whole));
            let long = Duration::from_secs(20);
            let streamed = stream(&mut path, (start, long), || {
                first.take().unwrap_or_else(|| 1 + sizes.below(most - 1))
            });
            let (before, after) = streamed.held;
            assert_eq!(after, 0, "case {case}: held at {rate} B/s, {delay:?}");
            let shown = streamed.frames[0].took;
            // The first look past the response time: the first the gate can be shut at.
            let past = (1..)
                .map(|n| INTERVAL * n)
                .find(|at| *at > RESPONSE)
                .expect("a look past the response time");
            let late = shown - start > past;
            assert_eq!(before > 0, late, "case {case}: {before} looks held");
            waited += usize::from(late);
            at_once += usize::from(!late);
            // The path's times are whole nanoseconds, each rounded down.
            let slack = Duration::from_nanos(2);
            for f in streamed.frames.iter().filter(|f| f.sent >= shown) {
                let lag = f.took - f.sent;
                assert!(
                    lag <= delay + RESPONSE + slack,
                    "case {case}: {lag:?} at {rate} B/s, {delay:?}, {} B",
                    f.bytes
                );
                sent += 1;
            }
        }
        assert!(
            waited > 40 && at_once > 10 && sent > 60_000,
            "{waited} {at_once} {sent}"
        );
    }

    /// Whatever the path does, what is on the way is young, and a lane it stalls starts
    /// again at a took. A viewer wants every frame, over generated paths that carry less
    /// than the stream (frames of up to four times what the path carries between two) or go
    /// silent both ways (every 2 to 6 s, for 0.2 s to half of that), or both. `stream` holds every look
    /// to the gate's rule by the path's own word; here, besides:
    /// - the frames on the way when one goes are never more than a frame for each sixtieth
    ///   of a second of the time the path's word then allowed, and one;
    /// - the lane is shut by its path and goes on: frames go after every silence.
    #[test]
    fn whatever_the_path_does_what_is_on_the_way_is_young() {
        let mut rng = Xorshift::new(0x2f0b_4a3c_9e1d_7755);
        let start = Instant::now();
        let (mut shut, mut slow, mut silent, mut crowded) = (0, 0, 0, 0);
        for case in 0..80 {
            let mut path = any_path(&mut rng, start);
            let (rate, delay) = (path.rate, path.delay);
            let holes = match rng.below(3) {
                0 => None,
                1.. => {
                    let period = rng.range(2_000, 6_000);
                    Some((
                        Duration::from_millis(period),
                        Duration::from_millis(rng.range(200, period / 2)),
                    ))
                }
            };
            path.holes = holes;
            // What the path carries between two frames, and a stream of up to four times it.
            let carried = (rate / 60).max(2);
            let most = match rng.below(2) {
                0 => carried / 2,
                1.. => carried * 4,
            };
            let mut sizes = rng.clone();
            let long = Duration::from_secs(30);
            let streamed = stream(&mut path, (start, long), || 1 + sizes.below(most));
            let frames = &streamed.frames;
            for f in frames {
                let room = (f.allowed.as_nanos() / INTERVAL.as_nanos()) as usize + 1;
                assert!(
                    f.ahead <= room,
                    "case {case}: {} on the way, {:?} allowed, {rate} B/s, {delay:?}",
                    f.ahead,
                    f.allowed
                );
                crowded += usize::from(f.ahead > 2);
            }
            if let Some((period, length)) = holes {
                // After each silence that ended a second and more before the end, a frame
                // went: the lane was not left shut.
                for n in 1.. {
                    let over = start + period * n + length;
                    if over + Duration::from_secs(8) > start + long {
                        break;
                    }
                    assert!(
                        frames.iter().any(|f| f.sent >= over),
                        "case {case}: nothing went after silence {n}"
                    );
                }
                silent += 1;
            }
            let (before, after) = streamed.held;
            shut += usize::from(before + after > 0);
            slow += usize::from(most > carried);
        }
        assert!(
            shut > 50 && slow > 25 && silent > 35 && crowded > 30_000,
            "{shut} {slow} {silent} {crowded}"
        );
    }
}
