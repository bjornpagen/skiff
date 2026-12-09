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
#[cfg(test)]
mod tests;

use crate::protocol::{AudioPacket, AudioStatus, AudioWish, Failure, MicWish};
use constants::{DECODED_MAX_SAMPLES, MIC_CHANNELS};
use jitter::JitterBuffer;
use opus::OpusDecoder;
use parking_lot::Mutex;
use std::sync::mpsc;
use std::sync::Arc;

/// Control-stream delivery sink implemented by `seat::Desk` (or a mock in tests).
pub trait AudioSink: Send + Sync + 'static {
    fn on_audio_packet(&self, packet: AudioPacket);
    fn on_audio_status(&self, status: AudioStatus);
    fn on_mic_status(&self, status: AudioStatus);
}

/// Active desktop audio capture stream; stops capture cleanly when dropped.
pub trait AudioSource: Send {}

/// Active virtual microphone sink; stops and removes the virtual device when dropped.
pub trait MicSink: Send {}

/// Platform audio backend creating desktop capture sources and virtual microphone sinks.
pub trait AudioBackend: Send + 'static {
    fn start_desktop(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
    ) -> Result<Box<dyn AudioSource>, String>;

    fn start_mic(&mut self, jitter: Arc<Mutex<JitterBuffer>>) -> Result<Box<dyn MicSink>, String>;
}

/// Commands dispatched by the seated session's control reader to the audio coordinator.
#[derive(Debug)]
pub enum AudioCommand {
    SetAudio(AudioWish),
    SetMic(MicWish),
    MicPacket(AudioPacket),
    SessionEnded,
}

/// State machine coordinating desktop audio capture and virtual microphone playback.
pub struct AudioController<B: AudioBackend, S: AudioSink> {
    backend: B,
    sink: Arc<S>,
    desktop_wish: AudioWish,
    desktop_status: AudioStatus,
    desktop_stream: Option<Box<dyn AudioSource>>,
    mic_wish: MicWish,
    mic_status: AudioStatus,
    mic_stream: Option<Box<dyn MicSink>>,
    jitter: Arc<Mutex<JitterBuffer>>,
    decoder: Option<OpusDecoder>,
    decode_buf: Vec<i16>,
}

impl<B: AudioBackend, S: AudioSink> AudioController<B, S> {
    pub fn new(backend: B, sink: Arc<S>) -> Self {
        Self {
            backend,
            sink,
            desktop_wish: AudioWish::Off,
            desktop_status: AudioStatus::Off,
            desktop_stream: None,
            mic_wish: MicWish::Off,
            mic_status: AudioStatus::Off,
            mic_stream: None,
            jitter: Arc::new(Mutex::new(JitterBuffer::new())),
            decoder: None,
            decode_buf: vec![0i16; DECODED_MAX_SAMPLES],
        }
    }

    pub fn desktop_status(&self) -> &AudioStatus {
        &self.desktop_status
    }

    pub fn mic_status(&self) -> &AudioStatus {
        &self.mic_status
    }

    pub fn jitter(&self) -> &Arc<Mutex<JitterBuffer>> {
        &self.jitter
    }

    /// Processes one command, updating active streams and notifying [`AudioSink`].
    pub fn handle(&mut self, cmd: AudioCommand) {
        match cmd {
            AudioCommand::SetAudio(wish) => self.set_audio(wish),
            AudioCommand::SetMic(wish) => self.set_mic(wish),
            AudioCommand::MicPacket(pkt) => self.push_mic_packet(pkt),
            AudioCommand::SessionEnded => self.stop_all(),
        }
    }

    fn set_audio(&mut self, wish: AudioWish) {
        self.desktop_wish = wish;
        match wish {
            AudioWish::Off => {
                self.desktop_stream = None;
                self.desktop_status = AudioStatus::Off;
                self.sink.on_audio_status(AudioStatus::Off);
            }
            AudioWish::On => {
                if self.desktop_stream.is_some() {
                    self.sink.on_audio_status(AudioStatus::Active);
                    return;
                }
                let sink = self.sink.clone();
                let cb: Arc<dyn Fn(AudioPacket) + Send + Sync> =
                    Arc::new(move |pkt| sink.on_audio_packet(pkt));
                match self.backend.start_desktop(cb) {
                    Ok(stream) => {
                        self.desktop_stream = Some(stream);
                        self.desktop_status = AudioStatus::Active;
                        self.sink.on_audio_status(AudioStatus::Active);
                    }
                    Err(e) => {
                        log::warn!("desktop audio unavailable: {e}");
                        let status = AudioStatus::Unavailable(failure_detail(&e));
                        self.desktop_status = status.clone();
                        self.sink.on_audio_status(status);
                    }
                }
            }
        }
    }

    fn set_mic(&mut self, wish: MicWish) {
        self.mic_wish = wish;
        match wish {
            MicWish::Off => {
                self.mic_stream = None;
                let stats = self.jitter.lock().reset();
                if stats.dropped_samples > 0 || stats.underruns > 0 {
                    log::info!(
                        "microphone off ({} samples dropped, {} underruns)",
                        stats.dropped_samples,
                        stats.underruns
                    );
                }
                self.mic_status = AudioStatus::Off;
                self.sink.on_mic_status(AudioStatus::Off);
            }
            MicWish::On => {
                if self.mic_stream.is_some() {
                    self.sink.on_mic_status(AudioStatus::Active);
                    return;
                }
                if self.decoder.is_none() {
                    match OpusDecoder::new(MIC_CHANNELS) {
                        Ok(dec) => self.decoder = Some(dec),
                        Err(e) => {
                            log::warn!("microphone opus decoder unavailable: {e}");
                            let status = AudioStatus::Unavailable(failure_detail(&e));
                            self.mic_status = status.clone();
                            self.sink.on_mic_status(status);
                            return;
                        }
                    }
                }
                self.jitter.lock().reset();
                match self.backend.start_mic(self.jitter.clone()) {
                    Ok(stream) => {
                        self.mic_stream = Some(stream);
                        self.mic_status = AudioStatus::Active;
                        self.sink.on_mic_status(AudioStatus::Active);
                    }
                    Err(e) => {
                        log::warn!("microphone unavailable: {e}");
                        let status = AudioStatus::Unavailable(failure_detail(&e));
                        self.mic_status = status.clone();
                        self.sink.on_mic_status(status);
                    }
                }
            }
        }
    }

    fn push_mic_packet(&mut self, pkt: AudioPacket) {
        if self.mic_wish != MicWish::On || self.mic_stream.is_none() {
            return;
        }
        let Some(dec) = self.decoder.as_mut() else {
            return;
        };
        match dec.decode_i16(pkt.opus(), &mut self.decode_buf) {
            Ok(samples) => self.jitter.lock().push(&self.decode_buf[..samples]),
            Err(e) => log::warn!("microphone packet refused by opus decoder: {e}"),
        }
    }

    fn stop_all(&mut self) {
        self.desktop_wish = AudioWish::Off;
        self.desktop_stream = None;
        self.desktop_status = AudioStatus::Off;
        self.mic_wish = MicWish::Off;
        self.mic_stream = None;
        self.mic_status = AudioStatus::Off;
        self.jitter.lock().reset();
    }
}

fn failure_detail(msg: &str) -> Failure {
    let trimmed: String = msg.chars().take(Failure::MAX_LEN).collect();
    Failure::new(if trimmed.is_empty() {
        "audio backend unavailable".to_string()
    } else {
        trimmed
    })
    .expect("non-empty bounded detail")
}

/// Spawns the dedicated audio coordinator thread for the current platform backend.
pub fn spawn<S: AudioSink>(sink: Arc<S>) -> Result<mpsc::Sender<AudioCommand>, String> {
    let (tx, rx) = mpsc::channel::<AudioCommand>();
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            #[cfg(target_os = "linux")]
            let backend = pipewire::PipeWireBackend::new();
            #[cfg(target_os = "macos")]
            let backend = macos::MacOsBackend::new();
            let mut ctrl = AudioController::new(backend, sink);
            while let Ok(cmd) = rx.recv() {
                ctrl.handle(cmd);
            }
            ctrl.handle(AudioCommand::SessionEnded);
        })
        .map_err(|e| format!("no audio thread: {e}"))?;
    Ok(tx)
}
