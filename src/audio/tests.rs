//! Unit tests for the 48 kHz Opus audio subsystem:
//! - JitterBuffer prefill, overflow shedding, underrun recovery, and reset stats
//! - Native Opus encode/decode round-trip (AudioToolbox on macOS, libopus on Linux)
//! - AudioController `AudioWish` / `MicWish` / `MicPacket` / `SessionEnded` transitions

use super::constants::{
    channel_count, DESKTOP_BITRATE, DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, MAX_OPUS_PACKET,
    MIC_CHANNELS, MIC_FRAME_SAMPLES, MIC_MONO_SAMPLES, SAMPLE_RATE,
};
use super::jitter::{JitterBuffer, JitterPhase, MAX_QUEUED_SAMPLES, PREFILL_SAMPLES};
use super::opus::{OpusDecoder, OpusEncoder};
use super::{AudioBackend, AudioCommand, AudioController, AudioSink, AudioSource, MicSink};
use crate::protocol::{AudioChannels, AudioPacket, AudioSamples, AudioStatus, AudioWish, MicWish};
use parking_lot::Mutex;
use std::sync::Arc;

#[test]
fn jitter_buffer_prefills_sheds_overflow_and_recovers_from_underrun() {
    let mut jb = JitterBuffer::new();
    assert_eq!(jb.phase(), JitterPhase::Filling);

    let mut out = [7i16; MIC_MONO_SAMPLES];
    // Below prefill: outputs silence and stays Filling.
    jb.push(&[100i16; MIC_MONO_SAMPLES]);
    assert!(!jb.pop_frame(&mut out));
    assert!(out.iter().all(|&s| s == 0));
    assert_eq!(jb.phase(), JitterPhase::Filling);

    // Reach PREFILL_SAMPLES (2 frames): transitions to Playing and outputs audio.
    jb.push(&[200i16; MIC_MONO_SAMPLES]);
    assert_eq!(jb.len(), PREFILL_SAMPLES);
    assert!(jb.pop_frame(&mut out));
    assert_eq!(jb.phase(), JitterPhase::Playing);
    assert!(out.iter().all(|&s| s == 100));

    // Drain second frame completely.
    assert!(jb.pop_frame(&mut out));
    assert!(out.iter().all(|&s| s == 200));

    // Empty read triggers underrun and returns to Filling.
    assert!(jb.pop_frame(&mut out));
    assert!(out.iter().all(|&s| s == 0));
    assert_eq!(jb.phase(), JitterPhase::Filling);
    assert_eq!(jb.stats().underruns, 1);

    // Overflow past MAX_QUEUED_SAMPLES drops oldest samples and counts them.
    let burst = vec![42i16; MAX_QUEUED_SAMPLES + 500];
    jb.push(&burst);
    assert_eq!(jb.len(), MAX_QUEUED_SAMPLES);
    assert_eq!(jb.stats().dropped_samples, 500);

    let stats = jb.reset();
    assert_eq!(stats.dropped_samples, 500);
    assert_eq!(stats.underruns, 1);
    assert!(jb.is_empty());
    assert_eq!(jb.phase(), JitterPhase::Filling);
}

fn sine_pcm(channels: AudioChannels, frames: usize, freq_hz: f64, frame_offset: usize) -> Vec<i16> {
    let ch = channel_count(channels);
    let mut out = Vec::with_capacity(frames * ch);
    for i in 0..frames {
        let t = (frame_offset + i) as f64 / f64::from(SAMPLE_RATE);
        let sample = ((2.0 * std::f64::consts::PI * freq_hz * t).sin() * 12_000.0) as i16;
        for _ in 0..ch {
            out.push(sample);
        }
    }
    out
}

#[test]
fn opus_round_trip_stereo_10ms_and_mono_20ms() {
    for (channels, frame_samples, bitrate) in [
        (DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_BITRATE),
        (MIC_CHANNELS, MIC_FRAME_SAMPLES, 64_000),
    ] {
        let mut enc = OpusEncoder::new(channels, frame_samples, bitrate).expect("opus encoder");
        let mut dec = OpusDecoder::new(channels).expect("opus decoder");
        let ch = channel_count(channels);
        let fpp = frame_samples.as_u32() as usize;
        let mut packet = vec![0u8; MAX_OPUS_PACKET];
        let mut decoded = vec![0i16; fpp * ch * 2];

        let mut total_energy: u64 = 0;
        let mut packets_produced = 0usize;
        // Run several consecutive frames to let Opus algorithmic pre-skip settle.
        for idx in 0..8 {
            let pcm = sine_pcm(channels, fpp, 440.0, idx * fpp);
            let n = enc.encode_i16(&pcm, &mut packet).expect("encode frame");
            assert!(n > 0 && n <= MAX_OPUS_PACKET, "encoded length {n}");
            packets_produced += 1;

            let got_frames = dec
                .decode_i16(&packet[..n], &mut decoded)
                .expect("decode frame");
            assert_eq!(got_frames, fpp, "decoded frames per channel");
            if idx >= 2 {
                total_energy += decoded[..got_frames * ch]
                    .iter()
                    .map(|&s| u64::from(s.unsigned_abs()))
                    .sum::<u64>();
            }
        }
        assert_eq!(packets_produced, 8);
        assert!(
            total_energy > 1_000_000,
            "decoded signal too quiet for {channels:?}/{frame_samples:?}: energy={total_energy}"
        );
    }
}

#[derive(Default)]
struct RecordingSink {
    packets: Mutex<Vec<AudioPacket>>,
    audio_statuses: Mutex<Vec<AudioStatus>>,
    mic_statuses: Mutex<Vec<AudioStatus>>,
}

impl AudioSink for RecordingSink {
    fn on_audio_packet(&self, packet: AudioPacket) {
        self.packets.lock().push(packet);
    }
    fn on_audio_status(&self, status: AudioStatus) {
        self.audio_statuses.lock().push(status);
    }
    fn on_mic_status(&self, status: AudioStatus) {
        self.mic_statuses.lock().push(status);
    }
}

struct StubSource;
impl AudioSource for StubSource {}

struct StubMic;
impl MicSink for StubMic {}

struct MockBackend {
    fail_desktop: bool,
    fail_mic: bool,
    desktop_starts: usize,
    mic_starts: usize,
}

impl AudioBackend for MockBackend {
    fn start_desktop(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
    ) -> Result<Box<dyn AudioSource>, String> {
        self.desktop_starts += 1;
        if self.fail_desktop {
            return Err("no audio monitor".into());
        }
        let pkt =
            AudioPacket::new(1000, AudioSamples::Ms10, AudioChannels::Stereo, vec![0xFC]).unwrap();
        on_packet(pkt);
        Ok(Box::new(StubSource))
    }

    fn start_mic(&mut self, _jitter: Arc<Mutex<JitterBuffer>>) -> Result<Box<dyn MicSink>, String> {
        self.mic_starts += 1;
        if self.fail_mic {
            return Err("no virtual mic".into());
        }
        Ok(Box::new(StubMic))
    }
}

#[test]
fn audio_controller_wish_and_mic_state_transitions() {
    let sink = Arc::new(RecordingSink::default());
    let backend = MockBackend {
        fail_desktop: false,
        fail_mic: false,
        desktop_starts: 0,
        mic_starts: 0,
    };
    let mut ctrl = AudioController::new(backend, sink.clone());

    assert_eq!(*ctrl.desktop_status(), AudioStatus::Off);
    assert_eq!(*ctrl.mic_status(), AudioStatus::Off);

    // Turn desktop audio on -> active + packet forwarded.
    ctrl.handle(AudioCommand::SetAudio(AudioWish::On));
    assert_eq!(*ctrl.desktop_status(), AudioStatus::Active);
    assert_eq!(sink.packets.lock().len(), 1);
    assert_eq!(
        sink.audio_statuses.lock().as_slice(),
        &[AudioStatus::Active]
    );

    // Encode a real 20 ms mono Opus packet to feed through MicPacket.
    let mut enc = OpusEncoder::new(MIC_CHANNELS, MIC_FRAME_SAMPLES, 64_000).unwrap();
    let pcm = sine_pcm(MIC_CHANNELS, MIC_MONO_SAMPLES, 330.0, 0);
    let mut opus_bytes = vec![0u8; MAX_OPUS_PACKET];
    let n = enc.encode_i16(&pcm, &mut opus_bytes).unwrap();
    let mic_pkt = AudioPacket::new(
        20_000,
        MIC_FRAME_SAMPLES,
        MIC_CHANNELS,
        opus_bytes[..n].to_vec(),
    )
    .unwrap();

    // MicPacket while mic is Off is ignored.
    ctrl.handle(AudioCommand::MicPacket(mic_pkt.clone()));
    assert!(ctrl.jitter().lock().is_empty());

    // Turn mic on -> decodes MicPacket into jitter buffer.
    ctrl.handle(AudioCommand::SetMic(MicWish::On));
    assert_eq!(*ctrl.mic_status(), AudioStatus::Active);
    ctrl.handle(AudioCommand::MicPacket(mic_pkt));
    assert_eq!(ctrl.jitter().lock().len(), MIC_MONO_SAMPLES);

    // SessionEnded tears down both and clears jitter buffer.
    ctrl.handle(AudioCommand::SessionEnded);
    assert_eq!(*ctrl.desktop_status(), AudioStatus::Off);
    assert_eq!(*ctrl.mic_status(), AudioStatus::Off);
    assert!(ctrl.jitter().lock().is_empty());
}

#[test]
fn audio_controller_reports_unavailable_without_panicking() {
    let sink = Arc::new(RecordingSink::default());
    let backend = MockBackend {
        fail_desktop: true,
        fail_mic: true,
        desktop_starts: 0,
        mic_starts: 0,
    };
    let mut ctrl = AudioController::new(backend, sink.clone());

    ctrl.handle(AudioCommand::SetAudio(AudioWish::On));
    assert!(matches!(ctrl.desktop_status(), AudioStatus::Unavailable(_)));

    ctrl.handle(AudioCommand::SetMic(MicWish::On));
    assert!(matches!(ctrl.mic_status(), AudioStatus::Unavailable(_)));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_f32_to_i16_and_hal_inspection() {
    let mut dst = Vec::new();
    super::macos::tap::f32_to_i16_interleaved(&[-1.5, -1.0, 0.0, 0.5, 1.0, 1.5], &mut dst);
    assert_eq!(dst, [-32767, -32767, 0, 16384, 32767, 32767]);
    // Smoke-check HAL query works without crashing on macOS.
    let _ = super::macos::mic::hal_device_count();
    let _ = super::macos::mic::default_input_device();
}
