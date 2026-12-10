//! Audio format constants shared across Linux (PipeWire) and macOS (Core Audio).
//!
//! All audio travels at 48 kHz Opus (RFC 6716):
//! - Desktop playback: stereo, 10 ms frames (`480` samples/channel).
//! - Microphone input: mono, 20 ms frames (`960` samples/channel).

use crate::protocol::{AudioChannels, AudioPacket, AudioSamples};

/// Full-band Opus sample rate in Hz.
pub const SAMPLE_RATE: u32 = 48_000;

/// Desktop capture channels (stereo).
pub const DESKTOP_CHANNELS: AudioChannels = AudioChannels::Stereo;

/// Desktop capture frame duration: 10 ms (480 samples per channel at 48 kHz).
pub const DESKTOP_FRAME_SAMPLES: AudioSamples = AudioSamples::Ms10;

/// Target Opus bitrate for desktop stereo audio (128 kbit/s).
pub const DESKTOP_BITRATE: u32 = 128_000;

/// Microphone sink channels (mono).
pub const MIC_CHANNELS: AudioChannels = AudioChannels::Mono;

/// Microphone frame duration: 20 ms (960 samples at 48 kHz).
pub const MIC_FRAME_SAMPLES: AudioSamples = AudioSamples::Ms20;

/// Maximum Opus packet payload bytes (matches `proto/skiff.proto`).
pub const MAX_OPUS_PACKET: usize = AudioPacket::MAX_OPUS_BYTES;

/// Maximum PCM samples decoded from any single RFC 6716 Opus packet (120 ms at 48 kHz).
pub const DECODED_MAX_SAMPLES: usize = (SAMPLE_RATE as usize) * 120 / 1000;

/// Number of interleaved `i16` samples in one desktop capture frame.
pub const DESKTOP_INTERLEAVED_SAMPLES: usize =
    (DESKTOP_FRAME_SAMPLES.as_u32() as usize) * channel_count(DESKTOP_CHANNELS);

/// Number of mono `i16` samples in one microphone frame.
pub const MIC_MONO_SAMPLES: usize =
    (MIC_FRAME_SAMPLES.as_u32() as usize) * channel_count(MIC_CHANNELS);

/// Returns the numeric channel count (`1` or `2`) for [`AudioChannels`].
pub const fn channel_count(ch: AudioChannels) -> usize {
    match ch {
        AudioChannels::Mono => 1,
        AudioChannels::Stereo => 2,
    }
}
