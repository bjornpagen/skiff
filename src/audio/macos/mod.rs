//! Native macOS Core Audio + AudioToolbox audio backend.

pub(crate) mod audiotoolbox;
pub(crate) mod audiotoolbox_ffi;
pub mod mic;
pub mod tap;
mod tap_ffi;

use super::jitter::JitterBuffer;
use super::{AudioBackend, AudioError, AudioSource, MicSink, OnError};
use crate::protocol::AudioPacket;
use parking_lot::Mutex;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum CoreAudioError {
    #[error("macOS virtual microphone requires an AudioServerPlugIn HAL driver (not installed)")]
    MissingMicDriver,
    #[error("CoreAudio CATapDescription unavailable (requires macOS 14.2+)")]
    TapUnavailable,
    #[error("CATapDescription init failed")]
    TapDescription,
    #[error("unsupported CoreAudio tap format (id={id:#x}, flags={flags:#x}, bits={bits})")]
    TapFormat { id: u32, flags: u32, bits: u32 },
    #[error("invalid tap sample rate: {0}")]
    TapRate(f64),
    #[error("AudioConverterNew(resample {rate}Hz -> 48000Hz) failed: {status}")]
    Resampler { rate: f64, status: i32 },
    #[error("TranslatePIDToProcessObject failed: {0}")]
    TranslatePid(i32),
    #[error("AudioHardwareCreateProcessTap failed: {0}")]
    CreateTap(i32),
    #[error("read kAudioTapPropertyUID failed: {0}")]
    ReadUid(i32),
    #[error("read kAudioTapPropertyFormat failed: {0}")]
    ReadFormat(i32),
    #[error("AudioHardwareCreateAggregateDevice failed: {0}")]
    CreateAggregate(i32),
    #[error("AudioDeviceCreateIOProcID failed: {0}")]
    CreateIoProc(i32),
    #[error("AudioDeviceStart failed: {0}")]
    Start(i32),
}

/// Native macOS Core Audio backend.
pub struct MacOsBackend;

impl MacOsBackend {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MacOsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioBackend for MacOsBackend {
    fn start_desktop(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn AudioSource>, String> {
        self.start_desktop_typed(on_packet, super::text_callback(on_error))
            .map_err(|e| e.to_string())
    }

    fn start_desktop_typed(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: OnError,
    ) -> Result<Box<dyn AudioSource>, AudioError> {
        let cap = tap::ProcessTapCapture::start_typed(on_packet, on_error)?;
        Ok(Box::new(cap))
    }

    fn start_mic(
        &mut self,
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn MicSink>, String> {
        self.start_mic_typed(jitter, super::text_callback(on_error))
            .map_err(|e| e.to_string())
    }

    fn start_mic_typed(
        &mut self,
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: OnError,
    ) -> Result<Box<dyn MicSink>, AudioError> {
        let sink = mic::CoreAudioMicSink::start_typed(jitter, on_error)?;
        Ok(Box::new(sink))
    }
}
