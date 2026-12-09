//! `Desk`: single-seat coordinator for session join/displacement and control-stream commands.

use super::seat::Seat;
use super::session::Session;
use super::sink::{self, ControlReceiver};
use super::stats::Stats;
use super::token::{SeatToken, TokenMint};
use super::wake::Wake;
use crate::audio::AudioCommand;
use crate::event::DesktopInput;
use crate::protocol::{
    AudioPacket, AudioWish, Capability, Codec, Cursor, DisplayWish, Down, Failure, Holds,
    LaneOpening, MicWish, Open, SchemaDigest,
};
use crate::session::query::Snapshot;
use crate::session::sender::{Lane, Writer};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;
use tokio::sync::oneshot;

/// Handle returned by [`Desk::join`] to the newly seated control task.
pub struct Joined {
    pub token: SeatToken,
    pub control_rx: ControlReceiver,
    pub cancel_rx: oneshot::Receiver<()>,
}

/// Shared daemon core holding the single [`Seat`].
pub struct Desk {
    pub(super) seat: Mutex<Seat>,
    tokens: TokenMint,
    versions: AtomicU32,
    codec: Codec,
    pub(super) latest_cursor: Mutex<Option<Cursor>>,
    pub waker: Wake,
    input: Mutex<Option<mpsc::Sender<DesktopInput>>>,
    audio_cmd: Mutex<Option<mpsc::Sender<AudioCommand>>>,
    pub resize_req: Mutex<Option<DisplayWish>>,
    pub snapshots: Mutex<Vec<oneshot::Sender<Arc<Snapshot>>>>,
    pub stats: Stats,
    pub start: Instant,
}

impl Desk {
    /// Creates an empty [`Desk`] advertising `codec` in every `Down::Open`.
    pub fn new(codec: Codec) -> std::io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            seat: Mutex::new(Seat::Empty),
            tokens: TokenMint::new(),
            versions: AtomicU32::new(0),
            codec,
            latest_cursor: Mutex::new(None),
            waker: Wake::new()?,
            input: Mutex::new(None),
            audio_cmd: Mutex::new(None),
            resize_req: Mutex::new(None),
            snapshots: Mutex::new(Vec::new()),
            stats: Stats::default(),
            start: Instant::now(),
        }))
    }

    pub fn set_input(&self, tx: Option<mpsc::Sender<DesktopInput>>) {
        *self.input.lock() = tx;
    }

    pub fn set_audio_cmd(&self, tx: Option<mpsc::Sender<AudioCommand>>) {
        *self.audio_cmd.lock() = tx;
    }

    pub fn wake(&self) {
        self.waker.signal();
    }

    pub fn drain_wake(&self) {
        self.waker.drain();
    }

    pub fn next_version(&self) -> u32 {
        self.versions.fetch_add(1, Ordering::Relaxed)
    }

    /// Seats a new session, displacing any previous occupant atomically and synchronously
    /// releasing all inputs and audio before returning the new handle.
    pub fn join(&self) -> Result<Joined, getrandom::Error> {
        let capability = Capability::mint()?;
        let token = self.tokens.next();
        let (control, control_rx) = sink::channel();
        let (cancel_tx, cancel_rx) = oneshot::channel();

        control.send(Down::Open(Open {
            capability: capability.clone(),
            codec: self.codec.clone(),
            schema: SchemaDigest::CURRENT,
        }));
        if let Some(cursor) = self.latest_cursor.lock().clone() {
            control.send(Down::Cursor(cursor));
        }

        let session = Box::new(Session::new(token, control, cancel_tx, capability));
        let displaced = {
            let mut seat = self.seat.lock();
            match std::mem::replace(&mut *seat, Seat::Taken(session)) {
                Seat::Taken(old) => Some(*old),
                Seat::Empty => None,
            }
        };

        if let Some(old) = displaced {
            old.displace();
            self.push_input(DesktopInput::ReleaseAll);
            self.push_audio(AudioCommand::SessionEnded);
        }
        self.wake();

        Ok(Joined {
            token,
            control_rx,
            cancel_rx,
        })
    }

    /// Attaches a lane if its capability matches the currently seated session (constant-time).
    pub fn attach(&self, opening: &LaneOpening) -> Option<(SeatToken, Writer)> {
        let mut seat = self.seat.lock();
        let Seat::Taken(session) = &mut *seat else {
            return None;
        };
        if session.capability != opening.capability {
            return None;
        }
        let writer = session.link.attach(opening.holds);
        session.control.send(Down::LaneAttached);
        let token = session.token;
        drop(seat);
        self.wake();
        Some((token, writer))
    }

    pub fn with_writer_lane<R>(
        &self,
        token: SeatToken,
        writer: &Writer,
        f: impl FnOnce(&mut Lane) -> R,
    ) -> Option<R> {
        let mut seat = self.seat.lock();
        let session = seat.matching(token)?;
        let lane = session.link.lane_for_writer(writer)?;
        Some(f(lane))
    }

    pub fn lose_lane(&self, token: SeatToken, writer: &Writer) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.link.lost(writer);
        }
        drop(seat);
        self.wake();
    }

    pub fn watch(&self, token: SeatToken, holds: Holds) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.link.watch(holds);
            drop(seat);
            self.wake();
        }
    }

    pub fn unwatch(&self, token: SeatToken) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.link.unwatch();
            drop(seat);
            self.wake();
        }
    }

    pub fn took(&self, token: SeatToken, version: u32) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session
                .link
                .took(version, Instant::now(), |taken| self.stats.took.took(taken));
            drop(seat);
            self.wake();
        }
    }

    pub fn resize(&self, token: SeatToken, wish: DisplayWish) {
        let seat = self.seat.lock();
        if matches!(&*seat, Seat::Taken(s) if s.token == token) {
            *self.resize_req.lock() = Some(wish);
            drop(seat);
            self.wake();
        }
    }

    pub fn send_input(&self, token: SeatToken, event: DesktopInput) {
        let seat = self.seat.lock();
        if matches!(&*seat, Seat::Taken(s) if s.token == token) {
            self.push_input(event);
        }
    }

    pub fn set_audio(&self, token: SeatToken, wish: AudioWish) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.audio = wish;
            drop(seat);
            self.push_audio(AudioCommand::SetAudio(wish));
        }
    }

    pub fn set_mic(&self, token: SeatToken, wish: MicWish) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.mic = wish;
            drop(seat);
            self.push_audio(AudioCommand::SetMic(wish));
        }
    }

    pub fn mic_packet(&self, token: SeatToken, packet: AudioPacket) {
        let seat = self.seat.lock();
        if matches!(&*seat, Seat::Taken(s) if s.token == token && s.mic == MicWish::On) {
            drop(seat);
            self.push_audio(AudioCommand::MicPacket(packet));
        }
    }

    pub fn refuse(&self, token: SeatToken, detail: &str) {
        let removed = self.seat.lock().take_matching(token);
        if let Some(session) = removed {
            let trimmed: String = detail.chars().take(Failure::MAX_LEN).collect();
            let failure = Failure::new(if trimmed.is_empty() {
                "protocol violation".to_string()
            } else {
                trimmed
            })
            .expect("non-empty bounded refusal");
            session.refuse(failure);
            self.push_input(DesktopInput::ReleaseAll);
            self.push_audio(AudioCommand::SessionEnded);
            self.wake();
        }
    }

    pub fn leave(&self, token: SeatToken) {
        let removed = self.seat.lock().take_matching(token);
        if let Some(session) = removed {
            session.close();
            self.push_input(DesktopInput::ReleaseAll);
            self.push_audio(AudioCommand::SessionEnded);
            self.wake();
        }
    }

    fn push_input(&self, event: DesktopInput) {
        if let Some(tx) = self.input.lock().as_ref() {
            if tx.send(event).is_err() {
                log::error!("the input thread has ended: an input event is dropped");
            }
        }
    }

    fn push_audio(&self, cmd: AudioCommand) {
        if let Some(tx) = self.audio_cmd.lock().as_ref() {
            if tx.send(cmd).is_err() {
                log::error!("the audio thread has ended: an audio command is dropped");
            }
        }
    }
}
