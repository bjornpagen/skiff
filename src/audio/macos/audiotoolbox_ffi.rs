//! Raw FFI declarations and ASBD helpers for macOS `AudioToolbox.framework`.

use crate::audio::constants::{channel_count, DECODED_MAX_SAMPLES, SAMPLE_RATE};
use crate::protocol::AudioChannels;
use std::ffi::c_void;

pub(crate) type OSStatus = i32;
pub(crate) type AudioConverterRef = *mut c_void;

pub(crate) const NO_ERR: OSStatus = 0;
pub(crate) const NO_MORE_DATA: OSStatus = 0x6E6F_6D64;

pub(crate) const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
pub(crate) const K_AUDIO_FORMAT_OPUS: u32 = u32::from_be_bytes(*b"opus");
pub(crate) const K_AUDIO_CONVERTER_ENCODE_BIT_RATE: u32 = u32::from_be_bytes(*b"brat");
pub(crate) const K_AUDIO_CONVERTER_PRIME_METHOD: u32 = u32::from_be_bytes(*b"prmm");
pub(crate) const K_AUDIO_CONVERTER_PRIME_INFO: u32 = u32::from_be_bytes(*b"prim");
pub(crate) const K_AUDIO_CODEC_PROPERTY_DELAY_MODE: u32 = u32::from_be_bytes(*b"dmod");
pub(crate) const K_AUDIO_CODEC_PROPERTY_BIT_RATE_CONTROL_MODE: u32 = u32::from_be_bytes(*b"acbf");
pub(crate) const K_AUDIO_CODEC_DELAY_MODE_MINIMUM: u32 = 1;
pub(crate) const K_AUDIO_CODEC_BIT_RATE_CONTROL_MODE_VBR_CONSTRAINED: u32 = 2;
pub(crate) const K_CONVERTER_PRIME_METHOD_NONE: u32 = 2;

pub(crate) const K_LINEAR_PCM_FLAG_FLOAT: u32 = 1 << 0;
pub(crate) const K_LINEAR_PCM_FLAG_SIGNED_INT: u32 = 1 << 2;
pub(crate) const K_LINEAR_PCM_FLAG_PACKED: u32 = 1 << 3;
pub(crate) const K_LINEAR_PCM_FLAG_NON_INTERLEAVED: u32 = 1 << 5;

#[repr(C)]
pub(crate) struct AudioConverterPrimeInfo {
    pub leading_frames: u32,
    pub trailing_frames: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct AudioStreamBasicDescription {
    pub m_sample_rate: f64,
    pub m_format_id: u32,
    pub m_format_flags: u32,
    pub m_bytes_per_packet: u32,
    pub m_frames_per_packet: u32,
    pub m_bytes_per_frame: u32,
    pub m_channels_per_frame: u32,
    pub m_bits_per_channel: u32,
    pub m_reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct AudioBuffer {
    pub m_number_channels: u32,
    pub m_data_byte_size: u32,
    pub m_data: *mut c_void,
}

#[repr(C)]
pub(crate) struct AudioBufferList {
    pub m_number_buffers: u32,
    pub m_buffers: [AudioBuffer; 1],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct AudioStreamPacketDescription {
    pub m_start_offset: i64,
    pub m_variable_frames_in_packet: u32,
    pub m_data_byte_size: u32,
}

pub(crate) type InputDataProc = unsafe extern "C" fn(
    in_audio_converter: AudioConverterRef,
    io_number_data_packets: *mut u32,
    io_data: *mut AudioBufferList,
    out_data_packet_description: *mut *mut AudioStreamPacketDescription,
    in_user_data: *mut c_void,
) -> OSStatus;

extern "C" {
    pub(crate) fn AudioConverterNew(
        in_source_format: *const AudioStreamBasicDescription,
        in_destination_format: *const AudioStreamBasicDescription,
        out_audio_converter: *mut AudioConverterRef,
    ) -> OSStatus;
    pub(crate) fn AudioConverterDispose(in_audio_converter: AudioConverterRef) -> OSStatus;
    pub(crate) fn AudioConverterSetProperty(
        in_audio_converter: AudioConverterRef,
        in_property_id: u32,
        in_property_data_size: u32,
        in_property_data: *const c_void,
    ) -> OSStatus;
    pub(crate) fn AudioConverterFillComplexBuffer(
        in_audio_converter: AudioConverterRef,
        in_input_data_proc: InputDataProc,
        in_input_data_proc_user_data: *mut c_void,
        io_output_data_packet_size: *mut u32,
        out_output_data: *mut AudioBufferList,
        out_packet_description: *mut AudioStreamPacketDescription,
    ) -> OSStatus;
}

pub(crate) fn pcm_i16_asbd(channels: AudioChannels) -> AudioStreamBasicDescription {
    let ch = channel_count(channels) as u32;
    let bytes_per_frame = ch * 2;
    AudioStreamBasicDescription {
        m_sample_rate: f64::from(SAMPLE_RATE),
        m_format_id: K_AUDIO_FORMAT_LINEAR_PCM,
        m_format_flags: K_LINEAR_PCM_FLAG_SIGNED_INT | K_LINEAR_PCM_FLAG_PACKED,
        m_bytes_per_packet: bytes_per_frame,
        m_frames_per_packet: 1,
        m_bytes_per_frame: bytes_per_frame,
        m_channels_per_frame: ch,
        m_bits_per_channel: 16,
        m_reserved: 0,
    }
}

pub(crate) fn pcm_f32_interleaved_asbd(
    sample_rate: f64,
    channels: u32,
) -> AudioStreamBasicDescription {
    let bytes_per_frame = channels * 4;
    AudioStreamBasicDescription {
        m_sample_rate: sample_rate,
        m_format_id: K_AUDIO_FORMAT_LINEAR_PCM,
        m_format_flags: K_LINEAR_PCM_FLAG_FLOAT | K_LINEAR_PCM_FLAG_PACKED,
        m_bytes_per_packet: bytes_per_frame,
        m_frames_per_packet: 1,
        m_bytes_per_frame: bytes_per_frame,
        m_channels_per_frame: channels,
        m_bits_per_channel: 32,
        m_reserved: 0,
    }
}

pub(crate) fn opus_asbd(
    channels: AudioChannels,
    frames_per_packet: u32,
) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        m_sample_rate: f64::from(SAMPLE_RATE),
        m_format_id: K_AUDIO_FORMAT_OPUS,
        m_format_flags: 0,
        m_bytes_per_packet: 0,
        m_frames_per_packet: frames_per_packet,
        m_bytes_per_frame: 0,
        m_channels_per_frame: channel_count(channels) as u32,
        m_bits_per_channel: 0,
        m_reserved: 0,
    }
}

/// Parses RFC 6716 §3.1 TOC byte to determine the frame duration (in 48 kHz samples/ch),
/// enforcing RFC 6716 §3.2.5's maximum packet duration of 120 ms (`5760` samples @ 48 kHz).
pub(crate) fn opus_packet_samples_48k(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    let single_frame: u32 = match config {
        0 | 4 | 8 | 12 => 480,
        1 | 5 | 9 | 13 => 960,
        2 | 6 | 10 | 14 => 1920,
        3 | 7 | 11 | 15 => 2880,
        16 | 18 => 480,
        17 | 19 => 960,
        20 | 24 | 28 => 120,
        21 | 25 | 29 => 240,
        22 | 26 | 30 => 480,
        23 | 27 | 31 => 960,
        32.. => unreachable!("5-bit Opus TOC config is always 0..=31"),
    };
    let count: u32 = match toc & 0x03 {
        0 => 1,
        1 | 2 => 2,
        3 => u32::from(*packet.get(1)? & 0x3F),
        _ => return None,
    };
    if count == 0 {
        return None;
    }
    let total = single_frame.checked_mul(count)?;
    (total <= DECODED_MAX_SAMPLES as u32).then_some(total)
}
