//! PipeWire virtual microphone source node (`Audio/Source/Virtual`, 48 kHz mono).
//!
//! Feeds decoded PCM frames from [`JitterBuffer`] into a virtual PipeWire microphone
//! that desktop applications can select directly without FIFO plumbing or speaker echo loops.

use super::ffi::{raw, RawAudioPod, PW_ID_ANY};
use crate::audio::constants::{channel_count, MIC_CHANNELS, MIC_MONO_SAMPLES, SAMPLE_RATE};
use crate::audio::jitter::JitterBuffer;
use crate::audio::{AudioError, MicSink, OnError, PipeWireEndpoint, PipeWireStreamError};
use parking_lot::Mutex;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Arc;

/// Preallocated fallback scratch capacity (samples) for unaligned SPA buffers.
const UNALIGNED_SCRATCH_SAMPLES: usize = MIC_MONO_SAMPLES * 4;

struct MicState {
    stream: *mut raw::pw_stream,
    jitter: Arc<Mutex<JitterBuffer>>,
    scratch: Vec<i16>,
    on_error: OnError,
}

// SAFETY: `MicState` is accessed on the PipeWire thread loop once connected, and dropped
// only after `pw_thread_loop_stop` joins that thread.
unsafe impl Send for MicState {}

/// Live PipeWire virtual microphone source node.
pub(crate) struct PipeWireMic {
    thread_loop: *mut raw::pw_thread_loop,
    stream: *mut raw::pw_stream,
    _events: Box<raw::pw_stream_events>,
    _state: Box<MicState>,
}

// SAFETY: owned by the audio coordinator thread; PipeWire objects are stopped and destroyed
// strictly in order on drop.
unsafe impl Send for PipeWireMic {}

impl MicSink for PipeWireMic {}

impl PipeWireMic {
    pub(crate) fn start(
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: OnError,
    ) -> Result<Self, AudioError> {
        let mut state = Box::new(MicState {
            stream: std::ptr::null_mut(),
            jitter,
            scratch: vec![0i16; UNALIGNED_SCRATCH_SAMPLES],
            on_error,
        });

        // SAFETY: PipeWire C API calls with checked non-null return pointers.
        unsafe {
            let thread_loop = raw::pw_thread_loop_new(c"skiff-mic".as_ptr(), std::ptr::null());
            if thread_loop.is_null() {
                return Err(AudioError::PipeWireLoop);
            }

            // Do NOT set `media.category = "Playback"` or `PW_STREAM_FLAG_AUTOCONNECT` on an
            // `Audio/Source/Virtual` node, otherwise WirePlumber auto-links the virtual mic
            // straight to the default speaker sink and creates a feedback echo loop.
            let props = raw::pw_properties_new(
                c"media.type".as_ptr(),
                c"Audio".as_ptr(),
                c"media.class".as_ptr(),
                c"Audio/Source/Virtual".as_ptr(),
                c"node.name".as_ptr(),
                c"skiff-mic".as_ptr(),
                c"node.description".as_ptr(),
                c"skiff Microphone".as_ptr(),
                c"node.latency".as_ptr(),
                c"960/48000".as_ptr(),
                std::ptr::null::<c_char>(),
            );
            if props.is_null() {
                raw::pw_thread_loop_destroy(thread_loop);
                return Err(AudioError::PipeWireProperties);
            }

            let mut events: Box<raw::pw_stream_events> = Box::new(std::mem::zeroed());
            events.version = raw::PW_VERSION_STREAM_EVENTS;
            events.state_changed = Some(on_state_changed);
            events.process = Some(on_process);

            let pw_loop = raw::pw_thread_loop_get_loop(thread_loop);
            let stream = raw::pw_stream_new_simple(
                pw_loop,
                c"skiff virtual microphone".as_ptr(),
                props,
                &*events,
                (&mut *state as *mut MicState).cast(),
            );
            if stream.is_null() {
                raw::pw_thread_loop_destroy(thread_loop);
                return Err(AudioError::PipeWireStream);
            }
            state.stream = stream;

            let pod = RawAudioPod::new(SAMPLE_RATE, channel_count(MIC_CHANNELS) as u32);
            let mut params = [pod.as_pod_ptr()];
            let flags = raw::PW_STREAM_FLAG_MAP_BUFFERS | raw::PW_STREAM_FLAG_RT_PROCESS;
            let rc = raw::pw_stream_connect(
                stream,
                raw::SPA_DIRECTION_OUTPUT,
                PW_ID_ANY,
                flags,
                params.as_mut_ptr(),
                1,
            );
            if rc < 0 {
                raw::pw_stream_destroy(stream);
                raw::pw_thread_loop_destroy(thread_loop);
                return Err(AudioError::PipeWireConnect(rc));
            }

            let rc = raw::pw_thread_loop_start(thread_loop);
            if rc < 0 {
                raw::pw_stream_destroy(stream);
                raw::pw_thread_loop_destroy(thread_loop);
                return Err(AudioError::PipeWireStart(rc));
            }

            log::info!("PipeWire virtual microphone started");
            Ok(Self {
                thread_loop,
                stream,
                _events: events,
                _state: state,
            })
        }
    }
}

impl Drop for PipeWireMic {
    fn drop(&mut self) {
        // SAFETY: stop thread loop before destroying stream and loop so callbacks cannot race.
        unsafe {
            raw::pw_thread_loop_stop(self.thread_loop);
            raw::pw_stream_destroy(self.stream);
            raw::pw_thread_loop_destroy(self.thread_loop);
        }
        log::info!("PipeWire virtual microphone stopped");
    }
}

unsafe extern "C" fn on_state_changed(
    data: *mut c_void,
    old: raw::pw_stream_state,
    state: raw::pw_stream_state,
    error: *const c_char,
) {
    if state == raw::PW_STREAM_STATE_ERROR && !data.is_null() {
        // SAFETY: PipeWire owns this nullable C string only during the callback.
        let failure = PipeWireStreamError {
            endpoint: PipeWireEndpoint::Microphone,
            previous_state: old,
            state,
            detail: (!error.is_null()).then(|| CStr::from_ptr(error).to_bytes().to_vec()),
        };
        log::warn!("PipeWire virtual microphone error: {failure}");
        let st = &*data.cast::<MicState>();
        (st.on_error)(failure.into());
    }
}

unsafe extern "C" fn on_process(data: *mut c_void) {
    let state = &mut *data.cast::<MicState>();
    let pw_buf = raw::pw_stream_dequeue_buffer(state.stream);
    if pw_buf.is_null() {
        return;
    }

    let spa_buf = (*pw_buf).buffer;
    if !spa_buf.is_null() && (*spa_buf).n_datas > 0 && !(*spa_buf).datas.is_null() {
        let d = &mut *(*spa_buf).datas;
        if !d.data.is_null() && !d.chunk.is_null() {
            let stride = std::mem::size_of::<i16>() as u32;
            let max_frames = (d.maxsize / stride) as usize;
            let requested = if (*pw_buf).requested > 0 {
                ((*pw_buf).requested as usize).min(max_frames)
            } else {
                MIC_MONO_SAMPLES.min(max_frames)
            };
            if requested > 0 {
                let dst_ptr = d.data.cast::<i16>();
                if dst_ptr.is_aligned() {
                    let dst = std::slice::from_raw_parts_mut(dst_ptr, requested);
                    state.jitter.lock().pop_frame(dst);
                    let chunk = &mut *d.chunk;
                    chunk.offset = 0;
                    chunk.stride = stride as i32;
                    chunk.size = (requested as u32) * stride;
                } else {
                    // Unaligned SPA buffer fallback: pop into preallocated aligned scratch
                    // and copy raw bytes without UB or RT allocation.
                    let n = requested.min(state.scratch.len());
                    let dst = &mut state.scratch[..n];
                    state.jitter.lock().pop_frame(dst);
                    std::ptr::copy_nonoverlapping(
                        dst.as_ptr().cast::<u8>(),
                        d.data.cast::<u8>(),
                        n * std::mem::size_of::<i16>(),
                    );
                    let chunk = &mut *d.chunk;
                    chunk.offset = 0;
                    chunk.stride = stride as i32;
                    chunk.size = (n as u32) * stride;
                }
            }
        }
    }
    raw::pw_stream_queue_buffer(state.stream, pw_buf);
}
