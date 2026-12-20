//! First-class 48 kHz Opus desktop audio & virtual microphone subsystem.
//!
//! - Linux: **PipeWire-only** (`pipewire` module) — captures from the default PipeWire
//!   sink monitor (`stream.capture.sink = true`) and publishes a virtual PipeWire
//!   microphone source (`Audio/Source/Virtual`) directly over PipeWire native APIs.
//! - macOS: **Native Core Audio + AudioToolbox** (`macos` module) — captures via macOS
//!   14.2+ Core Audio Process Taps (`CATapDescription` + `AudioHardwareCreateProcessTap`),
//!   encodes/decodes Opus natively via `AudioToolbox.framework` (`kAudioFormatOpus`).
//!
//! Audio packets travel on the control stream (`Down::Audio`, `Up::MicPacket`) so video's
//! 1-frame `Took` gate never blocks or stalls audio.

pub mod constants;
pub mod jitter;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod opus;
#[cfg(target_os = "linux")]
pub mod pipewire;
pub(crate) mod spsc;
#[cfg(test)]
mod tests;

use crate::protocol::{AudioPacket, AudioStatus, Failure, StreamWish};
use crate::seat::SeatToken;
use constants::{DECODED_MAX_SAMPLES, MIC_CHANNELS};
use jitter::JitterBuffer;
use opus::OpusDecoder;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tokio::sync::oneshot;

/// Bounded history of ended session tokens so late commands from displaced/ended readers
/// can never revive or disturb audio state.
const ENDED_TOKEN_HISTORY: usize = 64;

/// Control-stream delivery sink implemented by `seat::Desk` (or a mock in tests).
pub trait AudioSink: Send + Sync + 'static {
    fn on_audio_packet(&self, token: SeatToken, packet: AudioPacket);
    fn on_audio_status(&self, token: SeatToken, status: AudioStatus);
    fn on_mic_status(&self, token: SeatToken, status: AudioStatus);
}

/// Active desktop audio capture stream; stops capture cleanly when dropped.
pub trait AudioSource: Send {}

/// Active virtual microphone sink; stops and removes the virtual device when dropped.
pub trait MicSink: Send {}

/// Starting the coordinator or one of its platform devices.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// A backend implementing only the original string-returning interface.
    #[error("{0}")]
    Legacy(String),
    #[error("{0}")]
    Opus(#[from] opus::OpusError),
    #[error("no {name} thread: {source}")]
    Spawn {
        name: &'static str,
        source: std::io::Error,
    },
    #[error("no audio monitor")]
    NoMonitor,
    #[error("no virtual mic")]
    NoMic,
    #[cfg(target_os = "linux")]
    #[error("pw_thread_loop_new failed")]
    PipeWireLoop,
    #[cfg(target_os = "linux")]
    #[error("pw_properties_new failed")]
    PipeWireProperties,
    #[cfg(target_os = "linux")]
    #[error("pw_stream_new_simple failed")]
    PipeWireStream,
    #[cfg(target_os = "linux")]
    #[error("pw_stream_connect failed: {0}")]
    PipeWireConnect(i32),
    #[cfg(target_os = "linux")]
    #[error("pw_thread_loop_start failed: {0}")]
    PipeWireStart(i32),
    #[cfg(target_os = "macos")]
    #[error("{0}")]
    CoreAudio(#[from] macos::CoreAudioError),
}

/// PipeWire supplies a state transition and an optional C string, with no errno.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeWireEndpoint {
    Desktop,
    Microphone,
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.message())]
pub struct PipeWireStreamError {
    pub endpoint: PipeWireEndpoint,
    pub previous_state: i32,
    pub state: i32,
    pub detail: Option<Vec<u8>>,
}

#[cfg(any(target_os = "linux", test))]
impl PipeWireStreamError {
    fn message(&self) -> std::borrow::Cow<'_, str> {
        if let Some(bytes) = &self.detail {
            return String::from_utf8_lossy(bytes);
        }
        match self.endpoint {
            PipeWireEndpoint::Desktop => {
                "PipeWire desktop capture stream entered error state".into()
            }
            PipeWireEndpoint::Microphone => {
                "PipeWire virtual microphone entered error state".into()
            }
        }
    }
}

/// Errors reported after a device has started. A native stream may supply only text.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StreamError {
    /// Opaque text supplied by a legacy backend.
    #[error("{0}")]
    Device(String),
    #[cfg(any(target_os = "linux", test))]
    #[error("{0}")]
    PipeWire(#[from] PipeWireStreamError),
    #[error("{0}")]
    Opus(#[from] opus::OpusError),
    #[cfg(target_os = "macos")]
    #[error("AudioConverterFillComplexBuffer(resample) failed: {0}")]
    Resample(i32),
}

/// Receives structured failures from a running stream.
pub type OnError = Arc<dyn Fn(StreamError) + Send + Sync>;

fn text_callback(on_error: Arc<dyn Fn(String) + Send + Sync>) -> OnError {
    Arc::new(move |error| on_error(error.to_string()))
}

/// Asynchronous runtime error reported by an active platform audio backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    DesktopFailed(String),
    MicFailed(String),
}

/// An event before the stream failure is formatted for a legacy callback or the wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypedAudioEvent {
    DesktopFailed(StreamError),
    MicFailed(StreamError),
}

/// Platform audio backend creating desktop capture sources and virtual microphone sinks.
///
/// The typed methods default to the original methods for existing implementers.
/// Native backends override them to keep the error and its source through the controller.
pub trait AudioBackend: Send + 'static {
    fn start_desktop(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn AudioSource>, String>;

    fn start_mic(
        &mut self,
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn MicSink>, String>;

    fn start_desktop_typed(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: OnError,
    ) -> Result<Box<dyn AudioSource>, AudioError> {
        self.start_desktop(
            on_packet,
            Arc::new(move |msg| on_error(StreamError::Device(msg))),
        )
        .map_err(AudioError::Legacy)
    }

    fn start_mic_typed(
        &mut self,
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: OnError,
    ) -> Result<Box<dyn MicSink>, AudioError> {
        self.start_mic(
            jitter,
            Arc::new(move |msg| on_error(StreamError::Device(msg))),
        )
        .map_err(AudioError::Legacy)
    }
}

/// Commands dispatched by the seated session's control reader to the audio coordinator.
#[derive(Debug)]
pub enum AudioCommand {
    SetAudio(SeatToken, StreamWish),
    SetMic(SeatToken, StreamWish),
    MicPacket(SeatToken, AudioPacket),
    SessionEnded(SeatToken),
}

/// Handle to the running audio coordinator thread returned by [`spawn`].
pub struct AudioHandle {
    pub commands: mpsc::Sender<AudioCommand>,
    pub finished: oneshot::Receiver<()>,
}

enum DesktopState {
    Off,
    Active {
        token: SeatToken,
        _stream: Box<dyn AudioSource>,
    },
    Unavailable(Failure),
}

impl DesktopState {
    fn status(&self) -> AudioStatus {
        match self {
            DesktopState::Off => AudioStatus::Off,
            DesktopState::Active { .. } => AudioStatus::Active,
            DesktopState::Unavailable(f) => AudioStatus::Unavailable(f.clone()),
        }
    }
}

enum MicState {
    Off,
    Active {
        token: SeatToken,
        _stream: Box<dyn MicSink>,
        decoder: OpusDecoder,
    },
    Unavailable(Failure),
}

impl MicState {
    fn status(&self) -> AudioStatus {
        match self {
            MicState::Off => AudioStatus::Off,
            MicState::Active { .. } => AudioStatus::Active,
            MicState::Unavailable(f) => AudioStatus::Unavailable(f.clone()),
        }
    }
}

/// State machine coordinating desktop audio capture and virtual microphone playback.
pub struct AudioController<B: AudioBackend, S: AudioSink> {
    backend: B,
    sink: Arc<S>,
    active_token: Option<SeatToken>,
    ended_tokens: VecDeque<SeatToken>,
    desktop: DesktopState,
    mic: MicState,
    jitter: Arc<Mutex<JitterBuffer>>,
    decode_buf: Vec<i16>,
    event_tx: mpsc::Sender<(SeatToken, TypedAudioEvent)>,
    event_rx: mpsc::Receiver<(SeatToken, TypedAudioEvent)>,
}

impl<B: AudioBackend, S: AudioSink> AudioController<B, S> {
    pub fn new(backend: B, sink: Arc<S>) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        Self {
            backend,
            sink,
            active_token: None,
            ended_tokens: VecDeque::with_capacity(ENDED_TOKEN_HISTORY),
            desktop: DesktopState::Off,
            mic: MicState::Off,
            jitter: Arc::new(Mutex::new(JitterBuffer::new())),
            decode_buf: vec![0i16; DECODED_MAX_SAMPLES],
            event_tx,
            event_rx,
        }
    }

    pub fn desktop_status(&self) -> AudioStatus {
        self.desktop.status()
    }

    pub fn mic_status(&self) -> AudioStatus {
        self.mic.status()
    }

    pub fn jitter(&self) -> &Arc<Mutex<JitterBuffer>> {
        &self.jitter
    }

    pub fn has_active_stream(&self) -> bool {
        matches!(self.desktop, DesktopState::Active { .. })
            || matches!(self.mic, MicState::Active { .. })
    }

    /// Drains any pending asynchronous backend error events and updates session state.
    pub fn drain_events(&mut self) {
        while let Ok((token, event)) = self.event_rx.try_recv() {
            self.handle_event_typed(token, event);
        }
    }

    /// Handles one asynchronous backend runtime error for `token`, transitioning the
    /// affected stream to [`AudioStatus::Unavailable`] if `token` still owns it.
    pub fn handle_event(&mut self, token: SeatToken, event: AudioEvent) {
        let event = match event {
            AudioEvent::DesktopFailed(msg) => {
                TypedAudioEvent::DesktopFailed(StreamError::Device(msg))
            }
            AudioEvent::MicFailed(msg) => TypedAudioEvent::MicFailed(StreamError::Device(msg)),
        };
        self.handle_event_typed(token, event);
    }

    /// Handles a structured failure for the current stream owner.
    pub fn handle_event_typed(&mut self, token: SeatToken, event: TypedAudioEvent) {
        match event {
            TypedAudioEvent::DesktopFailed(err) => {
                if matches!(self.desktop, DesktopState::Active { token: t, .. } if t == token) {
                    log::warn!("desktop audio runtime error: {err}");
                    let failure = failure_detail(&err);
                    self.desktop = DesktopState::Unavailable(failure.clone());
                    self.sink
                        .on_audio_status(token, AudioStatus::Unavailable(failure));
                }
            }
            TypedAudioEvent::MicFailed(err) => {
                if matches!(self.mic, MicState::Active { token: t, .. } if t == token) {
                    log::warn!("microphone runtime error: {err}");
                    let failure = failure_detail(&err);
                    self.mic = MicState::Unavailable(failure.clone());
                    self.jitter.lock().reset();
                    self.sink
                        .on_mic_status(token, AudioStatus::Unavailable(failure));
                }
            }
        }
    }

    /// Processes one command, ignoring stale [`SeatToken`]s and notifying [`AudioSink`].
    pub fn handle(&mut self, cmd: AudioCommand) {
        self.drain_events();
        match cmd {
            AudioCommand::SetAudio(token, wish) => {
                if self.claim_or_match(token) {
                    self.set_audio(token, wish);
                }
            }
            AudioCommand::SetMic(token, wish) => {
                if self.claim_or_match(token) {
                    self.set_mic(token, wish);
                }
            }
            AudioCommand::MicPacket(token, pkt) => {
                if self.active_token == Some(token) {
                    self.push_mic_packet(token, pkt);
                }
            }
            AudioCommand::SessionEnded(token) => self.end_session(token),
        }
    }

    fn record_ended(&mut self, token: SeatToken) {
        if self.ended_tokens.contains(&token) {
            return;
        }
        if self.ended_tokens.len() == ENDED_TOKEN_HISTORY {
            self.ended_tokens.pop_front();
        }
        self.ended_tokens.push_back(token);
    }

    fn claim_or_match(&mut self, token: SeatToken) -> bool {
        if self.ended_tokens.contains(&token) {
            return false;
        }
        match self.active_token {
            None => {
                self.active_token = Some(token);
                true
            }
            Some(cur) => cur == token,
        }
    }

    fn end_session(&mut self, token: SeatToken) {
        self.record_ended(token);
        if self.active_token == Some(token) {
            self.stop_all();
            self.active_token = None;
        }
    }

    fn set_audio(&mut self, token: SeatToken, wish: StreamWish) {
        match wish {
            StreamWish::Off => {
                self.desktop = DesktopState::Off;
                self.sink.on_audio_status(token, AudioStatus::Off);
            }
            StreamWish::On => {
                if matches!(self.desktop, DesktopState::Active { token: t, .. } if t == token) {
                    self.sink.on_audio_status(token, AudioStatus::Active);
                    return;
                }
                let sink = self.sink.clone();
                let cb: Arc<dyn Fn(AudioPacket) + Send + Sync> =
                    Arc::new(move |pkt| sink.on_audio_packet(token, pkt));
                let err_tx = self.event_tx.clone();
                let on_err: OnError = Arc::new(move |msg| {
                    let _ = err_tx.send((token, TypedAudioEvent::DesktopFailed(msg)));
                });
                match self.backend.start_desktop_typed(cb, on_err) {
                    Ok(stream) => {
                        self.desktop = DesktopState::Active {
                            token,
                            _stream: stream,
                        };
                        self.sink.on_audio_status(token, AudioStatus::Active);
                    }
                    Err(e) => {
                        log::warn!("desktop audio unavailable: {e}");
                        let failure = failure_detail(&e);
                        self.desktop = DesktopState::Unavailable(failure.clone());
                        self.sink
                            .on_audio_status(token, AudioStatus::Unavailable(failure));
                    }
                }
            }
        }
    }

    fn set_mic(&mut self, token: SeatToken, wish: StreamWish) {
        match wish {
            StreamWish::Off => {
                self.mic = MicState::Off;
                let stats = self.jitter.lock().reset();
                if stats.dropped_samples > 0 || stats.underruns > 0 {
                    log::info!(
                        "microphone off ({} samples dropped, {} underruns)",
                        stats.dropped_samples,
                        stats.underruns
                    );
                }
                self.sink.on_mic_status(token, AudioStatus::Off);
            }
            StreamWish::On => {
                if matches!(self.mic, MicState::Active { token: t, .. } if t == token) {
                    self.sink.on_mic_status(token, AudioStatus::Active);
                    return;
                }
                let decoder = match OpusDecoder::new_typed(MIC_CHANNELS) {
                    Ok(dec) => dec,
                    Err(e) => {
                        log::warn!("microphone opus decoder unavailable: {e}");
                        let failure = failure_detail(&e);
                        self.mic = MicState::Unavailable(failure.clone());
                        self.sink
                            .on_mic_status(token, AudioStatus::Unavailable(failure));
                        return;
                    }
                };
                self.jitter.lock().reset();
                let err_tx = self.event_tx.clone();
                let on_err: OnError = Arc::new(move |msg| {
                    let _ = err_tx.send((token, TypedAudioEvent::MicFailed(msg)));
                });
                match self.backend.start_mic_typed(self.jitter.clone(), on_err) {
                    Ok(stream) => {
                        self.mic = MicState::Active {
                            token,
                            _stream: stream,
                            decoder,
                        };
                        self.sink.on_mic_status(token, AudioStatus::Active);
                    }
                    Err(e) => {
                        log::warn!("microphone unavailable: {e}");
                        let failure = failure_detail(&e);
                        self.mic = MicState::Unavailable(failure.clone());
                        self.sink
                            .on_mic_status(token, AudioStatus::Unavailable(failure));
                    }
                }
            }
        }
    }

    fn push_mic_packet(&mut self, token: SeatToken, pkt: AudioPacket) {
        let MicState::Active {
            token: active_token,
            decoder,
            ..
        } = &mut self.mic
        else {
            return;
        };
        if *active_token != token {
            return;
        }
        if pkt.channels() != MIC_CHANNELS {
            log::warn!(
                "microphone packet refused: expected {:?}, got {:?}",
                MIC_CHANNELS,
                pkt.channels()
            );
            return;
        }
        match decoder.decode_i16_typed(pkt.opus(), &mut self.decode_buf) {
            Ok(samples) => self.jitter.lock().push(&self.decode_buf[..samples]),
            Err(e) => log::warn!("microphone packet refused by opus decoder: {e}"),
        }
    }

    fn stop_all(&mut self) {
        self.desktop = DesktopState::Off;
        self.mic = MicState::Off;
        self.jitter.lock().reset();
    }
}

fn failure_detail(error: &impl std::fmt::Display) -> Failure {
    let trimmed: String = error.to_string().chars().take(Failure::MAX_LEN).collect();
    Failure::new(if trimmed.is_empty() {
        "audio backend unavailable".to_string()
    } else {
        trimmed
    })
    .expect("non-empty bounded detail")
}

/// Spawns the dedicated audio coordinator thread for the current platform backend.
pub fn spawn<S: AudioSink>(sink: Arc<S>) -> Result<AudioHandle, String> {
    spawn_typed(sink).map_err(|e| e.to_string())
}

/// Spawns the audio coordinator and retains the thread creation error.
pub fn spawn_typed<S: AudioSink>(sink: Arc<S>) -> Result<AudioHandle, AudioError> {
    let (tx, rx) = mpsc::channel::<AudioCommand>();
    let (done_tx, finished) = oneshot::channel();
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            #[cfg(target_os = "linux")]
            let backend = pipewire::PipeWireBackend::new();
            #[cfg(target_os = "macos")]
            let backend = macos::MacOsBackend::new();
            let mut ctrl = AudioController::new(backend, sink);
            loop {
                ctrl.drain_events();
                let next = if ctrl.has_active_stream() {
                    match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(cmd) => Some(cmd),
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => None,
                    }
                } else {
                    rx.recv().ok()
                };
                let Some(cmd) = next else {
                    break;
                };
                ctrl.handle(cmd);
            }
            ctrl.stop_all();
            let _ = done_tx.send(());
        })
        .map_err(|e| AudioError::Spawn {
            name: "audio",
            source: e,
        })?;
    Ok(AudioHandle {
        commands: tx,
        finished,
    })
}
