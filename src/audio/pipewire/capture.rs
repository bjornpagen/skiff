//! PipeWire desktop audio capture (`stream.capture.sink = true`) -> 48 kHz stereo Opus.
//!
//! The RT `on_process` callback only copies validated, 4-byte stereo-aligned PCM samples into
//! a preallocated lock-free SPSC ring buffer (zero heap allocations, locks, Opus encoding, or
//! logging on the RT thread). A dedicated worker thread drains fixed 10 ms frames, encodes
//! Opus continuously with monotonic sample-counted timestamps, and delivers packets.

use super::ffi::{raw, RawAudioPod, PW_ID_ANY};
use crate::audio::constants::{
    channel_count, DESKTOP_BITRATE, DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES,
    DESKTOP_INTERLEAVED_SAMPLES, MAX_OPUS_PACKET, SAMPLE_RATE,
};
use crate::audio::opus::OpusEncoder;
use crate::audio::spsc::{spsc_ring, SpscConsumer, SpscProducer};
use crate::audio::{AudioError, AudioSource, OnError, PipeWireEndpoint, PipeWireStreamError};
use crate::protocol::AudioPacket;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Arc;
use std::thread::JoinHandle;

/// Power-of-two interleaved `i16` ring capacity (~682 ms at 48 kHz stereo).
const RING_CAPACITY: usize = 65_536;

struct CaptureState {
    stream: *mut raw::pw_stream,
    producer: SpscProducer<i16>,
    on_error: OnError,
}

// SAFETY: `CaptureState` is accessed exclusively on the PipeWire thread loop once connected,
// and dropped only after `pw_thread_loop_stop` joins that thread.
unsafe impl Send for CaptureState {}

/// Live PipeWire desktop sink-monitor capture stream.
pub(crate) struct PipeWireCapture {
    thread_loop: *mut raw::pw_thread_loop,
    stream: *mut raw::pw_stream,
    _events: Box<raw::pw_stream_events>,
    state: Option<Box<CaptureState>>,
    worker: Option<JoinHandle<()>>,
}

// SAFETY: owned by the audio coordinator thread; PipeWire objects and encoder worker are
// stopped and joined strictly in order on drop.
unsafe impl Send for PipeWireCapture {}

impl AudioSource for PipeWireCapture {}

impl PipeWireCapture {
    pub(crate) fn start(
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: OnError,
    ) -> Result<Self, AudioError> {
        let encoder =
            OpusEncoder::new_typed(DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_BITRATE)?;
        let (producer, consumer) = spsc_ring::<i16>(RING_CAPACITY);
        let mut state = Box::new(CaptureState {
            stream: std::ptr::null_mut(),
            producer,
            on_error: on_error.clone(),
        });

        // SAFETY: PipeWire C API calls with checked non-null return pointers.
        unsafe {
            let thread_loop = raw::pw_thread_loop_new(c"skiff-audio".as_ptr(), std::ptr::null());
            if thread_loop.is_null() {
                return Err(AudioError::PipeWireLoop);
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
                c"skiff-desktop-audio".as_ptr(),
                c"node.latency".as_ptr(),
                c"480/48000".as_ptr(),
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
                c"skiff desktop audio".as_ptr(),
                props,
                &*events,
                (&mut *state as *mut CaptureState).cast(),
            );
            if stream.is_null() {
                raw::pw_thread_loop_destroy(thread_loop);
                return Err(AudioError::PipeWireStream);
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
                return Err(AudioError::PipeWireConnect(rc));
            }

            let worker = match std::thread::Builder::new()
                .name("audio-encode".into())
                .spawn(move || encode_loop(consumer, encoder, on_packet))
            {
                Ok(h) => h,
                Err(e) => {
                    raw::pw_stream_destroy(stream);
                    raw::pw_thread_loop_destroy(thread_loop);
                    return Err(AudioError::Spawn {
                        name: "audio-encode",
                        source: e,
                    });
                }
            };

            let rc = raw::pw_thread_loop_start(thread_loop);
            if rc < 0 {
                raw::pw_stream_destroy(stream);
                raw::pw_thread_loop_destroy(thread_loop);
                drop(state);
                let _ = worker.join();
                return Err(AudioError::PipeWireStart(rc));
            }

            log::info!("PipeWire desktop audio capture started");
            Ok(Self {
                thread_loop,
                stream,
                _events: events,
                state: Some(state),
                worker: Some(worker),
            })
        }
    }
}

impl Drop for PipeWireCapture {
    fn drop(&mut self) {
        // SAFETY: stop thread loop before destroying stream, loop, and state so RT callbacks
        // can never access `state` after this point.
        unsafe {
            raw::pw_thread_loop_stop(self.thread_loop);
            raw::pw_stream_destroy(self.stream);
            raw::pw_thread_loop_destroy(self.thread_loop);
        }
        // Drop producer half first so the encode worker wakes and exits cleanly.
        self.state.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        log::info!("PipeWire desktop audio capture stopped");
    }
}

fn encode_loop(
    mut consumer: SpscConsumer<i16>,
    mut encoder: OpusEncoder,
    on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
) {
    consumer.bind_current_thread();
    let mut frame = [0i16; DESKTOP_INTERLEAVED_SAMPLES];
    let mut opus_out = vec![0u8; MAX_OPUS_PACKET];
    let mut sample_frames_emitted: u64 = 0;

    while consumer.pop_exact_blocking(&mut frame) {
        let dropped = consumer.take_dropped();
        if dropped > 0 {
            log::warn!("PipeWire desktop audio ring overflow: dropped {dropped} samples");
        }
        // Always encode continuously (including quiet/silent passages) so Opus MDCT
        // overlap-add state never freezes or clicks on sound onset.
        match encoder.encode_i16_typed(&frame, &mut opus_out) {
            Ok(n) if n > 0 => {
                let pts_us = sample_frames_emitted * 1_000_000 / u64::from(SAMPLE_RATE);
                sample_frames_emitted += u64::from(DESKTOP_FRAME_SAMPLES.as_u32());
                if let Ok(pkt) = AudioPacket::new(
                    pts_us,
                    DESKTOP_FRAME_SAMPLES,
                    DESKTOP_CHANNELS,
                    opus_out[..n].to_vec(),
                ) {
                    on_packet(pkt);
                }
            }
            Ok(_) => {
                sample_frames_emitted += u64::from(DESKTOP_FRAME_SAMPLES.as_u32());
            }
            Err(e) => {
                sample_frames_emitted += u64::from(DESKTOP_FRAME_SAMPLES.as_u32());
                log::warn!("PipeWire desktop opus encode failed: {e}");
            }
        }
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
            endpoint: PipeWireEndpoint::Desktop,
            previous_state: old,
            state,
            detail: (!error.is_null()).then(|| CStr::from_ptr(error).to_bytes().to_vec()),
        };
        log::warn!("PipeWire desktop capture error: {failure}");
        let st = &*data.cast::<CaptureState>();
        (st.on_error)(failure.into());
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
            let maxsize = d.maxsize as usize;
            if let Some(end) = offset.checked_add(size) {
                // Enforce 4-byte stereo i16 frame alignment so a truncated buffer can never
                // desynchronize or swap left/right channels.
                let aligned_size = size & !3;
                if end <= maxsize && aligned_size >= 4 {
                    let bytes =
                        std::slice::from_raw_parts(d.data.cast::<u8>().add(offset), aligned_size);
                    let mut tmp = [0i16; 256];
                    let mut count = 0;
                    for &pair in bytes.as_chunks::<2>().0 {
                        tmp[count] = i16::from_ne_bytes(pair);
                        count += 1;
                        if count == tmp.len() {
                            state.producer.push_slice(&tmp);
                            count = 0;
                        }
                    }
                    if count > 0 {
                        state.producer.push_slice(&tmp[..count]);
                    }
                }
            }
        }
    }
    raw::pw_stream_queue_buffer(state.stream, pw_buf);
}
