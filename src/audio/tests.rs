//! Unit tests for the 48 kHz Opus audio subsystem:
//! - JitterBuffer prefill, overflow shedding, partial & full underrun recovery, and reset stats
//! - Lock-free SPSC ring wrap-around, overflow accounting, and concurrent transfer
//! - Native Opus encode/decode round-trip (AudioToolbox on macOS, libopus on Linux)
//! - AudioController `SeatToken` isolation, channel validation, and async runtime error handling
//! - macOS RFC 6716 120 ms TOC cap, converter preservation, 44.1->48 kHz resampling, planar
//!   interleaving, and honest virtual mic unavailability

use super::constants::{
    channel_count, DESKTOP_BITRATE, DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, MAX_OPUS_PACKET,
    MIC_CHANNELS, MIC_FRAME_SAMPLES, MIC_MONO_SAMPLES, SAMPLE_RATE,
};
use super::jitter::{JitterBuffer, JitterPhase, MAX_QUEUED_SAMPLES, PREFILL_SAMPLES};
use super::opus::{OpusDecoder, OpusEncoder, OpusError};
use super::spsc::spsc_ring;
use super::{
    AudioBackend, AudioCommand, AudioController, AudioError, AudioEvent, AudioSink, AudioSource,
    MicSink, OnError, StreamError,
};
use crate::protocol::{AudioChannels, AudioPacket, AudioSamples, AudioStatus, StreamWish};
use crate::seat::token::TokenMint;
use crate::seat::SeatToken;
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

    // Full underrun emits pure silence -> returns `false`, transitions to Filling, counts underrun.
    assert!(!jb.pop_frame(&mut out));
    assert!(out.iter().all(|&s| s == 0));
    assert_eq!(jb.phase(), JitterPhase::Filling);
    assert_eq!(jb.stats().underruns, 1);

    // Partial underrun plays available samples, zero-pads remainder, transitions to Filling, returns `true`.
    jb.push(&[55i16; PREFILL_SAMPLES + 10]);
    assert!(jb.pop_frame(&mut out));
    assert!(jb.pop_frame(&mut out));
    assert!(jb.pop_frame(&mut out));
    assert!(out[..10].iter().all(|&s| s == 55));
    assert!(out[10..].iter().all(|&s| s == 0));
    assert_eq!(jb.phase(), JitterPhase::Filling);
    assert_eq!(jb.stats().underruns, 2);

    // Overflow past MAX_QUEUED_SAMPLES drops oldest samples and counts them.
    let burst = vec![42i16; MAX_QUEUED_SAMPLES + 500];
    jb.push(&burst);
    assert_eq!(jb.len(), MAX_QUEUED_SAMPLES);
    assert_eq!(jb.stats().dropped_samples, 500);

    let stats = jb.reset();
    assert_eq!(stats.dropped_samples, 500);
    assert_eq!(stats.underruns, 2);
    assert!(jb.is_empty());
    assert_eq!(jb.phase(), JitterPhase::Filling);
}

#[test]
fn spsc_ring_wraparound_overflow_and_concurrent_transfer() {
    let (mut prod, mut cons) = spsc_ring::<i16>(8);
    assert_eq!(prod.push_slice(&[1, 2, 3, 4, 5, 6]), 6);
    let mut tmp = [0i16; 4];
    assert_eq!(cons.try_pop_slice(&mut tmp), 4);
    assert_eq!(tmp, [1, 2, 3, 4]);
    // Wrap around past capacity and trigger overflow drop counting.
    assert_eq!(prod.push_slice(&[7, 8, 9, 10, 11, 12, 13, 14]), 6);
    assert_eq!(cons.take_dropped(), 2);
    let mut rest = [0i16; 8];
    assert_eq!(cons.try_pop_slice(&mut rest), 8);
    assert_eq!(rest, [5, 6, 7, 8, 9, 10, 11, 12]);

    // Multi-threaded transfer of 40,000 samples across a small 1024-element ring.
    let (mut prod, mut cons) = spsc_ring::<u32>(1024);
    let handle = std::thread::spawn(move || {
        cons.bind_current_thread();
        let mut expected = 0u32;
        let mut buf = [0u32; 64];
        while cons.pop_exact_blocking(&mut buf) {
            for &v in &buf {
                assert_eq!(v, expected);
                expected += 1;
            }
        }
        expected
    });
    let total = 64 * 500u32;
    let mut next = 0u32;
    while next < total {
        let mut chunk = [0u32; 32];
        for slot in &mut chunk {
            *slot = next;
            next += 1;
        }
        let mut off = 0;
        while off < chunk.len() {
            let n = prod.push_slice(&chunk[off..]);
            off += n;
            if n == 0 {
                std::thread::yield_now();
            }
        }
    }
    drop(prod);
    assert_eq!(handle.join().unwrap(), total);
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
fn pipewire_state_and_bytes_survive_until_the_wire_boundary() {
    use super::{PipeWireEndpoint, PipeWireStreamError};
    use std::error::Error;

    for (endpoint, fallback) in [
        (
            PipeWireEndpoint::Desktop,
            "PipeWire desktop capture stream entered error state",
        ),
        (
            PipeWireEndpoint::Microphone,
            "PipeWire virtual microphone entered error state",
        ),
    ] {
        let mut state = PipeWireStreamError {
            endpoint,
            previous_state: 3,
            state: -1,
            detail: None,
        };
        assert_eq!(state.to_string(), fallback);
        state.detail = Some(b"failed \xff".to_vec());
        let err = StreamError::from(state.clone());
        assert_eq!(err.source().unwrap().downcast_ref(), Some(&state));
        assert_eq!(super::failure_detail(&err).detail(), "failed \u{fffd}");
        state.detail = Some(Vec::new());
        assert_eq!(
            super::failure_detail(&state).detail(),
            "audio backend unavailable"
        );
    }
}

#[test]
fn stream_failures_keep_the_wire_detail_bounds_and_fallback() {
    let empty = StreamError::Device(String::new());
    assert_eq!(
        super::failure_detail(&empty).detail(),
        "audio backend unavailable"
    );
    let max = crate::protocol::Failure::MAX_LEN;
    let long = StreamError::Device("é".repeat(max + 1));
    assert_eq!(super::failure_detail(&long).detail(), "é".repeat(max));
}

#[test]
fn opus_refusals_are_typed_before_native_calls() {
    let mut enc =
        OpusEncoder::new_typed(DESKTOP_CHANNELS, DESKTOP_FRAME_SAMPLES, DESKTOP_BITRATE).unwrap();
    let expected = DESKTOP_FRAME_SAMPLES.as_u32() as usize * channel_count(DESKTOP_CHANNELS);
    let err = enc.encode_i16_typed(&[], &mut []).unwrap_err();
    assert_eq!(
        err,
        OpusError::PcmLength {
            expected,
            actual: 0
        }
    );
    assert_eq!(
        err.to_string(),
        format!("opus encode expected {expected} interleaved samples, got 0")
    );
    let mut dec = OpusDecoder::new_typed(MIC_CHANNELS).unwrap();
    assert_eq!(
        dec.decode_i16_typed(&[], &mut []),
        Err(OpusError::EmptyPacket)
    );
    assert_eq!(
        dec.decode_i16_typed(&[1], &mut []),
        Err(OpusError::OutputTooSmall)
    );
}

#[test]
fn opus_legacy_question_mark_and_typed_sources_agree() {
    use std::error::Error;

    fn legacy() -> Result<usize, String> {
        let mut decoder = OpusDecoder::new(MIC_CHANNELS)?;
        let samples = decoder.decode_i16(&[], &mut [])?;
        Ok(samples)
    }
    fn typed() -> Result<usize, AudioError> {
        let mut decoder = OpusDecoder::new_typed(MIC_CHANNELS)?;
        Ok(decoder.decode_i16_typed(&[], &mut [])?)
    }

    let error = typed().unwrap_err();
    assert!(matches!(error, AudioError::Opus(OpusError::EmptyPacket)));
    assert_eq!(
        error.source().unwrap().downcast_ref(),
        Some(&OpusError::EmptyPacket)
    );
    assert_eq!(legacy().unwrap_err(), error.to_string());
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
    packets: Mutex<Vec<(SeatToken, AudioPacket)>>,
    audio_statuses: Mutex<Vec<(SeatToken, AudioStatus)>>,
    mic_statuses: Mutex<Vec<(SeatToken, AudioStatus)>>,
}

impl AudioSink for RecordingSink {
    fn on_audio_packet(&self, token: SeatToken, packet: AudioPacket) {
        self.packets.lock().push((token, packet));
    }
    fn on_audio_status(&self, token: SeatToken, status: AudioStatus) {
        self.audio_statuses.lock().push((token, status));
    }
    fn on_mic_status(&self, token: SeatToken, status: AudioStatus) {
        self.mic_statuses.lock().push((token, status));
    }
}

struct StubSource;
impl AudioSource for StubSource {}

struct StubMic;
impl MicSink for StubMic {}

type ErrorCbSlot = Arc<Mutex<Option<OnError>>>;

struct MockBackend {
    fail_desktop: bool,
    fail_mic: bool,
    desktop_starts: usize,
    mic_starts: usize,
    desktop_error_cb: ErrorCbSlot,
    mic_error_cb: ErrorCbSlot,
}

impl MockBackend {
    fn new(fail_desktop: bool, fail_mic: bool) -> Self {
        Self {
            fail_desktop,
            fail_mic,
            desktop_starts: 0,
            mic_starts: 0,
            desktop_error_cb: Arc::new(Mutex::new(None)),
            mic_error_cb: Arc::new(Mutex::new(None)),
        }
    }
}

impl AudioBackend for MockBackend {
    fn start_desktop(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn AudioSource>, String> {
        self.start_desktop_typed(on_packet, super::text_callback(on_error))
            .map_err(|e| e.to_string())
    }

    fn start_desktop_typed(
        &mut self,
        on_packet: Arc<dyn Fn(AudioPacket) + Send + Sync>,
        on_error: OnError,
    ) -> Result<Box<dyn AudioSource>, AudioError> {
        self.desktop_starts += 1;
        if self.fail_desktop {
            return Err(AudioError::NoMonitor);
        }
        *self.desktop_error_cb.lock() = Some(on_error);
        let pkt =
            AudioPacket::new(1000, AudioSamples::Ms10, AudioChannels::Stereo, vec![0xFC]).unwrap();
        on_packet(pkt);
        Ok(Box::new(StubSource))
    }

    fn start_mic(
        &mut self,
        jitter: Arc<Mutex<JitterBuffer>>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn MicSink>, String> {
        self.start_mic_typed(jitter, super::text_callback(on_error))
            .map_err(|e| e.to_string())
    }

    fn start_mic_typed(
        &mut self,
        _jitter: Arc<Mutex<JitterBuffer>>,
        on_error: OnError,
    ) -> Result<Box<dyn MicSink>, AudioError> {
        self.mic_starts += 1;
        if self.fail_mic {
            return Err(AudioError::NoMic);
        }
        *self.mic_error_cb.lock() = Some(on_error);
        Ok(Box::new(StubMic))
    }
}

#[test]
fn legacy_backend_preserves_opaque_text_in_both_error_channels() {
    struct Legacy;
    impl AudioBackend for Legacy {
        fn start_desktop(
            &mut self,
            _: Arc<dyn Fn(AudioPacket) + Send + Sync>,
            on_error: Arc<dyn Fn(String) + Send + Sync>,
        ) -> Result<Box<dyn AudioSource>, String> {
            on_error("empty opus packet".into());
            Ok(Box::new(StubSource))
        }

        fn start_mic(
            &mut self,
            _: Arc<Mutex<JitterBuffer>>,
            _: Arc<dyn Fn(String) + Send + Sync>,
        ) -> Result<Box<dyn MicSink>, String> {
            Err("no virtual mic".into())
        }
    }

    let mut backend = Legacy;
    let backend: &mut dyn AudioBackend = &mut backend;
    let (tx, rx) = std::sync::mpsc::channel();
    let _stream = backend
        .start_desktop_typed(Arc::new(|_| {}), Arc::new(move |err| tx.send(err).unwrap()))
        .unwrap();
    assert_eq!(
        rx.try_recv().unwrap(),
        StreamError::Device("empty opus packet".into())
    );
    let failure =
        backend.start_mic_typed(Arc::new(Mutex::new(JitterBuffer::new())), Arc::new(|_| {}));
    assert!(matches!(failure, Err(AudioError::Legacy(msg)) if msg == "no virtual mic"));
}

#[test]
fn legacy_callback_formats_the_typed_stream_failure_once() {
    let mut backend = MockBackend::new(false, false);
    let (tx, rx) = std::sync::mpsc::channel();
    let _stream = backend
        .start_desktop(
            Arc::new(|_| {}),
            Arc::new(move |msg: String| tx.send(msg).unwrap()),
        )
        .unwrap();
    let report = backend.desktop_error_cb.lock().clone().unwrap();
    report(StreamError::Opus(OpusError::EmptyPacket));
    assert_eq!(rx.try_recv().unwrap(), "empty opus packet");
    assert!(rx.try_recv().is_err());
}

#[test]
fn audio_controller_wish_channel_validation_and_token_isolation() {
    let mint = TokenMint::new();
    let t1 = mint.next();
    let t2 = mint.next();

    let sink = Arc::new(RecordingSink::default());
    let backend = MockBackend::new(false, false);
    let desktop_err_slot = backend.desktop_error_cb.clone();
    let mic_err_slot = backend.mic_error_cb.clone();
    let mut ctrl = AudioController::new(backend, sink.clone());

    assert_eq!(ctrl.desktop_status(), AudioStatus::Off);
    assert_eq!(ctrl.mic_status(), AudioStatus::Off);

    // Turn desktop audio on for t1 -> active + packet forwarded with t1.
    ctrl.handle(AudioCommand::SetAudio(t1, StreamWish::On));
    assert_eq!(ctrl.desktop_status(), AudioStatus::Active);
    assert_eq!(sink.packets.lock().len(), 1);
    assert_eq!(sink.packets.lock()[0].0, t1);
    assert_eq!(
        sink.audio_statuses.lock().as_slice(),
        &[(t1, AudioStatus::Active)]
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
    ctrl.handle(AudioCommand::MicPacket(t1, mic_pkt.clone()));
    assert!(ctrl.jitter().lock().is_empty());

    // Turn mic on for t1 -> decodes mono MicPacket into jitter buffer.
    ctrl.handle(AudioCommand::SetMic(t1, StreamWish::On));
    assert_eq!(ctrl.mic_status(), AudioStatus::Active);
    ctrl.handle(AudioCommand::MicPacket(t1, mic_pkt.clone()));
    assert_eq!(ctrl.jitter().lock().len(), MIC_MONO_SAMPLES);

    // Wrong channel count (Stereo) in MicPacket is rejected without pushing to jitter.
    let stereo_pkt = AudioPacket::new(
        40_000,
        MIC_FRAME_SAMPLES,
        AudioChannels::Stereo,
        opus_bytes[..n].to_vec(),
    )
    .unwrap();
    ctrl.handle(AudioCommand::MicPacket(t1, stereo_pkt));
    assert_eq!(ctrl.jitter().lock().len(), MIC_MONO_SAMPLES);

    // Commands from non-active token t2 are ignored while t1 holds the seat.
    ctrl.handle(AudioCommand::SetAudio(t2, StreamWish::Off));
    assert_eq!(ctrl.desktop_status(), AudioStatus::Active);
    ctrl.handle(AudioCommand::MicPacket(t2, mic_pkt.clone()));
    assert_eq!(ctrl.jitter().lock().len(), MIC_MONO_SAMPLES);

    // Async backend runtime error on t1 transitions desktop audio to Unavailable & notifies viewer.
    (desktop_err_slot.lock().clone().unwrap())(StreamError::Device("PipeWire disconnected".into()));
    ctrl.drain_events();
    assert!(matches!(ctrl.desktop_status(), AudioStatus::Unavailable(_)));
    assert_eq!(sink.audio_statuses.lock().len(), 2);
    assert_eq!(sink.audio_statuses.lock()[1].0, t1);
    assert!(matches!(
        sink.audio_statuses.lock()[1].1,
        AudioStatus::Unavailable(_)
    ));

    // Async backend runtime error on t1 mic transitions mic to Unavailable and clears jitter.
    (mic_err_slot.lock().clone().unwrap())(StreamError::Device("virtual mic vanished".into()));
    ctrl.drain_events();
    assert!(matches!(ctrl.mic_status(), AudioStatus::Unavailable(_)));
    assert!(ctrl.jitter().lock().is_empty());

    // SessionEnded(t1) tears down t1; late commands for t1 are permanently ignored.
    ctrl.handle(AudioCommand::SessionEnded(t1));
    assert_eq!(ctrl.desktop_status(), AudioStatus::Off);
    assert_eq!(ctrl.mic_status(), AudioStatus::Off);
    ctrl.handle(AudioCommand::SetAudio(t1, StreamWish::On));
    assert_eq!(ctrl.desktop_status(), AudioStatus::Off);

    // Session t2 takes over; stale SessionEnded(t1) and stale AudioEvent(t1) do NOT disturb t2.
    ctrl.handle(AudioCommand::SetAudio(t2, StreamWish::On));
    assert_eq!(ctrl.desktop_status(), AudioStatus::Active);
    ctrl.handle(AudioCommand::SessionEnded(t1));
    ctrl.handle_event(t1, AudioEvent::DesktopFailed("late t1 error".into()));
    assert_eq!(ctrl.desktop_status(), AudioStatus::Active);
}

#[test]
fn audio_controller_reports_unavailable_without_panicking() {
    let mint = TokenMint::new();
    let tok = mint.next();
    let sink = Arc::new(RecordingSink::default());
    let backend = MockBackend::new(true, true);
    let mut ctrl = AudioController::new(backend, sink.clone());

    ctrl.handle(AudioCommand::SetAudio(tok, StreamWish::On));
    assert!(matches!(ctrl.desktop_status(), AudioStatus::Unavailable(_)));

    ctrl.handle(AudioCommand::SetMic(tok, StreamWish::On));
    assert!(matches!(ctrl.mic_status(), AudioStatus::Unavailable(_)));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_f32_to_i16_planar_interleaving_and_hal_inspection() {
    let mut dst = Vec::new();
    super::macos::tap::f32_to_i16_interleaved(&[-1.5, -1.0, 0.0, 0.5, 1.0, 1.5], &mut dst);
    assert_eq!(dst, [-32767, -32767, 0, 16384, 32767, 32767]);

    // Planar stereo interleaving into SPSC ring buffer.
    let (mut prod, mut cons) = spsc_ring::<f32>(32);
    super::macos::tap::push_planar_stereo(&[0.25, -0.5, 1.0], &[-0.25, 0.5, -1.0], &mut prod);
    let mut interleaved = [0.0f32; 6];
    assert_eq!(cons.try_pop_slice(&mut interleaved), 6);
    assert_eq!(interleaved, [0.25, -0.25, -0.5, 0.5, 1.0, -1.0]);

    // Smoke-check HAL query works without crashing on macOS.
    let _ = super::macos::mic::hal_device_count();
    let _ = super::macos::mic::default_input_device();
}

#[cfg(target_os = "macos")]
#[test]
fn macos_opus_toc_120ms_cap_and_oversized_packet_preserves_live_decoder() {
    use super::macos::audiotoolbox_ffi::opus_packet_samples_48k;

    // Config 3 = 60 ms (2880 samples/frame); code 3 with M=2 -> 5760 (120 ms, RFC 6716 max) OK.
    assert_eq!(opus_packet_samples_48k(&[(3 << 3) | 3, 2]), Some(5760));
    // M=3 -> 8640 (180 ms) exceeds RFC 6716 120 ms cap -> rejected.
    assert_eq!(opus_packet_samples_48k(&[(3 << 3) | 3, 3]), None);
    // M=63 -> 181,440 samples -> rejected.
    assert_eq!(opus_packet_samples_48k(&[(3 << 3) | 3, 63]), None);
    // M=0 -> invalid.
    assert_eq!(opus_packet_samples_48k(&[(3 << 3) | 3, 0]), None);

    // Passing a valid 120 ms TOC header into a 20 ms output buffer must fail BEFORE
    // destroying the live 20 ms AudioConverter, so a subsequent valid 20 ms packet decodes cleanly.
    let mut enc = OpusEncoder::new(MIC_CHANNELS, MIC_FRAME_SAMPLES, 64_000).unwrap();
    let mut dec = OpusDecoder::new(MIC_CHANNELS).unwrap();
    let pcm = sine_pcm(MIC_CHANNELS, MIC_MONO_SAMPLES, 440.0, 0);
    let mut packet = vec![0u8; MAX_OPUS_PACKET];
    let n = enc.encode_i16(&pcm, &mut packet).unwrap();

    let mut small_out = vec![0i16; MIC_MONO_SAMPLES];
    let oversized_toc = [(3 << 3) | 3, 2, 0x00]; // claims 5760 samples
    assert!(dec.decode_i16(&oversized_toc, &mut small_out).is_err());

    let decoded = dec.decode_i16(&packet[..n], &mut small_out).unwrap();
    assert_eq!(decoded, MIC_MONO_SAMPLES);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_stereo_resampler_converts_44100_to_48000() {
    use super::constants::DESKTOP_INTERLEAVED_SAMPLES;
    use super::macos::audiotoolbox::StereoPcmResampler;

    let mut resampler = StereoPcmResampler::new(44_100.0).expect("44.1k -> 48k resampler");
    let (mut prod, mut cons) = spsc_ring::<f32>(32_768);
    // Feed 100 ms of 440 Hz stereo sine @ 44.1 kHz (4410 stereo frames).
    let mut src = Vec::with_capacity(4410 * 2);
    for i in 0..4410 {
        let t = i as f64 / 44_100.0;
        let s = (2.0 * std::f64::consts::PI * 440.0 * t).sin() as f32 * 0.5;
        src.push(s);
        src.push(s);
    }
    assert_eq!(prod.push_slice(&src), src.len());
    drop(prod);

    let mut frame = [0i16; DESKTOP_INTERLEAVED_SAMPLES];
    let mut frames_out = 0usize;
    let mut energy = 0u64;
    while resampler.pull_frame(&mut cons, &mut frame).unwrap() {
        frames_out += 1;
        energy += frame
            .iter()
            .map(|&s| u64::from(s.unsigned_abs()))
            .sum::<u64>();
    }
    // 100 ms -> ~9-10 frames of 10 ms @ 48 kHz with strong resampled sine energy.
    assert!(
        frames_out >= 8,
        "expected >=8 resampled 10ms frames, got {frames_out}"
    );
    assert!(energy > 5_000_000, "resampled signal too quiet: {energy}");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_mic_start_keeps_the_cause_until_the_text_boundary() {
    use super::macos::{mic::CoreAudioMicSink, CoreAudioError, MacOsBackend};
    use std::error::Error;

    let jitter = Arc::new(Mutex::new(JitterBuffer::new()));
    let mut backend = MacOsBackend::new();
    let typed = backend
        .start_mic_typed(jitter.clone(), Arc::new(|_| {}))
        .err()
        .unwrap();
    assert!(matches!(
        typed,
        AudioError::CoreAudio(CoreAudioError::MissingMicDriver)
    ));
    assert!(typed.source().unwrap().is::<CoreAudioError>());
    let legacy = backend
        .start_mic(jitter.clone(), Arc::new(|_| {}))
        .err()
        .unwrap();
    assert_eq!(legacy, typed.to_string());
    assert_eq!(
        CoreAudioMicSink::start(jitter, Arc::new(|_| {})).err(),
        Some(legacy)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_virtual_mic_honestly_reports_unavailable() {
    let mint = TokenMint::new();
    let tok = mint.next();
    let sink = Arc::new(RecordingSink::default());
    let mut ctrl = AudioController::new(super::macos::MacOsBackend::new(), sink.clone());
    ctrl.handle(AudioCommand::SetMic(tok, StreamWish::On));
    match ctrl.mic_status() {
        AudioStatus::Unavailable(detail) => {
            assert!(
                detail.detail().contains("AudioServerPlugIn"),
                "unexpected detail: {}",
                detail.detail()
            );
        }
        other @ (AudioStatus::Off | AudioStatus::Active) => {
            panic!("expected Unavailable, got {other:?}")
        }
    }
}
