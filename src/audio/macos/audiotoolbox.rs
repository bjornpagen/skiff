//! Native macOS `AudioToolbox.framework` `kAudioFormatOpus` encoder, decoder, and
//! sample-rate converter (`PcmResampler`).

use super::audiotoolbox_ffi::{
    opus_asbd, opus_packet_samples_48k, pcm_f32_interleaved_asbd, pcm_i16_asbd, AudioBuffer,
    AudioBufferList, AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterNew,
    AudioConverterPrimeInfo, AudioConverterRef, AudioConverterSetProperty,
    AudioStreamPacketDescription, OSStatus, K_AUDIO_CODEC_BIT_RATE_CONTROL_MODE_VBR_CONSTRAINED,
    K_AUDIO_CODEC_DELAY_MODE_MINIMUM, K_AUDIO_CODEC_PROPERTY_BIT_RATE_CONTROL_MODE,
    K_AUDIO_CODEC_PROPERTY_DELAY_MODE, K_AUDIO_CONVERTER_ENCODE_BIT_RATE,
    K_AUDIO_CONVERTER_PRIME_INFO, K_AUDIO_CONVERTER_PRIME_METHOD, K_CONVERTER_PRIME_METHOD_NONE,
    NO_ERR, NO_MORE_DATA,
};
use crate::audio::constants::{channel_count, DESKTOP_CHANNELS};
use crate::audio::spsc::SpscConsumer;
use crate::protocol::{AudioChannels, AudioSamples};
use std::ffi::c_void;

/// Native macOS AudioToolbox Opus encoder (`PCM i16 -> kAudioFormatOpus`).
pub(crate) struct AtOpusEncoder {
    converter: AudioConverterRef,
    channels: u32,
    frame_samples: u32,
}

// SAFETY: owned and accessed exclusively by one thread at a time.
unsafe impl Send for AtOpusEncoder {}

impl Drop for AtOpusEncoder {
    fn drop(&mut self) {
        // SAFETY: created by `AudioConverterNew`, disposed exactly once.
        unsafe { AudioConverterDispose(self.converter) };
    }
}

impl AtOpusEncoder {
    pub(crate) fn new(
        channels: AudioChannels,
        frame_samples: AudioSamples,
        bitrate: u32,
    ) -> Result<Self, String> {
        let src = pcm_i16_asbd(channels);
        let dst = opus_asbd(channels, frame_samples.as_u32());
        let mut converter: AudioConverterRef = std::ptr::null_mut();
        // SAFETY: valid ASBD pointers and output converter slot.
        let status = unsafe { AudioConverterNew(&src, &dst, &mut converter) };
        if status != NO_ERR || converter.is_null() {
            return Err(format!("AudioConverterNew(Opus enc) failed: {status}"));
        }
        let br = bitrate;
        let delay_min = K_AUDIO_CODEC_DELAY_MODE_MINIMUM;
        let vbr_constrained = K_AUDIO_CODEC_BIT_RATE_CONTROL_MODE_VBR_CONSTRAINED;
        // SAFETY: best-effort encoder tuning properties on live converter.
        unsafe {
            let _ = AudioConverterSetProperty(
                converter,
                K_AUDIO_CONVERTER_ENCODE_BIT_RATE,
                std::mem::size_of::<u32>() as u32,
                (&br as *const u32).cast(),
            );
            let _ = AudioConverterSetProperty(
                converter,
                K_AUDIO_CODEC_PROPERTY_DELAY_MODE,
                std::mem::size_of::<u32>() as u32,
                (&delay_min as *const u32).cast(),
            );
            let _ = AudioConverterSetProperty(
                converter,
                K_AUDIO_CODEC_PROPERTY_BIT_RATE_CONTROL_MODE,
                std::mem::size_of::<u32>() as u32,
                (&vbr_constrained as *const u32).cast(),
            );
        }
        Ok(Self {
            converter,
            channels: channel_count(channels) as u32,
            frame_samples: frame_samples.as_u32(),
        })
    }

    pub(crate) fn encode_i16(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<usize, String> {
        struct Feed<'a> {
            pcm: &'a [i16],
            channels: u32,
            frames: u32,
            consumed: bool,
        }

        unsafe extern "C" fn supply_pcm(
            _conv: AudioConverterRef,
            io_packets: *mut u32,
            io_data: *mut AudioBufferList,
            _out_desc: *mut *mut AudioStreamPacketDescription,
            user_data: *mut c_void,
        ) -> OSStatus {
            let feed = &mut *user_data.cast::<Feed<'_>>();
            if feed.consumed {
                *io_packets = 0;
                return NO_MORE_DATA;
            }
            feed.consumed = true;
            *io_packets = feed.frames;
            (*io_data).m_number_buffers = 1;
            (*io_data).m_buffers[0] = AudioBuffer {
                m_number_channels: feed.channels,
                m_data_byte_size: std::mem::size_of_val(feed.pcm) as u32,
                m_data: feed.pcm.as_ptr() as *mut c_void,
            };
            NO_ERR
        }

        let mut feed = Feed {
            pcm,
            channels: self.channels,
            frames: self.frame_samples,
            consumed: false,
        };
        let mut out_packets: u32 = 1;
        let mut out_list = AudioBufferList {
            m_number_buffers: 1,
            m_buffers: [AudioBuffer {
                m_number_channels: self.channels,
                m_data_byte_size: out.len().min(u32::MAX as usize) as u32,
                m_data: out.as_mut_ptr().cast(),
            }],
        };
        let mut out_desc = AudioStreamPacketDescription::default();

        // SAFETY: live converter, valid input callback, writable output buffer + packet desc.
        let status = unsafe {
            AudioConverterFillComplexBuffer(
                self.converter,
                supply_pcm,
                (&mut feed as *mut Feed<'_>).cast(),
                &mut out_packets,
                &mut out_list,
                &mut out_desc,
            )
        };
        if status != NO_ERR && status != NO_MORE_DATA {
            return Err(format!(
                "AudioConverterFillComplexBuffer(Opus enc) failed: {status}"
            ));
        }
        if out_packets == 0 {
            return Ok(0);
        }
        Ok(out_desc.m_data_byte_size as usize)
    }
}

/// Native macOS AudioToolbox Opus decoder (`kAudioFormatOpus -> PCM i16`).
pub(crate) struct AtOpusDecoder {
    channels: AudioChannels,
    converter: Option<(u32, AudioConverterRef)>,
}

// SAFETY: owned and accessed exclusively by one thread at a time.
unsafe impl Send for AtOpusDecoder {}

impl Drop for AtOpusDecoder {
    fn drop(&mut self) {
        if let Some((_, conv)) = self.converter.take() {
            // SAFETY: created by `AudioConverterNew`, disposed once.
            unsafe { AudioConverterDispose(conv) };
        }
    }
}

impl AtOpusDecoder {
    pub(crate) fn new(channels: AudioChannels) -> Result<Self, String> {
        let mut dec = Self {
            channels,
            converter: None,
        };
        dec.ensure_converter(960)?;
        Ok(dec)
    }

    fn ensure_converter(&mut self, frames_per_packet: u32) -> Result<AudioConverterRef, String> {
        if let Some((fpp, conv)) = self.converter {
            if fpp == frames_per_packet {
                return Ok(conv);
            }
        }
        let src = opus_asbd(self.channels, frames_per_packet);
        let dst = pcm_i16_asbd(self.channels);
        let mut conv: AudioConverterRef = std::ptr::null_mut();
        // SAFETY: valid ASBD pointers and output converter slot.
        // Construct the new converter BEFORE disposing any previous one so a failure keeps
        // the live converter intact.
        let status = unsafe { AudioConverterNew(&src, &dst, &mut conv) };
        if status != NO_ERR || conv.is_null() {
            return Err(format!("AudioConverterNew(Opus dec) failed: {status}"));
        }
        let prime_none = K_CONVERTER_PRIME_METHOD_NONE;
        let zero_prime = AudioConverterPrimeInfo {
            leading_frames: 0,
            trailing_frames: 0,
        };
        // SAFETY: disable priming trim so realtime packet 0 emits full frame count.
        unsafe {
            let _ = AudioConverterSetProperty(
                conv,
                K_AUDIO_CONVERTER_PRIME_METHOD,
                std::mem::size_of::<u32>() as u32,
                (&prime_none as *const u32).cast(),
            );
            let _ = AudioConverterSetProperty(
                conv,
                K_AUDIO_CONVERTER_PRIME_INFO,
                std::mem::size_of::<AudioConverterPrimeInfo>() as u32,
                (&zero_prime as *const AudioConverterPrimeInfo).cast(),
            );
        }
        if let Some((_, old)) = self.converter.replace((frames_per_packet, conv)) {
            // SAFETY: disposing superseded converter after replacement succeeded.
            unsafe { AudioConverterDispose(old) };
        }
        Ok(conv)
    }

    pub(crate) fn decode_i16(&mut self, packet: &[u8], out: &mut [i16]) -> Result<usize, String> {
        let pkt_samples =
            opus_packet_samples_48k(packet).ok_or_else(|| "invalid opus TOC header".to_string())?;
        let ch = channel_count(self.channels) as u32;
        let max_frames = (out.len() / ch as usize).min(u32::MAX as usize) as u32;
        // Validate output buffer capacity BEFORE touching `ensure_converter` so malformed or
        // oversized packets can never tear down the live converter.
        if max_frames < pkt_samples {
            return Err(format!(
                "opus decode buffer holds {max_frames} frames, packet needs {pkt_samples}"
            ));
        }
        let conv = self.ensure_converter(pkt_samples)?;

        struct Feed<'a> {
            packet: &'a [u8],
            channels: u32,
            desc: AudioStreamPacketDescription,
            consumed: bool,
        }

        unsafe extern "C" fn supply_opus(
            _conv: AudioConverterRef,
            io_packets: *mut u32,
            io_data: *mut AudioBufferList,
            out_desc: *mut *mut AudioStreamPacketDescription,
            user_data: *mut c_void,
        ) -> OSStatus {
            let feed = &mut *user_data.cast::<Feed<'_>>();
            if feed.consumed {
                *io_packets = 0;
                return NO_MORE_DATA;
            }
            feed.consumed = true;
            *io_packets = 1;
            (*io_data).m_number_buffers = 1;
            (*io_data).m_buffers[0] = AudioBuffer {
                m_number_channels: feed.channels,
                m_data_byte_size: feed.packet.len() as u32,
                m_data: feed.packet.as_ptr() as *mut c_void,
            };
            if !out_desc.is_null() {
                *out_desc = &mut feed.desc;
            }
            NO_ERR
        }

        let mut feed = Feed {
            packet,
            channels: ch,
            desc: AudioStreamPacketDescription {
                m_start_offset: 0,
                m_variable_frames_in_packet: 0,
                m_data_byte_size: packet.len() as u32,
            },
            consumed: false,
        };
        let mut out_frames = pkt_samples;
        let mut out_list = AudioBufferList {
            m_number_buffers: 1,
            m_buffers: [AudioBuffer {
                m_number_channels: ch,
                m_data_byte_size: (pkt_samples as usize * ch as usize * 2) as u32,
                m_data: out.as_mut_ptr().cast(),
            }],
        };

        // SAFETY: live converter, valid input callback, writable output PCM slice.
        let status = unsafe {
            AudioConverterFillComplexBuffer(
                conv,
                supply_opus,
                (&mut feed as *mut Feed<'_>).cast(),
                &mut out_frames,
                &mut out_list,
                std::ptr::null_mut(),
            )
        };
        if status != NO_ERR && status != NO_MORE_DATA {
            return Err(format!(
                "AudioConverterFillComplexBuffer(Opus dec) failed: {status}"
            ));
        }
        Ok(out_frames as usize)
    }
}

/// Native AudioToolbox sample-rate converter resampling interleaved stereo `f32` at an
/// arbitrary Core Audio tap rate (e.g. 44.1 kHz, 96 kHz) into 48 kHz interleaved stereo `i16`.
pub(crate) struct StereoPcmResampler {
    converter: AudioConverterRef,
    scratch: Vec<f32>,
}

// SAFETY: owned exclusively by the desktop audio encode worker thread.
unsafe impl Send for StereoPcmResampler {}

impl Drop for StereoPcmResampler {
    fn drop(&mut self) {
        // SAFETY: created by `AudioConverterNew`, disposed exactly once.
        unsafe { AudioConverterDispose(self.converter) };
    }
}

impl StereoPcmResampler {
    pub(crate) fn new(src_sample_rate: f64) -> Result<Self, String> {
        if !src_sample_rate.is_finite() || src_sample_rate <= 0.0 {
            return Err(format!("invalid tap sample rate: {src_sample_rate}"));
        }
        let src = pcm_f32_interleaved_asbd(src_sample_rate, 2);
        let dst = pcm_i16_asbd(DESKTOP_CHANNELS);
        let mut converter: AudioConverterRef = std::ptr::null_mut();
        // SAFETY: valid ASBD pointers and output converter slot.
        let status = unsafe { AudioConverterNew(&src, &dst, &mut converter) };
        if status != NO_ERR || converter.is_null() {
            return Err(format!(
                "AudioConverterNew(resample {src_sample_rate}Hz -> 48000Hz) failed: {status}"
            ));
        }
        Ok(Self {
            converter,
            scratch: vec![0.0f32; 4096],
        })
    }

    /// Pulls interleaved stereo `f32` samples from `consumer` and fills `dst` (`frames * 2`
    /// interleaved `i16` samples @ 48 kHz). Returns `Ok(true)` if a full frame was produced,
    /// or `Ok(false)` once `consumer` reaches EOF.
    pub(crate) fn pull_frame(
        &mut self,
        consumer: &mut SpscConsumer<f32>,
        dst: &mut [i16],
    ) -> Result<bool, String> {
        debug_assert_eq!(dst.len() % 2, 0);
        let want_frames = (dst.len() / 2) as u32;

        struct Feed<'a> {
            consumer: &'a mut SpscConsumer<f32>,
            scratch: &'a mut [f32],
            eof: bool,
        }

        unsafe extern "C" fn supply_f32(
            _conv: AudioConverterRef,
            io_packets: *mut u32,
            io_data: *mut AudioBufferList,
            _out_desc: *mut *mut AudioStreamPacketDescription,
            user_data: *mut c_void,
        ) -> OSStatus {
            let feed = &mut *user_data.cast::<Feed<'_>>();
            let max_frames = feed.scratch.len() / 2;
            let req_frames = (*io_packets as usize).clamp(1, max_frames);
            let want_floats = req_frames * 2;
            let mut got = feed
                .consumer
                .pop_some_blocking(&mut feed.scratch[..want_floats]);
            // Producer always pushes stereo pairs; if an odd float ever arrived at EOF,
            // drop the trailing orphan sample to preserve L/R channel alignment.
            got &= !1;
            if got == 0 {
                feed.eof = true;
                *io_packets = 0;
                return NO_MORE_DATA;
            }
            let frames = (got / 2) as u32;
            *io_packets = frames;
            (*io_data).m_number_buffers = 1;
            (*io_data).m_buffers[0] = AudioBuffer {
                m_number_channels: 2,
                m_data_byte_size: (got * std::mem::size_of::<f32>()) as u32,
                m_data: feed.scratch.as_mut_ptr().cast(),
            };
            NO_ERR
        }

        let mut feed = Feed {
            consumer,
            scratch: &mut self.scratch,
            eof: false,
        };
        let mut out_frames = want_frames;
        let mut out_list = AudioBufferList {
            m_number_buffers: 1,
            m_buffers: [AudioBuffer {
                m_number_channels: 2,
                m_data_byte_size: std::mem::size_of_val(dst) as u32,
                m_data: dst.as_mut_ptr().cast(),
            }],
        };

        // SAFETY: live converter, valid input callback, writable `dst` slice.
        let status = unsafe {
            AudioConverterFillComplexBuffer(
                self.converter,
                supply_f32,
                (&mut feed as *mut Feed<'_>).cast(),
                &mut out_frames,
                &mut out_list,
                std::ptr::null_mut(),
            )
        };
        if status != NO_ERR && status != NO_MORE_DATA {
            return Err(format!(
                "AudioConverterFillComplexBuffer(resample) failed: {status}"
            ));
        }
        Ok(out_frames == want_frames && !feed.eof)
    }
}
