//! A session's way out, as the media producers use it: frames in, on its lane's socket as the
//! socket takes them, and each frame (a video update or an Opus packet) counted until the
//! relay says the page took it.
//!
//! The lane is one stream through the transport (a QUIC stream, or TCP, under the tunnel).
//! Its socket takes whatever the daemon writes, far past what has arrived: the transport's
//! window is megabytes deep. So nothing here reads the socket for what the link carries.
//! What was delivered is told on the control stream: the lane keeps what it was sent and
//! has not been told taken, and the least time a frame of it was on the way
//! (`link::Outstanding`). From those comes the gate (`link.rs`), which every frame
//! passes: a video frame goes onto the lane only if its gate was open when the frame's
//! capture was planned, and an Opus packet only while it is open. The gate is this lane's
//! alone: when its path slows or stalls, the frames planned meanwhile go on without it, and
//! once it opens the screen as it then is goes next, on a keyframe (`hub::planned`); every
//! other session's lane is sent its frames as before. The sound is held too, but only the
//! newest packets the page's player holds ([`PLAYER_PACKETS`]): what is older would be
//! dropped by the page on arrival, behind it on the lane. Dropping beats lag, at the source.
//!
//! A session has a lane or it has none: a lane whose socket breaks is the session's lane
//! no longer, and what it held goes with it. The next lane the relay attaches says what
//! the page decoded (`wire::Holds`), since bytes the broken socket accepted may never have
//! reached the relay: its viewer goes on from that if it is the stream's newest frame, and
//! starts over on a keyframe if not (`hub::Client::attach`).
//!
//! Everything here is synchronous, under the session's lock in the hub: the lane's writer
//! task (`lane.rs`) takes that lock for each write, so what it writes is its session's lane
//! as it is at that moment, and a lane that has ended gets not one byte more.

use super::link::{Carried, Gate, Outstanding, Stats, Taken};
use crate::hub::Out;
#[cfg(test)]
use crate::wire::Track;
use crate::wire::{Capability, Coding, Frame, Sequence, PLAYER_PACKETS};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

/// A viewer's way out, as `voxl stats` says it.
#[derive(Debug, serde::Serialize)]
#[serde(tag = "way", rename_all = "snake_case")]
pub enum Way {
    /// A session with no lane: none has attached, or the last one's socket broke.
    Unattached,
    /// Its lane: what is on the way, its fastest frame's time, and the gate.
    Lane(Stats),
    Recording,
    /// A session whose control connection closed.
    Closed,
}

/// A viewer's way out: a session's lane, or a recording in this process.
pub struct Sender {
    state: State,
}

/// A way out is exactly one of these. A lane that ends is no lane: the state becomes
/// `Unattached`, and what the lane held goes with it.
enum State {
    /// Its control connection is open, and no lane takes its frames: none has attached, or
    /// the last one's socket broke.
    Unattached(Session),
    /// Its control connection is open, and a lane takes its frames.
    Attached(Session, Lane),
    /// A recording (`voxl record`): each update goes to it whole, its header and its AV1, on
    /// its channel. It has no capability and no lane.
    Recording(tokio::sync::mpsc::UnboundedSender<Out>),
    /// Its control connection closed: the capability is forgotten, and no lane is sent
    /// another byte.
    Closed,
}

/// What an open session holds, with a lane or without.
struct Session {
    /// What its lane attaches with.
    capability: Capability,
    /// The name of the next frame its lanes are sent. It outlives a lane, so a took of a
    /// lane since replaced names nothing on the next.
    next: Sequence,
}

impl Session {
    fn new(capability: Capability) -> Session {
        Session {
            capability,
            next: Sequence(0),
        }
    }

    /// A frame that is `carried`, of `bytes`, onto `lane` at `now`, named the next of the
    /// session's names, and on the way until it is told taken.
    fn send(&mut self, lane: &mut Lane, carried: Carried, bytes: &[u8], now: Instant) {
        let sequence = self.next;
        self.next = sequence.next();
        lane.push(sequence, carried, bytes);
        lane.sent.sent(sequence, carried, bytes.len() as u64, now);
    }

    /// The Opus packets `lane` holds go onto it, oldest first, each while the gate is open
    /// at `now`.
    fn flow(&mut self, lane: &mut Lane, now: Instant) {
        loop {
            match lane.gate(now) {
                Gate::Open => {}
                Gate::Late => return,
            }
            let Some(packet) = lane.held.pop_front() else {
                return;
            };
            self.send(lane, Carried::Packet, &packet, now);
            lane.spare.push(packet);
        }
    }
}

/// A session's lane: the frames waiting for its socket, the Opus packets held while the gate
/// is not open, and what it was sent and has not been told taken. Dropped, it is the
/// session's lane no longer, and its writer is woken to find that out.
struct Lane {
    writer: Writer,
    /// The frames waiting, each as the lane carries it.
    messages: VecDeque<Vec<u8>>,
    /// Bytes of the front message the socket has taken.
    written: usize,
    /// Buffers of messages that left, for the next ones: a steady stream allocates none.
    spare: Vec<Vec<u8>>,
    /// The newest Opus packets that came while the gate was not open, oldest first: at most
    /// [`PLAYER_PACKETS`], what the page's player holds, so a stall keeps no older sound.
    held: VecDeque<Vec<u8>>,
    /// What it was sent and its fastest frame's time: this lane's alone, since the next
    /// lane may cross another path.
    sent: Outstanding,
}

/// A lane's writer's hold on its lane: what wakes it, and what its session knows the lane
/// by.
#[derive(Clone)]
pub struct Writer(Arc<tokio::sync::Notify>);

impl Writer {
    /// Woken: a frame came for its lane, or the lane is its session's no longer.
    pub(super) async fn woken(&self) {
        self.0.notified().await
    }

    fn is(&self, other: &Writer) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// What a lane's writer does next.
pub(super) enum Next {
    /// Write again: more waits, and the socket may take it.
    Write,
    /// Wait for the socket to take more bytes.
    Writable,
    /// Wait for a frame.
    Idle,
    /// The lane is its session's no longer: end.
    End,
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.writer.0.notify_one();
    }
}

impl Lane {
    /// A lane as it attaches: nothing on the way, and no took.
    fn new(writer: Writer) -> Lane {
        Lane {
            writer,
            messages: VecDeque::new(),
            written: 0,
            spare: Vec::new(),
            held: VecDeque::with_capacity(PLAYER_PACKETS),
            sent: Outstanding::default(),
        }
    }

    /// Whether it takes a capture at `now`.
    fn gate(&self, now: Instant) -> Gate {
        self.sent.gate(now)
    }

    /// A buffer to fill: a spare one if one is left, else a new one.
    fn buffer(&mut self) -> Vec<u8> {
        let mut buf = self.spare.pop().unwrap_or_default();
        buf.clear();
        buf
    }

    /// Queues the frame named `sequence`, and wakes the writer.
    fn push(&mut self, sequence: Sequence, carried: Carried, bytes: &[u8]) {
        let mut buf = self.buffer();
        Frame::encode(sequence, carried.track(), bytes, &mut buf);
        self.messages.push_back(buf);
        self.writer.0.notify_one();
    }

    /// Holds an Opus packet until the gate opens: the newest [`PLAYER_PACKETS`] are kept, and
    /// the oldest held goes when one more comes.
    fn hold(&mut self, packet: &[u8]) {
        let mut buf = self.buffer();
        buf.extend_from_slice(packet);
        self.held.push_back(buf);
        let over = self.held.len().saturating_sub(PLAYER_PACKETS);
        self.spare.extend(self.held.drain(..over));
    }

    /// Gives the front message's unwritten bytes to `socket`, which says how many it took:
    /// what the writer does next, or the error of a socket that broke.
    fn write(
        &mut self,
        socket: impl FnOnce(&[u8]) -> std::io::Result<usize>,
    ) -> std::io::Result<Next> {
        let Some(front) = self.messages.pop_front() else {
            return Ok(Next::Idle);
        };
        let rest = &front[self.written..];
        match socket(rest) {
            // All of it left: its buffer serves the next.
            Ok(n) if n == rest.len() => {
                self.written = 0;
                self.spare.push(front);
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

impl Sender {
    /// A session's, with the capability its lane attaches with.
    pub fn new(capability: Capability) -> Sender {
        Sender {
            state: State::Unattached(Session::new(capability)),
        }
    }

    /// A recording's, its updates sent on `to`.
    pub fn recording(to: tokio::sync::mpsc::UnboundedSender<Out>) -> Sender {
        Sender {
            state: State::Recording(to),
        }
    }

    /// Whether `presented` is its capability: never once it has closed, and never a
    /// recording's, which has none.
    pub fn is(&self, presented: &Capability) -> bool {
        match &self.state {
            State::Unattached(s) | State::Attached(s, _) => s.capability.matches(presented),
            State::Recording(_) | State::Closed => false,
        }
    }

    /// Its control connection closed: the capability is dropped (and zeroed), and its lane
    /// is its lane no longer before this returns.
    pub fn close(&mut self) {
        self.state = State::Closed;
    }

    /// Whether its way out takes a capture at `now`: whether a capture planned now is sent
    /// it, and goes for it. None if it has no way to be sent frames on: it takes no part in
    /// a capture then. A recording is no link: it takes every frame at once.
    pub fn gate(&self, now: Instant) -> Option<Gate> {
        match &self.state {
            State::Attached(_, lane) => Some(lane.gate(now)),
            State::Recording(_) => Some(Gate::Open),
            State::Unattached(_) | State::Closed => None,
        }
    }

    /// A lane attaches: it takes the place of the lane before, which is the session's no
    /// longer, and starts with nothing on the way and no took.
    /// Its writer's hold on it; none for a closed session or a recording, which take no
    /// lane.
    pub fn attach(&mut self) -> Option<Writer> {
        let writer = Writer(Arc::new(tokio::sync::Notify::new()));
        let lane = Lane::new(writer.clone());
        // The lane before, if any, is dropped here, which wakes its writer to end.
        let (state, attached) = match std::mem::replace(&mut self.state, State::Closed) {
            State::Unattached(s) | State::Attached(s, _) => {
                (State::Attached(s, lane), Some(writer))
            }
            way @ (State::Recording(_) | State::Closed) => (way, None),
        };
        self.state = state;
        attached
    }

    /// The relay said at `now` that the page took the frame named `sequence`, which may open
    /// the gate to the sound the lane holds. A session with no lane has nothing on the way; a
    /// recording and a closed session are told nothing. `taken` is told each frame the took
    /// took: what it was, its bytes, and how long it was on the way
    /// (`link::Outstanding::took`).
    pub fn took(&mut self, sequence: Sequence, now: Instant, taken: impl FnMut(Taken)) {
        match &mut self.state {
            State::Attached(s, lane) => {
                lane.sent.took(sequence, now, taken);
                s.flow(lane, now);
            }
            State::Unattached(_) | State::Recording(_) | State::Closed => {}
        }
    }

    /// What `voxl stats` says of it at `now`.
    pub fn stats(&self, now: Instant) -> Way {
        match &self.state {
            State::Attached(_, lane) => Way::Lane(lane.sent.stats(now)),
            State::Unattached(_) => Way::Unattached,
            State::Recording(_) => Way::Recording,
            State::Closed => Way::Closed,
        }
    }

    /// A video update, its header and its picture, coded as `coding` says, at `now`, sent
    /// because the gate was open when its capture was planned: onto the lane, counted until
    /// it is told taken, or to a recording as it is. A recording whose recorder has gone
    /// takes nothing: its viewer is removed with it.
    pub fn video(&mut self, bytes: &bytes::Bytes, coding: Coding, now: Instant) {
        match &mut self.state {
            State::Attached(s, lane) => s.send(lane, Carried::Update(coding), bytes, now),
            State::Recording(to) => {
                if to.send(Out::Bin(bytes.clone())).is_err() {
                    log::debug!("a recording ended before its viewer left");
                }
            }
            State::Unattached(_) | State::Closed => {}
        }
    }

    /// An Opus packet at `now`, `silent` frames of silence after the one before: onto the
    /// lane while its gate is open, held among the newest the page's player holds while it
    /// is not; or to a recording as it is, with the silence it follows.
    pub fn audio(&mut self, packet: &[u8], silent: u32, now: Instant) {
        match &mut self.state {
            State::Attached(s, lane) => {
                lane.hold(packet);
                s.flow(lane, now);
            }
            State::Recording(to) => {
                let packet = bytes::Bytes::copy_from_slice(packet);
                if to.send(Out::Audio { packet, silent }).is_err() {
                    log::debug!("a recording ended before its viewer left");
                }
            }
            State::Unattached(_) | State::Closed => {}
        }
    }

    /// The session's lane, if it is the one `writer` writes. A writer whose lane was
    /// replaced, or whose session closed, has none: two writers live at once only until
    /// the older finds that out here.
    fn lane_of(&mut self, writer: &Writer) -> Option<&mut Lane> {
        match &mut self.state {
            State::Attached(_, lane) => Some(lane).filter(|lane| lane.writer.is(writer)),
            State::Unattached(_) | State::Recording(_) | State::Closed => None,
        }
    }

    /// One step of `writer`: the front of its lane's queue is given to `socket`, which
    /// says how many bytes it took. Under the session's lock, so a lane that is the
    /// session's no longer is given nothing. A socket that broke ends the lane.
    pub(super) fn write(
        &mut self,
        writer: &Writer,
        socket: impl FnOnce(&[u8]) -> std::io::Result<usize>,
    ) -> Next {
        let wrote = match self.lane_of(writer) {
            Some(lane) => lane.write(socket),
            None => return Next::End,
        };
        match wrote {
            Ok(next) => next,
            Err(_broken) => {
                self.lost(writer);
                Next::End
            }
        }
    }

    /// The socket of the lane `writer` writes broke: if that lane is still the session's,
    /// the session has no lane now, and what the lane held is dropped with it.
    pub(crate) fn lost(&mut self, writer: &Writer) {
        self.state = match std::mem::replace(&mut self.state, State::Closed) {
            State::Attached(s, lane) => match lane.writer.is(writer) {
                true => State::Unattached(s),
                false => State::Attached(s, lane),
            },
            way @ (State::Unattached(_) | State::Recording(_) | State::Closed) => way,
        };
    }
}

#[cfg(test)]
impl Sender {
    /// The messages waiting for its lane's socket.
    pub fn queued(&self) -> usize {
        match &self.state {
            State::Attached(_, lane) => lane.messages.len(),
            State::Unattached(_) | State::Recording(_) | State::Closed => 0,
        }
    }

    /// The front message of its lane as the writer gives it to its socket, taken out whole.
    pub(crate) fn take(&mut self) -> Option<Vec<u8>> {
        let lane = match &mut self.state {
            State::Attached(_, lane) => lane,
            State::Unattached(_) | State::Recording(_) | State::Closed => return None,
        };
        let mut taken = None;
        lane.write(|bytes| {
            taken = Some(bytes.to_vec());
            Ok(bytes.len())
        })
        .expect("a socket that takes all");
        taken
    }

    /// Every frame its lane holds, in order, each its name, its track and its bytes; the
    /// queue is emptied, as if the socket took all.
    pub(crate) fn frames(&mut self) -> Vec<(Sequence, Track, Vec<u8>)> {
        std::iter::from_fn(|| self.take())
            .map(|m| match Frame::decode(&m[crate::wire::PREFIX..]) {
                Ok(f) => (f.sequence, f.track, f.bytes.to_vec()),
                Err(e) => panic!("a lane held what is no frame: {e}"),
            })
            .collect()
    }

    /// The video updates its lane holds, in order, each its bytes; the queue is emptied,
    /// as if the socket took all.
    pub(crate) fn updates(&mut self) -> Vec<Vec<u8>> {
        video(self.frames())
    }

    /// Every frame its lane holds, taken off as its socket would and each told taken at
    /// `now`, as the page and its relay say it: the video updates among them, in order.
    pub(crate) fn delivered(&mut self, now: Instant) -> Vec<Vec<u8>> {
        let frames = self.frames();
        for (sequence, _, _) in &frames {
            self.took(*sequence, now, |_| {});
        }
        video(frames)
    }

    /// The Opus packets its lane holds while the gate is not open.
    pub(crate) fn held(&self) -> usize {
        match &self.state {
            State::Attached(_, lane) => lane.held.len(),
            State::Unattached(_) | State::Recording(_) | State::Closed => 0,
        }
    }

    /// The bytes on its lane's way: sent and not told taken.
    pub(crate) fn outstanding(&self) -> u64 {
        match &self.state {
            State::Attached(_, lane) => lane.sent.bytes(),
            State::Unattached(_) | State::Recording(_) | State::Closed => 0,
        }
    }

    /// A session's sender with a lane attached, which no writer drains: a test reads it.
    pub fn with_lane() -> (Sender, Writer) {
        let mut s = Sender::new(Capability::mint().expect("a random source"));
        let writer = s.attach().expect("an open session takes a lane");
        (s, writer)
    }
}

/// The video updates among `frames`, in order, each its bytes.
#[cfg(test)]
fn video(frames: Vec<(Sequence, Track, Vec<u8>)>) -> Vec<Vec<u8>> {
    frames
        .into_iter()
        .filter_map(|(_, track, bytes)| match track {
            Track::Video => Some(bytes),
            Track::Audio => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::link::RESPONSE;
    use crate::xorshift::Xorshift;
    use std::collections::HashSet;
    use std::time::Duration;

    /// One step of a generated session.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Step {
        /// A capture, if the gate lets one start, and its update onto the lane.
        Capture,
        /// An Opus packet comes.
        Packet,
        /// The relay says a frame of the lane taken, and so every frame before it.
        Took,
        /// The relay says taken a frame of a lane since replaced, or one never sent.
        Stale,
        /// A stall: time passes and no took comes.
        Stall,
        /// A little time passes.
        Tick,
        /// A new lane takes the place of the one before.
        Replace,
    }

    /// The steps a session is drawn from, each as often as it is listed: sound comes more
    /// often than anything else, as it does (100 packets a second), and tooks less, so the
    /// gate is shut for long runs of it.
    const STEPS: [Step; 12] = [
        Step::Capture,
        Step::Capture,
        Step::Packet,
        Step::Packet,
        Step::Packet,
        Step::Packet,
        Step::Took,
        Step::Stale,
        Step::Stall,
        Step::Tick,
        Step::Tick,
        Step::Replace,
    ];

    /// Every frame of a lane is told taken by its name, and a shut gate keeps only the newest
    /// sound. Over generated sessions of captures (each only while the gate is open, as the
    /// capture loop starts them), Opus packets, tooks of frames on the lane, tooks of frames
    /// of lanes since replaced and of names never sent, stalls, and lanes replaced; the gate
    /// is the session's own, read as the capture loop reads it. The model keeps, apart from
    /// the sender, the packets not yet sent (the newest of them, at most the player's), the
    /// frames on the lane not yet named with when each went, and the least time a frame of
    /// the lane was on the way. After every step:
    /// - every frame that went onto the lane has a name no frame of the session had before;
    /// - a packet goes onto the lane only from the front of the model's held packets, in
    ///   order, and none goes in a step that began with the gate shut, unless a took opened
    ///   it: while the gate is shut, no sound goes and at most the player's packets wait,
    ///   the newest;
    /// - with the gate open, no packet waits;
    /// - a took takes exactly the frames up to the one it names on the lane, and a took of
    ///   any other name takes nothing: what is on the way is the model's frames, video and
    ///   audio alike, byte for byte;
    /// - each frame a took takes is told once, in the lane's order, with what it was (an
    ///   update, coded as it was sent, or a packet), its bytes, and the time from its going
    ///   onto the lane to that took, by the model's own record of each; a frame of a lane
    ///   replaced, and a took that names nothing, tell none;
    /// - the lane's fastest is the time its own tooks told of the last frame that went onto
    ///   it with nothing on the way, or the least told since, and none on a lane no took has
    ///   named a frame of: a lane that takes another's place starts with none, whatever the
    ///   lane before showed, and a took that names nothing changes none;
    /// - the gate is shut exactly while the oldest frame on the way, sound or video, went
    ///   longer ago than that fastest and the response time: so more than one frame is on
    ///   the way at an open gate, on a lane with a took and on one with none yet, and time
    ///   alone shuts it.
    #[test]
    fn every_frame_is_told_taken_and_a_shut_gate_keeps_only_the_newest_sound() {
        let mut rng = Xorshift::new(0x5BE0_CD19_137E_2179);
        let (mut shut, mut dropped, mut released, mut stale) = (0, 0, 0, 0);
        let (mut late, mut several, mut first_flight, mut cumulative) = (0, 0, 0, 0);
        let (mut started_over, mut timed_out, mut afresh) = (0, 0, 0);
        let (mut told_video, mut told_keys, mut told_audio, mut long) = (0, 0, 0, 0);
        for case in 0..400 {
            let (mut s, _writer) = Sender::with_lane();
            // The least time a frame of the lane was on the way, as the model has it.
            let mut fastest: Option<Duration> = None;
            let mut now = Instant::now();
            let mut held: VecDeque<u32> = VecDeque::new();
            let mut on: Vec<(Sequence, Carried, u64)> = Vec::new();
            // When each frame on the lane went onto it, in step with `on`; and every frame
            // told taken, what it was, its bytes and its time on the way, as the model has
            // them (`taken`) and as the sender told them (`told`).
            let mut went: Vec<(Instant, bool)> = Vec::new();
            let (mut taken, mut told) = (Vec::new(), Vec::new());
            let mut names: HashSet<Sequence> = HashSet::new();
            let mut gone: Vec<Sequence> = Vec::new();
            let mut packets = 0u32;
            for step in 0..rng.range(20, 300) {
                let before = s.gate(now);
                let does = STEPS[rng.below(STEPS.len() as u64) as usize];
                // How the step's update, if it sends one, is coded.
                let coding = match rng.below(4) {
                    0 => Coding::Key,
                    1.. => Coding::Delta,
                };
                match does {
                    Step::Capture => match before {
                        Some(Gate::Open) => {
                            let len = match rng.below(4) {
                                0 => rng.range(50_000, 400_000),
                                1.. => rng.range(100, 5_000),
                            };
                            s.video(&bytes::Bytes::from(vec![7; len as usize]), coding, now)
                        }
                        Some(Gate::Late) | None => {}
                    },
                    Step::Packet => {
                        let mut packet = packets.to_be_bytes().to_vec();
                        packet.resize(rng.range(4, 400) as usize, 1);
                        s.audio(&packet, 0, now);
                        held.push_back(packets);
                        packets += 1;
                        if held.len() > PLAYER_PACKETS {
                            held.pop_front();
                            dropped += 1;
                        }
                        match before {
                            Some(Gate::Open) => {}
                            Some(Gate::Late) | None => shut += 1,
                        }
                    }
                    Step::Took => match on.len() {
                        0 => {}
                        n @ 1.. => {
                            let upto = rng.below(n as u64) as usize;
                            s.took(on[upto].0, now, |t| told.push(t));
                            cumulative += upto;
                            // Each frame it took, by when the frame went onto the lane.
                            for ((name, carried, bytes), (sent, alone)) in
                                on.drain(..=upto).zip(went.drain(..=upto))
                            {
                                taken.push(Taken {
                                    carried,
                                    bytes,
                                    time: now - sent,
                                });
                                fastest = Some(match (alone, fastest) {
                                    (true, _) | (false, None) => now - sent,
                                    (false, Some(f)) => f.min(now - sent),
                                });
                                afresh += usize::from(alone);
                                gone.push(name);
                                match carried {
                                    Carried::Update(Coding::Key) => told_keys += 1,
                                    Carried::Update(Coding::Delta) => told_video += 1,
                                    Carried::Packet => told_audio += 1,
                                }
                            }
                            long += usize::from(
                                taken
                                    .last()
                                    .is_some_and(|t| t.time > Duration::from_secs(1)),
                            );
                        }
                    },
                    Step::Stale => {
                        let name = match (rng.below(2), gone.len()) {
                            (0, n @ 1..) => gone[rng.below(n as u64) as usize],
                            (0, 0) | (1.., _) => loop {
                                let name = Sequence(rng.next() as u32);
                                if !names.contains(&name) {
                                    break name;
                                }
                            },
                        };
                        s.took(name, now, |t| told.push(t));
                        stale += 1;
                    }
                    Step::Stall => now += Duration::from_millis(rng.range(500, 30_000)),
                    Step::Tick => now += Duration::from_millis(rng.range(1, 50)),
                    Step::Replace => {
                        s.attach().expect("an open session takes a lane");
                        started_over += usize::from(fastest.take().is_some());
                        gone.extend(on.drain(..).map(|(name, _, _)| name));
                        went.clear();
                        held.clear();
                    }
                }
                let at = format!("case {case} step {step} ({does:?})");
                for (sequence, track, bytes) in s.frames() {
                    assert!(names.insert(sequence), "{at}: a name given twice");
                    let carried = match track {
                        Track::Video => Carried::Update(coding),
                        Track::Audio => Carried::Packet,
                    };
                    match track {
                        Track::Video => assert_eq!(does, Step::Capture, "{at}"),
                        Track::Audio => {
                            match (before, does) {
                                (Some(Gate::Open), _) | (_, Step::Took) => {}
                                (Some(Gate::Late) | None, _) => {
                                    panic!("{at}: sound went while the gate was shut")
                                }
                            }
                            let id = u32::from_be_bytes(bytes[..4].try_into().unwrap());
                            assert_eq!(held.pop_front(), Some(id), "{at}: not the next held");
                            released += 1;
                        }
                    }
                    went.push((now, on.is_empty()));
                    on.push((sequence, carried, bytes.len() as u64));
                }
                assert!(s.held() <= PLAYER_PACKETS, "{at}");
                assert_eq!(s.held(), held.len(), "{at}");
                let on_bytes: u64 = on.iter().map(|(_, _, b)| b).sum();
                assert_eq!(s.outstanding(), on_bytes, "{at}");
                let Way::Lane(stats) = s.stats(now) else {
                    panic!("{at}: a session with a lane says its lane");
                };
                assert_eq!(stats.outstanding_frames, on.len(), "{at}");
                assert_eq!(stats.fastest, fastest, "{at}");
                assert_eq!(told, taken, "{at}: the frames a took took, and their times");
                match (stats.gate, held.len()) {
                    (Gate::Open, 0) | (Gate::Late, _) => {}
                    (Gate::Open, 1..) => panic!("{at}: sound waits at an open gate"),
                }
                let allowed = fastest.map_or(RESPONSE, |f| f + RESPONSE);
                let want = match went.first() {
                    Some((oldest, _)) if now - *oldest > allowed => Gate::Late,
                    Some(_) | None => Gate::Open,
                };
                assert_eq!(
                    stats.gate,
                    want,
                    "{at}: {fastest:?}, {} on the way",
                    on.len()
                );
                match (stats.gate, on.len(), fastest) {
                    (Gate::Late, _, _) => late += 1,
                    (Gate::Open, 2.., Some(_)) => several += 1,
                    (Gate::Open, 2.., None) => first_flight += 1,
                    (Gate::Open, 0 | 1, _) => {}
                }
                // Time alone shut it: it was open as the step began, and only time passed.
                timed_out += usize::from(
                    before == Some(Gate::Open)
                        && stats.gate == Gate::Late
                        && matches!(does, Step::Stall | Step::Tick),
                );
            }
        }
        assert!(
            shut > 4_000 && dropped > 2_000 && released > 8_000 && stale > 3_000,
            "{shut} {dropped} {released} {stale}"
        );
        assert!(
            late > 10_000 && several > 8_000 && first_flight > 8_000 && cumulative > 3_000,
            "{late} {several} {first_flight} {cumulative}"
        );
        assert!(
            started_over > 1_400 && timed_out > 1_800 && afresh > 2_000,
            "{started_over} {timed_out} {afresh}"
        );
        assert!(
            told_video > 1_000 && told_keys > 300 && told_audio > 4_000 && long > 500,
            "{told_video} {told_keys} {told_audio} {long}"
        );
    }
}
