//! `Desk`: single-seat coordinator for session join/displacement and control-stream commands.

use super::resize::{Mode, Request};
use super::seat::{PendingSurfaces, Seat};
use super::session::Session;
use super::sink::{self, ControlReceiver};
use super::stats::Stats;
use super::token::{SeatToken, TokenMint};
use super::wake::Wake;
use crate::audio::AudioCommand;
use crate::backend::{
    ClipboardSink, NoopWindowResolver, ResolvedWindow, SurfaceTargetRegistry, WindowResolver,
};
use crate::event::DesktopInput;
use crate::protocol::{
    AudioPacket, Capability, Codec, Cursor, DisplayWish, Down, Failure, Holds, LaneOpening, Open,
    OpenTarget, SchemaDigest, Selection, StreamWish, SurfaceAction,
};
use crate::session::query::Snapshot;
use crate::session::sender::{Lane, Writer};
use parking_lot::Mutex;
use std::num::NonZeroU64;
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
///
/// Lock hierarchy: `seat` is ALWAYS acquired before any of `latest_cursor`, `input`,
/// `audio_cmd`, `clipboard`, or a `Link`'s `Lane` mutex. None of those inner
/// locks ever acquire `seat`.
pub struct Desk {
    pub(super) seat: Mutex<Seat>,
    tokens: TokenMint,
    versions: AtomicU32,
    codec: Mutex<Codec>,
    pub(super) latest_cursor: Mutex<Option<Cursor>>,
    pub waker: Wake,
    input: Mutex<Option<mpsc::Sender<DesktopInput>>>,
    audio_cmd: Mutex<Option<mpsc::Sender<AudioCommand>>>,
    clipboard: Mutex<Option<Arc<dyn ClipboardSink>>>,
    window_resolver: Mutex<Arc<dyn WindowResolver>>,
    surface_targets: Arc<Mutex<SurfaceTargetRegistry>>,
    pub snapshots: Mutex<Vec<oneshot::Sender<Arc<Snapshot>>>>,
    pub stats: Stats,
    pub start: Instant,
}

impl Desk {
    /// Creates an empty [`Desk`] advertising `codec` in every `Down::Open`.
    pub fn new(codec: Codec) -> std::io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            seat: Mutex::new(Seat::Empty(PendingSurfaces::new())),
            tokens: TokenMint::new(),
            versions: AtomicU32::new(0),
            codec: Mutex::new(codec),
            latest_cursor: Mutex::new(None),
            waker: Wake::new()?,
            input: Mutex::new(None),
            audio_cmd: Mutex::new(None),
            clipboard: Mutex::new(None),
            window_resolver: Mutex::new(Arc::new(NoopWindowResolver)),
            surface_targets: Arc::new(Mutex::new(SurfaceTargetRegistry::new())),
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

    pub fn set_clipboard(&self, sink: Option<Arc<dyn ClipboardSink>>) {
        *self.clipboard.lock() = sink;
    }

    pub fn set_window_resolver(&self, resolver: Arc<dyn WindowResolver>) {
        *self.window_resolver.lock() = resolver;
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn surface_targets(&self) -> Arc<Mutex<SurfaceTargetRegistry>> {
        self.surface_targets.clone()
    }

    pub fn resolve_surface_origin(&self, raw_window_id: NonZeroU64) -> Option<ResolvedWindow> {
        let resolver = self.window_resolver.lock().clone();
        resolver.resolve_origin(raw_window_id.get())
    }

    pub fn register_surface_target(&self, native_id: u64) -> NonZeroU64 {
        self.surface_targets.lock().register(native_id)
    }

    pub fn set_codec(&self, codec: Codec) {
        *self.codec.lock() = codec;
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

    pub(super) fn peek_version(&self) -> u32 {
        self.versions.load(Ordering::Relaxed)
    }

    /// Seats a new session, displacing any previous occupant atomically and synchronously
    /// releasing all inputs, pending resizes, and audio before returning the new handle.
    ///
    /// If the seat was empty with queued surface opens, drains all non-expired entries onto
    /// the new session's control stream right after `Down::Open` (and `Down::Cursor`).
    pub fn join(&self) -> Result<Joined, getrandom::Error> {
        self.join_at(Instant::now())
    }

    pub(crate) fn join_at(&self, now: Instant) -> Result<Joined, getrandom::Error> {
        let capability = Capability::mint()?;
        let token = self.tokens.next();
        let (control, control_rx) = sink::channel();
        let (cancel_tx, cancel_rx) = oneshot::channel();

        let codec = self.codec.lock().clone();
        control.send(Down::Open(Open {
            capability: capability.clone(),
            codec,
            schema: SchemaDigest::CURRENT,
        }));

        let (displaced, drained_surfaces) = {
            let mut seat = self.seat.lock();
            if let Some(cursor) = self.latest_cursor.lock().clone() {
                control.send(Down::Cursor(cursor));
            }
            let mut drained_surfaces = 0usize;
            let old = match std::mem::replace(&mut *seat, Seat::Empty(PendingSurfaces::new())) {
                Seat::Taken(old) => Some(*old),
                Seat::Empty(pending) => {
                    for show in pending.drain_live(now) {
                        control.send(Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(
                            show,
                        ))));
                        drained_surfaces += 1;
                    }
                    None
                }
            };
            *seat = Seat::Taken(Box::new(Session::new(
                token, control, cancel_tx, capability,
            )));
            if let Some(ref old) = old {
                self.push_input(DesktopInput::ReleaseAll);
                self.push_audio(AudioCommand::SessionEnded(old.token));
            }
            (old, drained_surfaces)
        };

        if drained_surfaces > 0 {
            log::info!("delivered {drained_surfaces} queued surface(s) to newly seated viewer");
        }
        if let Some(old) = displaced {
            old.displace();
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

    /// Returns a cloned handle to the seated lane matching `(token, writer)` so socket I/O
    /// never holds `Desk::seat`.
    pub fn lane_for_writer(&self, token: SeatToken, writer: &Writer) -> Option<Arc<Mutex<Lane>>> {
        let mut seat = self.seat.lock();
        let session = seat.matching(token)?;
        session.link.lane_for_writer(writer)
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
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.link.stop_resize("superseded");
            session.resize.request(wish);
            drop(seat);
            self.wake();
        }
    }

    /// The capture thread never holds the seat across backend work.
    pub(crate) fn begin_resize(&self) -> Option<Request> {
        match &mut *self.seat.lock() {
            Seat::Taken(s) => s.resize.begin(),
            Seat::Empty(_) => None,
        }
    }

    pub(crate) fn applied_resize(&self, request: Request, mode: Mode) {
        if let Seat::Taken(s) = &mut *self.seat.lock() {
            s.resize.applied(request, mode);
        }
    }

    pub fn send_input(&self, token: SeatToken, event: DesktopInput) {
        let seat = self.seat.lock();
        if matches!(&*seat, Seat::Taken(s) if s.token == token) {
            self.push_input(event);
        }
    }

    pub fn send_selection(&self, token: SeatToken, sel: Selection) {
        let sink = {
            let seat = self.seat.lock();
            if matches!(&*seat, Seat::Taken(s) if s.token == token) {
                self.clipboard.lock().clone()
            } else {
                None
            }
        };
        if let Some(sink) = sink {
            sink.set_selection(sel);
        }
    }

    pub fn set_audio(&self, token: SeatToken, wish: StreamWish) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.audio = wish;
            self.push_audio(AudioCommand::SetAudio(token, wish));
        }
    }

    pub fn set_mic(&self, token: SeatToken, wish: StreamWish) {
        let mut seat = self.seat.lock();
        if let Some(session) = seat.matching(token) {
            session.mic = wish;
            self.push_audio(AudioCommand::SetMic(token, wish));
        }
    }

    pub fn mic_packet(&self, token: SeatToken, packet: AudioPacket) {
        let seat = self.seat.lock();
        if matches!(&*seat, Seat::Taken(s) if s.token == token && s.mic == StreamWish::On) {
            self.push_audio(AudioCommand::MicPacket(token, packet));
        }
    }

    pub fn refuse(&self, token: SeatToken, detail: impl std::fmt::Display) {
        let removed = {
            let mut seat = self.seat.lock();
            let removed = seat.take_matching(token);
            if removed.is_some() {
                self.push_input(DesktopInput::ReleaseAll);
                self.push_audio(AudioCommand::SessionEnded(token));
            }
            removed
        };
        if let Some(session) = removed {
            let trimmed: String = detail.to_string().chars().take(Failure::MAX_LEN).collect();
            let failure = Failure::new(if trimmed.is_empty() {
                "protocol violation".to_string()
            } else {
                trimmed
            })
            .expect("non-empty bounded refusal");
            session.refuse(failure);
            self.wake();
        }
    }

    pub fn leave(&self, token: SeatToken) {
        let removed = {
            let mut seat = self.seat.lock();
            let removed = seat.take_matching(token);
            if removed.is_some() {
                self.push_input(DesktopInput::ReleaseAll);
                self.push_audio(AudioCommand::SessionEnded(token));
            }
            removed
        };
        if let Some(session) = removed {
            session.close();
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
