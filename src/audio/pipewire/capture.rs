//! PipeWire desktop audio capture (`stream.capture.sink = true`) -> 48 kHz stereo Opus.

use super::ffi::{raw, RawAudioPod, PW_ID_ANY};
use crate::audio::constants::{
    channel_count, DESKTOP_BITRATE, DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES,
    DESKTOP_INTERLEAVED_SAMPLES, MAX_OPUS_PACKET, SAMPLE_RATE,
};
use crate::audio::opus::OpusEncoder;
use crate::audio::AudioSource;
use crate::protocol::AudioPacket;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Arc;
use std::time::Instant;

struct CaptureState {
    stream: *mut raw::pw_stream,
    encoder: OpusEncoder,
    pending: Vec<i16>,
    opus_out: Vec<u8>,
    started: Instant,
    on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
}

// SAFETY: `CaptureState` is accessed exclusively on the PipeWire thread loop once connected,
// and dropped only after `pw_thread_loop_stop` joins that thread.
unsafe impl Send for CaptureState {}

/// Live PipeWire desktop sink-monitor capture stream.
pub(crate) struct PipeWireCapture {
    thread_loop: *mut raw::pw_thread_loop,
    stream: *mut raw::pw_stream,
    _events: Box<raw::pw_stream_events>,
    _state: Box<CaptureState>,
}

// SAFETY: owned by the audio coordinator thread; PipeWire objects are stopped and destroyed
// strictly in order on drop.
unsafe impl Send for PipeWireCapture {}

impl AudioSource for PipeWireCapture {}

impl PipeWireCapture {
    pub(crate) fn start(on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>) -> Result<Self, String> {
        let encoder = OpusEncoder::new(DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_BITRATE)?;
        let mut state = Box::new(CaptureState {
            stream: std::ptr::null_mut(),
            encoder,
            pending: Vec::with_capacity(DESKTOP_INTERLEAVED_SAMPLES * 2),
            opus_out: vec![0u8; MAX_OPUS_PACKET],
            started: Instant::now(),
            on_packet,
        });

        // SAFETY: PipeWire C API calls with checked non-null return pointers.
        unsafe {
            let thread_loop = raw::pw_thread_loop_new(c"voxl-audio".as_ptr(), std::ptr::null());
            if thread_loop.is_null() {
                return Err("pw_thread_loop_new failed".into());
            }

            let props = raw::pw_properties_new(
                c"media.type".as_ptr(),
                c"Audio".as_ptr(),
                c"media.category".as_ptr(),
                c"Capture".as_ptr(),
                c"media.role".as_ptr(),
                c"Screen".as_ptr(),
                c"stream.capture.sink".as_ptr(),
                c"true".as_ptr(),
                c"node.name".as_ptr(),
                c"voxl-desktop-audio".as_ptr(),
                c"node.latency".as_ptr(),
                c"480/48000".as_ptr(),
                std::ptr::null::<c_char>(),
            );
            if props.is_null() {
                raw::pw_thread_loop_destroy(thread_loop);
                return Err("pw_properties_new failed".into());
            }

            let mut events: Box<raw::pw_stream_events> = Box::new(std::mem::zeroed());
            events.version = raw::PW_VERSION_STREAM_EVENTS;
            events.state_changed = Some(on_state_changed);
            events.process = Some(on_process);

            let pw_loop = raw::pw_thread_loop_get_loop(thread_loop);
            let stream = raw::pw_stream_new_simple(
                pw_loop,
                c"voxl desktop audio".as_ptr(),
                props,
                &*events,
                (&mut *state as *mut CaptureState).cast(),
            );
            if stream.is_null() {
                raw::pw_thread_loop_destroy(thread_loop);
                return Err("pw_stream_new_simple failed".into());
            }
            state.stream = stream;

            let pod = RawAudioPod::new(SAMPLE_RATE, channel_count(DESKTOP_CHANNELS) as u32);
            let mut params = [pod.as_pod_ptr()];
            let flags = raw::PW_STREAM_FLAG_AUTOCONNECT
                | raw::PW_STREAM_FLAG_MAP_BUFFERS
                | raw::PW_STREAM_FLAG_RT_PROCESS;
            let rc = raw::pw_stream_connect(
                stream,
                raw::SPA_DIRECTION_INPUT,
                PW_ID_ANY,
                flags,
                params.as_mut_ptr(),
                1,
            );
            if rc < 0 {
                raw::pw_stream_destroy(stream);
                raw::pw_thread_loop_destroy(thread_loop);
                return Err(format!("pw_stream_connect failed: {rc}"));
            }

            let rc = raw::pw_thread_loop_start(thread_loop);
            if rc < 0 {
                raw::pw_stream_destroy(stream);
                raw::pw_thread_loop_destroy(thread_loop);
                return Err(format!("pw_thread_loop_start failed: {rc}"));
            }

            log::info!("PipeWire desktop audio capture started");
            Ok(Self {
                thread_loop,
                stream,
                _events: events,
                _state: state,
            })
        }
    }
}

impl Drop for PipeWireCapture {
    fn drop(&mut self) {
        // SAFETY: stop thread loop before destroying stream and loop so callbacks cannot race.
        unsafe {
            raw::pw_thread_loop_stop(self.thread_loop);
            raw::pw_stream_destroy(self.stream);
            raw::pw_thread_loop_destroy(self.thread_loop);
        }
        log::info!("PipeWire desktop audio capture stopped");
    }
}

unsafe extern "C" fn on_state_changed(
    _data: *mut c_void,
    _old: raw::pw_stream_state,
    state: raw::pw_stream_state,
    error: *const c_char,
) {
    if state == raw::PW_STREAM_STATE_ERROR && !error.is_null() {
        let msg = CStr::from_ptr(error).to_string_lossy();
        log::warn!("PipeWire desktop capture error: {msg}");
    }
}

unsafe extern "C" fn on_process(data: *mut c_void) {
    let state = &mut *data.cast::<CaptureState>();
    let pw_buf = raw::pw_stream_dequeue_buffer(state.stream);
    if pw_buf.is_null() {
        return;
    }

    let spa_buf = (*pw_buf).buffer;
    if !spa_buf.is_null() && (*spa_buf).n_datas > 0 && !(*spa_buf).datas.is_null() {
        let d = &*(*spa_buf).datas;
        if !d.data.is_null() && !d.chunk.is_null() {
            let chunk = &*d.chunk;
            let offset = chunk.offset as usize;
            let size = chunk.size as usize;
            if offset + size <= d.maxsize as usize && size >= 2 {
                let bytes = std::slice::from_raw_parts(d.data.cast::<u8>().add(offset), size);
                for pair in bytes.chunks_exact(2) {
                    state.pending.push(i16::from_ne_bytes([pair[0], pair[1]]));
                }
            }
        }
    }
    raw::pw_stream_queue_buffer(state.stream, pw_buf);

    while state.pending.len() >= DESKTOP_INTERLEAVED_SAMPLES {
        let frame = &state.pending[..DESKTOP_INTERLEAVED_SAMPLES];
        let silent = frame.iter().all(|&s| s == 0);
        if !silent {
            match state.encoder.encode_i16(frame, &mut state.opus_out) {
                Ok(n) if n > 0 => {
                    let pts_us = state.started.elapsed().as_micros() as u64;
                    if let Ok(pkt) = AudioPacket::new(
                        pts_us,
                        DESKTOP_FRAME_SAMPLES,
                        DESKTOP_CHANNELS,
                        state.opus_out[..n].to_vec(),
                    ) {
                        (state.on_packet)(pkt);
                    }
                }
                Ok(_) => {}
                Err(e) => log::warn!("PipeWire desktop opus encode failed: {e}"),
            }
        }
        state.pending.drain(..DESKTOP_INTERLEAVED_SAMPLES);
    }
}
