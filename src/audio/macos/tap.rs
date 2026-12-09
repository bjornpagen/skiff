//! macOS 14.2+ Core Audio Process Tap desktop audio capture -> 48 kHz stereo Opus.

use super::tap_ffi::{
    create_global_stereo_tap_excluding, create_tap_aggregate_device, read_tap_format, read_tap_uid,
    translate_self_pid, AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID,
    AudioDeviceStart, AudioDeviceStop, AudioHardwareDestroyAggregateDevice,
    AudioHardwareDestroyProcessTap, AudioObjectID, CFRelease, CoreAudioBufferList, OSStatus,
    NO_ERR,
};
use crate::audio::constants::{
    DESKTOP_BITRATE, DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_INTERLEAVED_SAMPLES,
    MAX_OPUS_PACKET,
};
use crate::audio::opus::OpusEncoder;
use crate::audio::AudioSource;
use crate::protocol::AudioPacket;
use std::ffi::c_void;
use std::sync::Arc;
use std::time::Instant;

struct TapState {
    encoder: OpusEncoder,
    pending: Vec<i16>,
    opus_out: Vec<u8>,
    started: Instant,
    on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
}

/// Active Core Audio Process Tap capturing global stereo desktop audio (excluding self).
pub struct ProcessTapCapture {
    tap_id: AudioObjectID,
    aggregate_id: AudioObjectID,
    io_proc_id: AudioDeviceIOProcID,
    _state: Box<TapState>,
}

// SAFETY: owned by the audio coordinator thread; IOProc is stopped & destroyed before drop.
unsafe impl Send for ProcessTapCapture {}

impl AudioSource for ProcessTapCapture {}

impl ProcessTapCapture {
    /// Creates a private stereo global process tap excluding this process, attaches it to
    /// a private aggregate device, and starts Core Audio IOProc delivery.
    pub fn start(on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>) -> Result<Self, String> {
        let encoder = OpusEncoder::new(DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_BITRATE)?;
        let self_obj = translate_self_pid()?;
        let tap_id = create_global_stereo_tap_excluding(self_obj)?;

        let tap_uid = match read_tap_uid(tap_id) {
            Ok(uid) => uid,
            Err(e) => {
                // SAFETY: `tap_id` was just created above.
                unsafe { AudioHardwareDestroyProcessTap(tap_id) };
                return Err(e);
            }
        };
        let _format = read_tap_format(tap_id).ok();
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
                return Err(e);
            }
        };

        let mut state = Box::new(TapState {
            encoder,
            pending: Vec::with_capacity(DESKTOP_INTERLEAVED_SAMPLES * 2),
            opus_out: vec![0u8; MAX_OPUS_PACKET],
            started: Instant::now(),
            on_packet,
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
            return Err(format!("AudioDeviceCreateIOProcID failed: {status}"));
        }

        // SAFETY: live aggregate device and IOProcID.
        let status = unsafe { AudioDeviceStart(aggregate_id, io_proc_id) };
        if status != NO_ERR {
            // SAFETY: clean up IOProc, aggregate device, and tap on failure.
            unsafe {
                AudioDeviceDestroyIOProcID(aggregate_id, io_proc_id);
                AudioHardwareDestroyAggregateDevice(aggregate_id);
                AudioHardwareDestroyProcessTap(tap_id);
            }
            return Err(format!("AudioDeviceStart failed: {status}"));
        }

        Ok(Self {
            tap_id,
            aggregate_id,
            io_proc_id,
            _state: state,
        })
    }
}

impl Drop for ProcessTapCapture {
    fn drop(&mut self) {
        // SAFETY: stop & destroy IOProc before destroying aggregate device, tap, and state.
        unsafe {
            AudioDeviceStop(self.aggregate_id, self.io_proc_id);
            AudioDeviceDestroyIOProcID(self.aggregate_id, self.io_proc_id);
            AudioHardwareDestroyAggregateDevice(self.aggregate_id);
            AudioHardwareDestroyProcessTap(self.tap_id);
        }
    }
}

/// Converts interleaved float32 samples (`[-1.0, 1.0]`) into `i16` PCM samples.
pub(crate) fn f32_to_i16_interleaved(src: &[f32], dst: &mut Vec<i16>) {
    dst.reserve(src.len());
    for &sample in src {
        let clamped = sample.clamp(-1.0, 1.0);
        dst.push((clamped * f32::from(i16::MAX)).round() as i16);
    }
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
    let list = &*in_input_data;
    if list.m_number_buffers == 0 {
        return NO_ERR;
    }
    let buf = &list.m_buffers[0];
    if buf.m_data.is_null() || buf.m_data_byte_size < 4 {
        return NO_ERR;
    }
    let count = (buf.m_data_byte_size as usize) / std::mem::size_of::<f32>();
    let samples = std::slice::from_raw_parts(buf.m_data.cast::<f32>(), count);
    f32_to_i16_interleaved(samples, &mut state.pending);

    while state.pending.len() >= DESKTOP_INTERLEAVED_SAMPLES {
        let frame = &state.pending[..DESKTOP_INTERLEAVED_SAMPLES];
        if !frame.iter().all(|&s| s == 0) {
            if let Ok(n) = state.encoder.encode_i16(frame, &mut state.opus_out) {
                if n > 0 {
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
            }
        }
        state.pending.drain(..DESKTOP_INTERLEAVED_SAMPLES);
    }
    NO_ERR
}
