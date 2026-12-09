//! Native macOS `AudioToolbox.framework` `kAudioFormatOpus` encoder and decoder.

use super::audiotoolbox_ffi::{
    opus_asbd, opus_packet_samples_48k, pcm_i16_asbd, AudioBuffer, AudioBufferList,
    AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterNew,
    AudioConverterPrimeInfo, AudioConverterRef, AudioConverterSetProperty,
    AudioStreamPacketDescription, OSStatus, K_AUDIO_CONVERTER_ENCODE_BIT_RATE,
    K_AUDIO_CONVERTER_PRIME_INFO, K_AUDIO_CONVERTER_PRIME_METHOD, K_CONVERTER_PRIME_METHOD_NONE,
    NO_ERR, NO_MORE_DATA,
};
use crate::audio::constants::channel_count;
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
        // SAFETY: optional bitrate hint on live converter.
        let _ = unsafe {
            AudioConverterSetProperty(
                converter,
                K_AUDIO_CONVERTER_ENCODE_BIT_RATE,
                std::mem::size_of::<u32>() as u32,
                (&br as *const u32).cast(),
            )
        };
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
            // SAFETY: replacing converter when incoming packet duration changes.
            unsafe { AudioConverterDispose(conv) };
            self.converter = None;
        }
        let src = opus_asbd(self.channels, frames_per_packet);
        let dst = pcm_i16_asbd(self.channels);
        let mut conv: AudioConverterRef = std::ptr::null_mut();
        // SAFETY: valid ASBD pointers and output converter slot.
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
        self.converter = Some((frames_per_packet, conv));
        Ok(conv)
    }

    pub(crate) fn decode_i16(&mut self, packet: &[u8], out: &mut [i16]) -> Result<usize, String> {
        let pkt_samples =
            opus_packet_samples_48k(packet).ok_or_else(|| "invalid opus TOC header".to_string())?;
        let conv = self.ensure_converter(pkt_samples)?;
        let ch = channel_count(self.channels) as u32;
        let max_frames = (out.len() / ch as usize).min(u32::MAX as usize) as u32;
        if max_frames < pkt_samples {
            return Err(format!(
                "opus decode buffer holds {max_frames} frames, packet needs {pkt_samples}"
            ));
        }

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
