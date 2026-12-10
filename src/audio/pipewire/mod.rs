//! PipeWire-only Linux audio backend (desktop sink monitor capture + virtual microphone).

mod capture;
mod ffi;
mod mic;

use super::jitter::JitterBuffer;
use super::{AudioBackend, AudioSource, MicSink};
use crate::protocol::AudioPacket;
use parking_lot::Mutex;
use std::sync::Arc;

/// Linux PipeWire backend.
pub struct PipeWireBackend;

impl PipeWireBackend {
    pub fn new() -> Self {
        ffi::init_once();
        Self
    }
}

impl Default for PipeWireBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioBackend for PipeWireBackend {
    fn start_desktop(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn AudioSource>, String> {
        let cap = capture::PipeWireCapture::start(on_packet, on_error)?;
        Ok(Box::new(cap))
    }

    fn start_mic(
        &mut self,
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn MicSink>, String> {
        let mic = mic::PipeWireMic::start(jitter, on_error)?;
        Ok(Box::new(mic))
    }
}
