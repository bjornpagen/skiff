//! macOS 14.2+ Core Audio Process Tap desktop audio capture -> 48 kHz stereo Opus.
//!
//! Reads and honors the tap's actual `AudioStreamBasicDescription` (handling non-48 kHz
//! sample rates via AudioToolbox resampling and non-interleaved planar buffers), decouples
//! the RT `tap_io_proc` via a preallocated lock-free SPSC ring buffer into an encode thread,
//! and emits continuous Opus packets with monotonic sample-counted timestamps.

use super::audiotoolbox::StereoPcmResampler;
use super::audiotoolbox_ffi::{
    K_AUDIO_FORMAT_LINEAR_PCM, K_LINEAR_PCM_FLAG_FLOAT, K_LINEAR_PCM_FLAG_NON_INTERLEAVED,
};
use super::tap_ffi::{
    create_global_stereo_tap_excluding, create_tap_aggregate_device, read_tap_format, read_tap_uid,
    translate_self_pid, AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID,
    AudioDeviceStart, AudioDeviceStop, AudioHardwareDestroyAggregateDevice,
    AudioHardwareDestroyProcessTap, AudioObjectID, CFRelease, CoreAudioBuffer, CoreAudioBufferList,
    OSStatus, NO_ERR,
};
use super::CoreAudioError;
use crate::audio::constants::{
    DESKTOP_BITRATE, DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_INTERLEAVED_SAMPLES,
    MAX_OPUS_PACKET, SAMPLE_RATE,
};
use crate::audio::opus::OpusEncoder;
use crate::audio::spsc::{spsc_ring, SpscConsumer, SpscProducer};
use crate::audio::{AudioError, AudioSource, OnError};
use crate::protocol::AudioPacket;
use std::ffi::c_void;
use std::sync::Arc;
use std::thread::JoinHandle;

/// Power-of-two interleaved stereo `f32` ring capacity (~682 ms at 48 kHz, ~341 ms at 96 kHz).
const RING_CAPACITY: usize = 65_536;

struct TapState {
    producer: SpscProducer<f32>,
    tap_channels: u32,
}

/// Active Core Audio Process Tap capturing global stereo desktop audio (excluding self).
pub struct ProcessTapCapture {
    tap_id: AudioObjectID,
    aggregate_id: AudioObjectID,
    io_proc_id: AudioDeviceIOProcID,
    state: Option<Box<TapState>>,
    worker: Option<JoinHandle<()>>,
}

// SAFETY: owned by the audio coordinator thread; IOProc is stopped & destroyed and encode
// worker is joined strictly in order on drop.
unsafe impl Send for ProcessTapCapture {}

impl AudioSource for ProcessTapCapture {}

impl ProcessTapCapture {
    /// Creates a private stereo global process tap excluding this process, attaches it to
    /// a private aggregate device, and starts Core Audio IOProc delivery.
    pub fn start(
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self, String> {
        Self::start_typed(on_packet, crate::audio::text_callback(on_error))
            .map_err(|e| e.to_string())
    }

    /// Starts the device and retains the underlying platform error.
    pub fn start_typed(
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: OnError,
    ) -> Result<Self, AudioError> {
        let encoder =
            OpusEncoder::new_typed(DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_BITRATE)?;
        let self_obj = translate_self_pid()?;
        let tap_id = create_global_stereo_tap_excluding(self_obj)?;

        let tap_uid = match read_tap_uid(tap_id) {
            Ok(uid) => uid,
            Err(e) => {
                // SAFETY: `tap_id` was just created above.
                unsafe { AudioHardwareDestroyProcessTap(tap_id) };
                return Err(e.into());
            }
        };

        let format = match read_tap_format(tap_id) {
            Ok(fmt) => fmt,
            Err(e) => {
                // SAFETY: clean up CFString and tap on failure.
                unsafe {
                    CFRelease(tap_uid);
                    AudioHardwareDestroyProcessTap(tap_id);
                }
                return Err(e.into());
            }
        };
        if format.m_format_id != K_AUDIO_FORMAT_LINEAR_PCM
            || (format.m_format_flags & K_LINEAR_PCM_FLAG_FLOAT) == 0
            || format.m_bits_per_channel != 32
        {
            unsafe {
                CFRelease(tap_uid);
                AudioHardwareDestroyProcessTap(tap_id);
            }
            return Err(CoreAudioError::TapFormat {
                id: format.m_format_id,
                flags: format.m_format_flags,
                bits: format.m_bits_per_channel,
            }
            .into());
        }
        let tap_rate = format.m_sample_rate;
        let tap_channels = format.m_channels_per_frame.max(1);
        let is_planar = (format.m_format_flags & K_LINEAR_PCM_FLAG_NON_INTERLEAVED) != 0;

        let resampler = if (tap_rate - f64::from(SAMPLE_RATE)).abs() > 0.5 {
            match StereoPcmResampler::new(tap_rate) {
                Ok(r) => Some(r),
                Err(e) => {
                    unsafe {
                        CFRelease(tap_uid);
                        AudioHardwareDestroyProcessTap(tap_id);
                    }
                    return Err(e.into());
                }
            }
        } else {
            None
        };

        let aggregate_id = match create_tap_aggregate_device(tap_uid) {
            Ok(id) => {
                // SAFETY: `tap_uid` was retained by CoreAudio on read.
                unsafe { CFRelease(tap_uid) };
                id
            }
            Err(e) => {
                // SAFETY: clean up CFString and tap on failure.
                unsafe {
                    CFRelease(tap_uid);
                    AudioHardwareDestroyProcessTap(tap_id);
                }
                return Err(e.into());
            }
        };

        let (producer, consumer) = spsc_ring::<f32>(RING_CAPACITY);
        let mut state = Box::new(TapState {
            producer,
            tap_channels,
        });

        let mut io_proc_id: AudioDeviceIOProcID = std::ptr::null_mut();
        // SAFETY: live aggregate device and heap-pinned `TapState`.
        let status = unsafe {
            AudioDeviceCreateIOProcID(
                aggregate_id,
                tap_io_proc,
                (&mut *state as *mut TapState).cast(),
                &mut io_proc_id,
            )
        };
        if status != NO_ERR || io_proc_id.is_null() {
            // SAFETY: clean up aggregate device and tap on failure.
            unsafe {
                AudioHardwareDestroyAggregateDevice(aggregate_id);
                AudioHardwareDestroyProcessTap(tap_id);
            }
            return Err(CoreAudioError::CreateIoProc(status).into());
        }

        let worker = match std::thread::Builder::new()
            .name("macos-audio-encode".into())
            .spawn(move || encode_loop(consumer, resampler, encoder, on_packet, on_error))
        {
            Ok(h) => h,
            Err(e) => {
                unsafe {
                    AudioDeviceDestroyIOProcID(aggregate_id, io_proc_id);
                    AudioHardwareDestroyAggregateDevice(aggregate_id);
                    AudioHardwareDestroyProcessTap(tap_id);
                }
                return Err(AudioError::Spawn {
                    name: "macos-audio-encode",
                    source: e,
                });
            }
        };

        // SAFETY: live aggregate device and IOProcID.
        let status = unsafe { AudioDeviceStart(aggregate_id, io_proc_id) };
        if status != NO_ERR {
            // SAFETY: clean up IOProc, aggregate device, and tap on failure.
            unsafe {
                AudioDeviceDestroyIOProcID(aggregate_id, io_proc_id);
                AudioHardwareDestroyAggregateDevice(aggregate_id);
                AudioHardwareDestroyProcessTap(tap_id);
            }
            drop(state);
            let _ = worker.join();
            return Err(CoreAudioError::Start(status).into());
        }

        log::info!(
            "macOS CoreAudio process tap started ({tap_rate} Hz, {tap_channels} ch, planar={is_planar})"
        );
        Ok(Self {
            tap_id,
            aggregate_id,
            io_proc_id,
            state: Some(state),
            worker: Some(worker),
        })
    }
}

impl Drop for ProcessTapCapture {
    fn drop(&mut self) {
        // SAFETY: stop & destroy IOProc before destroying aggregate device, tap, and state so
        // the RT callback can never access `state` after this point.
        unsafe {
            AudioDeviceStop(self.aggregate_id, self.io_proc_id);
            AudioDeviceDestroyIOProcID(self.aggregate_id, self.io_proc_id);
            AudioHardwareDestroyAggregateDevice(self.aggregate_id);
            AudioHardwareDestroyProcessTap(self.tap_id);
        }
        // Drop producer half first so the encode thread wakes and exits cleanly.
        self.state.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Converts interleaved float32 samples (`[-1.0, 1.0]`) into `i16` PCM samples.
#[cfg(test)]
pub(crate) fn f32_to_i16_interleaved(src: &[f32], dst: &mut Vec<i16>) {
    dst.reserve(src.len());
    for &sample in src {
        let clamped = sample.clamp(-1.0, 1.0);
        dst.push((clamped * f32::from(i16::MAX)).round() as i16);
    }
}

/// Converts a slice of interleaved float32 samples directly into a preallocated `i16` slice.
fn f32_to_i16_into(src: &[f32], dst: &mut [i16]) {
    for (&sample, out) in src.iter().zip(dst.iter_mut()) {
        let clamped = sample.clamp(-1.0, 1.0);
        *out = (clamped * f32::from(i16::MAX)).round() as i16;
    }
}

/// Interleaves planar left/right float32 slices into stereo pairs and pushes into `producer`.
pub(crate) fn push_planar_stereo(left: &[f32], right: &[f32], producer: &mut SpscProducer<f32>) {
    let frames = left.len().min(right.len());
    let mut tmp = [0.0f32; 256];
    let mut n = 0;
    for i in 0..frames {
        tmp[n] = left[i];
        tmp[n + 1] = right[i];
        n += 2;
        if n == tmp.len() {
            producer.push_slice(&tmp);
            n = 0;
        }
    }
    if n > 0 {
        producer.push_slice(&tmp[..n]);
    }
}

fn encode_loop(
    mut consumer: SpscConsumer<f32>,
    mut resampler: Option<StereoPcmResampler>,
    mut encoder: OpusEncoder,
    on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
    on_error: OnError,
) {
    consumer.bind_current_thread();
    let mut f32_frame = [0.0f32; DESKTOP_INTERLEAVED_SAMPLES];
    let mut i16_frame = [0i16; DESKTOP_INTERLEAVED_SAMPLES];
    let mut opus_out = vec![0u8; MAX_OPUS_PACKET];
    let mut sample_frames_emitted: u64 = 0;

    loop {
        let got_frame = if let Some(rs) = resampler.as_mut() {
            match rs.pull_frame(&mut consumer, &mut i16_frame) {
                Ok(ok) => ok,
                Err(e) => {
                    log::warn!("macOS desktop audio resampler failed: {e}");
                    on_error(e);
                    return;
                }
            }
        } else if consumer.pop_exact_blocking(&mut f32_frame) {
            f32_to_i16_into(&f32_frame, &mut i16_frame);
            true
        } else {
            false
        };
        if !got_frame {
            return;
        }

        let dropped = consumer.take_dropped();
        if dropped > 0 {
            log::warn!("macOS desktop audio ring overflow: dropped {dropped} samples");
        }

        // Always encode continuously (including silent passages) so Opus MDCT overlap-add
        // state never freezes or clicks on sound onset.
        match encoder.encode_i16_typed(&i16_frame, &mut opus_out) {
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
                log::warn!("macOS desktop opus encode failed: {e}");
                on_error(e.into());
                return;
            }
        }
    }
}

/// Safely reads `f32` samples from a CoreAudio buffer into a stack staging chunk even if the
/// buffer pointer is not 4-byte aligned.
unsafe fn read_f32_at(base: *const u8, index: usize) -> f32 {
    let mut bytes = [0u8; 4];
    std::ptr::copy_nonoverlapping(base.add(index * 4), bytes.as_mut_ptr(), 4);
    f32::from_ne_bytes(bytes)
}

unsafe extern "C" fn tap_io_proc(
    _in_device: AudioObjectID,
    _in_now: *const c_void,
    in_input_data: *const CoreAudioBufferList,
    _in_input_time: *const c_void,
    _out_output_data: *mut CoreAudioBufferList,
    _in_output_time: *const c_void,
    in_client_data: *mut c_void,
) -> OSStatus {
    if in_input_data.is_null() || in_client_data.is_null() {
        return NO_ERR;
    }
    let state = &mut *in_client_data.cast::<TapState>();
    let n_bufs = (*in_input_data).m_number_buffers as usize;
    if n_bufs == 0 {
        return NO_ERR;
    }
    // SAFETY: `CoreAudioBufferList.m_buffers` is a C flexible array of length `n_bufs`.
    let bufs_ptr = std::ptr::addr_of!((*in_input_data).m_buffers).cast::<CoreAudioBuffer>();
    let bufs = std::slice::from_raw_parts(bufs_ptr, n_bufs);

    if bufs.len() >= 2 {
        // Non-interleaved planar stereo: buffer 0 = Left, buffer 1 = Right.
        let b0 = &bufs[0];
        let b1 = &bufs[1];
        if b0.m_data.is_null() || b1.m_data.is_null() {
            return NO_ERR;
        }
        let frames = ((b0.m_data_byte_size as usize) / 4).min((b1.m_data_byte_size as usize) / 4);
        if frames == 0 {
            return NO_ERR;
        }
        let p0 = b0.m_data.cast::<f32>();
        let p1 = b1.m_data.cast::<f32>();
        if p0.is_aligned() && p1.is_aligned() {
            let left = std::slice::from_raw_parts(p0, frames);
            let right = std::slice::from_raw_parts(p1, frames);
            push_planar_stereo(left, right, &mut state.producer);
        } else {
            let mut tmp = [0.0f32; 256];
            let mut n = 0;
            for i in 0..frames {
                tmp[n] = read_f32_at(b0.m_data.cast(), i);
                tmp[n + 1] = read_f32_at(b1.m_data.cast(), i);
                n += 2;
                if n == tmp.len() {
                    state.producer.push_slice(&tmp);
                    n = 0;
                }
            }
            if n > 0 {
                state.producer.push_slice(&tmp[..n]);
            }
        }
        return NO_ERR;
    }

    // Single interleaved buffer (mono, stereo, or multi-channel).
    let buf = &bufs[0];
    if buf.m_data.is_null() || buf.m_data_byte_size < 4 {
        return NO_ERR;
    }
    let ch = if buf.m_number_channels > 0 {
        buf.m_number_channels as usize
    } else {
        state.tap_channels as usize
    };
    let total_floats = (buf.m_data_byte_size as usize) / std::mem::size_of::<f32>();
    let frames = total_floats / ch;
    if frames == 0 {
        return NO_ERR;
    }

    let ptr = buf.m_data.cast::<f32>();
    if ch == 2 && ptr.is_aligned() {
        let samples = std::slice::from_raw_parts(ptr, frames * 2);
        state.producer.push_slice(samples);
    } else if ch == 1 {
        let mut tmp = [0.0f32; 256];
        let mut n = 0;
        for i in 0..frames {
            let s = if ptr.is_aligned() {
                *ptr.add(i)
            } else {
                read_f32_at(buf.m_data.cast(), i)
            };
            tmp[n] = s;
            tmp[n + 1] = s;
            n += 2;
            if n == tmp.len() {
                state.producer.push_slice(&tmp);
                n = 0;
            }
        }
        if n > 0 {
            state.producer.push_slice(&tmp[..n]);
        }
    } else {
        let mut tmp = [0.0f32; 256];
        let mut n = 0;
        for i in 0..frames {
            let base = i * ch;
            let (l, r) = if ptr.is_aligned() {
                (*ptr.add(base), *ptr.add(base + 1))
            } else {
                (
                    read_f32_at(buf.m_data.cast(), base),
                    read_f32_at(buf.m_data.cast(), base + 1),
                )
            };
            tmp[n] = l;
            tmp[n + 1] = r;
            n += 2;
            if n == tmp.len() {
                state.producer.push_slice(&tmp);
                n = 0;
            }
        }
        if n > 0 {
            state.producer.push_slice(&tmp[..n]);
        }
    }
    NO_ERR
}
