//! Native macOS Core Audio + AudioToolbox audio backend.

pub(crate) mod audiotoolbox;
mod audiotoolbox_ffi;
pub mod mic;
pub mod tap;
mod tap_ffi;

use super::jitter::JitterBuffer;
use super::{AudioBackend, AudioSource, MicSink};
use crate::protocol::AudioPacket;
use parking_lot::Mutex;
use std::sync::Arc;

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
    ) -> Result<Box<dyn AudioSource>, String> {
        let cap = tap::ProcessTapCapture::start(on_packet)?;
        Ok(Box::new(cap))
    }

    fn start_mic(&mut self, jitter: Arc<Mutex<JitterBuffer>>) -> Result<Box<dyn MicSink>, String> {
        let sink = mic::CoreAudioMicSink::start(jitter)?;
        Ok(Box::new(sink))
    }
}
