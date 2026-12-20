//! Safe 48 kHz Opus encoder & decoder abstraction.
//!
//! - On Linux: links `libopus` via `pkg-config` (`opus_encoder_*` / `opus_decoder_*`).
//! - On macOS: uses native `AudioToolbox.framework` `kAudioFormatOpus` converters so macOS
//!   compiles and runs full Opus round-trip tests with zero external library dependencies.

use super::constants::channel_count;
use crate::protocol::{AudioChannels, AudioSamples};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OpusError {
    #[error("opus encode expected {expected} interleaved samples, got {actual}")]
    PcmLength { expected: usize, actual: usize },
    #[error("empty opus packet")]
    EmptyPacket,
    #[error("opus decode output buffer too small")]
    OutputTooSmall,
    #[cfg(target_os = "linux")]
    #[error("opus bitrate out of c_int range: {0}")]
    BitrateRange(u32),
    #[cfg(target_os = "linux")]
    #[error("opus frame_samples out of c_int range: {0}")]
    FrameRange(usize),
    #[cfg(target_os = "linux")]
    #[error("opus bitrate control failed: {0}")]
    BitrateControl(i32),
    #[cfg(target_os = "macos")]
    #[error("invalid opus TOC header")]
    InvalidToc,
    #[cfg(target_os = "macos")]
    #[error("opus decode buffer holds {max_frames} frames, packet needs {pkt_samples}")]
    PacketTooLarge { max_frames: u32, pkt_samples: u32 },
    #[cfg_attr(target_os = "linux", error("opus_encoder_create failed: {0}"))]
    #[cfg_attr(target_os = "macos", error("AudioConverterNew(Opus enc) failed: {0}"))]
    CreateEncoder(i32),
    #[cfg_attr(target_os = "linux", error("opus_decoder_create failed: {0}"))]
    #[cfg_attr(target_os = "macos", error("AudioConverterNew(Opus dec) failed: {0}"))]
    CreateDecoder(i32),
    #[cfg_attr(target_os = "linux", error("opus_encode failed: {0}"))]
    #[cfg_attr(
        target_os = "macos",
        error("AudioConverterFillComplexBuffer(Opus enc) failed: {0}")
    )]
    Encode(i32),
    #[cfg_attr(target_os = "linux", error("opus_decode failed: {0}"))]
    #[cfg_attr(
        target_os = "macos",
        error("AudioConverterFillComplexBuffer(Opus dec) failed: {0}")
    )]
    Decode(i32),
}

/// 48 kHz Opus encoder (`Send`, properly freed on drop).
pub struct OpusEncoder {
    #[cfg(target_os = "linux")]
    inner: linux::Encoder,
    #[cfg(target_os = "macos")]
    inner: crate::audio::macos::audiotoolbox::AtOpusEncoder,
    channels: AudioChannels,
    frame_samples: AudioSamples,
}

/// 48 kHz Opus decoder (`Send`, properly freed on drop).
pub struct OpusDecoder {
    #[cfg(target_os = "linux")]
    inner: linux::Decoder,
    #[cfg(target_os = "macos")]
    inner: crate::audio::macos::audiotoolbox::AtOpusDecoder,
    channels: AudioChannels,
}

impl OpusEncoder {
    /// Creates a 48 kHz Opus encoder for `channels`, `frame_samples`, and target `bitrate`.
    pub fn new(
        channels: AudioChannels,
        frame_samples: AudioSamples,
        bitrate: u32,
    ) -> Result<Self, String> {
        Self::new_typed(channels, frame_samples, bitrate).map_err(|e| e.to_string())
    }

    /// Creates an encoder and preserves the codec or platform failure.
    pub fn new_typed(
        channels: AudioChannels,
        frame_samples: AudioSamples,
        bitrate: u32,
    ) -> Result<Self, OpusError> {
        #[cfg(target_os = "linux")]
        let inner = linux::Encoder::new(channels, bitrate)?;
        #[cfg(target_os = "macos")]
        let inner = crate::audio::macos::audiotoolbox::AtOpusEncoder::new(
            channels,
            frame_samples,
            bitrate,
        )?;
        Ok(Self {
            inner,
            channels,
            frame_samples,
        })
    }

    /// Encodes one interleaved 16-bit PCM frame (`frame_samples * channels` samples) into
    /// `out`, returning the encoded Opus packet byte length.
    pub fn encode_i16(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<usize, String> {
        self.encode_i16_typed(pcm, out).map_err(|e| e.to_string())
    }

    /// Encodes one frame and preserves argument and codec failures.
    pub fn encode_i16_typed(&mut self, pcm: &[i16], out: &mut [u8]) -> Result<usize, OpusError> {
        let expected = (self.frame_samples.as_u32() as usize) * channel_count(self.channels);
        if pcm.len() != expected {
            return Err(OpusError::PcmLength {
                expected,
                actual: pcm.len(),
            });
        }
        #[cfg(target_os = "linux")]
        {
            self.inner
                .encode_i16(pcm, self.frame_samples.as_u32() as usize, out)
        }
        #[cfg(target_os = "macos")]
        {
            self.inner.encode_i16(pcm, out)
        }
    }

    pub const fn channels(&self) -> AudioChannels {
        self.channels
    }

    pub const fn frame_samples(&self) -> AudioSamples {
        self.frame_samples
    }
}

impl OpusDecoder {
    /// Creates a 48 kHz Opus decoder for `channels`.
    pub fn new(channels: AudioChannels) -> Result<Self, String> {
        Self::new_typed(channels).map_err(|e| e.to_string())
    }

    /// Creates a decoder and preserves the codec or platform failure.
    pub fn new_typed(channels: AudioChannels) -> Result<Self, OpusError> {
        #[cfg(target_os = "linux")]
        let inner = linux::Decoder::new(channels)?;
        #[cfg(target_os = "macos")]
        let inner = crate::audio::macos::audiotoolbox::AtOpusDecoder::new(channels)?;
        Ok(Self { inner, channels })
    }

    /// Decodes one Opus packet into interleaved 16-bit PCM in `out`, returning the number
    /// of decoded samples **per channel**.
    pub fn decode_i16(&mut self, packet: &[u8], out: &mut [i16]) -> Result<usize, String> {
        self.decode_i16_typed(packet, out)
            .map_err(|e| e.to_string())
    }

    /// Decodes one packet and preserves argument and codec failures.
    pub fn decode_i16_typed(&mut self, packet: &[u8], out: &mut [i16]) -> Result<usize, OpusError> {
        if packet.is_empty() {
            return Err(OpusError::EmptyPacket);
        }
        let ch = channel_count(self.channels);
        if out.len() < ch {
            return Err(OpusError::OutputTooSmall);
        }
        #[cfg(target_os = "linux")]
        {
            self.inner.decode_i16(packet, out, ch)
        }
        #[cfg(target_os = "macos")]
        {
            self.inner.decode_i16(packet, out)
        }
    }

    pub const fn channels(&self) -> AudioChannels {
        self.channels
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::super::constants::{channel_count, SAMPLE_RATE};
    use super::OpusError;
    use crate::protocol::AudioChannels;
    use std::ffi::{c_int, c_void};

    const OPUS_APPLICATION_RESTRICTED_LOWDELAY: c_int = 2051;
    const OPUS_SET_BITRATE_REQUEST: c_int = 4002;
    const OPUS_OK: c_int = 0;

    #[link(name = "opus")]
    extern "C" {
        fn opus_encoder_create(
            fs: i32,
            channels: c_int,
            application: c_int,
            error: *mut c_int,
        ) -> *mut c_void;
        fn opus_encoder_destroy(st: *mut c_void);
        fn opus_encoder_ctl(st: *mut c_void, request: c_int, ...) -> c_int;
        fn opus_encode(
            st: *mut c_void,
            pcm: *const i16,
            frame_size: c_int,
            data: *mut u8,
            max_data_bytes: i32,
        ) -> i32;
        fn opus_decoder_create(fs: i32, channels: c_int, error: *mut c_int) -> *mut c_void;
        fn opus_decoder_destroy(st: *mut c_void);
        fn opus_decode(
            st: *mut c_void,
            data: *const u8,
            len: i32,
            pcm: *mut i16,
            frame_size: c_int,
            decode_fec: c_int,
        ) -> c_int;
    }

    pub(super) struct Encoder(*mut c_void);

    // SAFETY: owned exclusively by one thread at a time.
    unsafe impl Send for Encoder {}

    impl Drop for Encoder {
        fn drop(&mut self) {
            // SAFETY: created by `opus_encoder_create`, destroyed once.
            unsafe { opus_encoder_destroy(self.0) };
        }
    }

    impl Encoder {
        pub(super) fn new(channels: AudioChannels, bitrate: u32) -> Result<Self, OpusError> {
            let mut err: c_int = 0;
            // SAFETY: valid sample rate, channel count, and output error pointer.
            let raw = unsafe {
                opus_encoder_create(
                    SAMPLE_RATE as i32,
                    channel_count(channels) as c_int,
                    OPUS_APPLICATION_RESTRICTED_LOWDELAY,
                    &mut err,
                )
            };
            if raw.is_null() {
                return Err(OpusError::CreateEncoder(err));
            }
            let enc = Self(raw);
            let bitrate_c =
                c_int::try_from(bitrate).map_err(|_| OpusError::BitrateRange(bitrate))?;
            // SAFETY: valid encoder handle and bitrate integer argument.
            let ctl = unsafe { opus_encoder_ctl(enc.0, OPUS_SET_BITRATE_REQUEST, bitrate_c) };
            if ctl != OPUS_OK {
                return Err(OpusError::BitrateControl(ctl));
            }
            Ok(enc)
        }

        pub(super) fn encode_i16(
            &mut self,
            pcm: &[i16],
            frame_samples: usize,
            out: &mut [u8],
        ) -> Result<usize, OpusError> {
            let frame_size =
                c_int::try_from(frame_samples).map_err(|_| OpusError::FrameRange(frame_samples))?;
            // SAFETY: valid encoder, `pcm` has `frame_samples * channels` samples, `out` is writable.
            let n = unsafe {
                opus_encode(
                    self.0,
                    pcm.as_ptr(),
                    frame_size,
                    out.as_mut_ptr(),
                    out.len().min(i32::MAX as usize) as i32,
                )
            };
            usize::try_from(n).map_err(|_| OpusError::Encode(n))
        }
    }

    pub(super) struct Decoder(*mut c_void);

    // SAFETY: owned exclusively by one thread at a time.
    unsafe impl Send for Decoder {}

    impl Drop for Decoder {
        fn drop(&mut self) {
            // SAFETY: created by `opus_decoder_create`, destroyed once.
            unsafe { opus_decoder_destroy(self.0) };
        }
    }

    impl Decoder {
        pub(super) fn new(channels: AudioChannels) -> Result<Self, OpusError> {
            let mut err: c_int = 0;
            // SAFETY: valid sample rate, channel count, and output error pointer.
            let raw = unsafe {
                opus_decoder_create(
                    SAMPLE_RATE as i32,
                    channel_count(channels) as c_int,
                    &mut err,
                )
            };
            if raw.is_null() {
                return Err(OpusError::CreateDecoder(err));
            }
            Ok(Self(raw))
        }

        pub(super) fn decode_i16(
            &mut self,
            packet: &[u8],
            out: &mut [i16],
            channels: usize,
        ) -> Result<usize, OpusError> {
            let max_frame_samples = (out.len() / channels).min(c_int::MAX as usize) as c_int;
            // SAFETY: valid decoder, packet slice, and output PCM buffer of `max_frame_samples * channels`.
            let n = unsafe {
                opus_decode(
                    self.0,
                    packet.as_ptr(),
                    packet.len().min(i32::MAX as usize) as i32,
                    out.as_mut_ptr(),
                    max_frame_samples,
                    0,
                )
            };
            usize::try_from(n).map_err(|_| OpusError::Decode(n))
        }
    }
}
