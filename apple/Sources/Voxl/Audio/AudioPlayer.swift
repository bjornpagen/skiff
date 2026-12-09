@preconcurrency import AVFoundation
import Foundation
import Synchronization
import VoxlWire

/// Native macOS & iOS/iPadOS 48 kHz Opus audio player backed by `AVAudioEngine`,
/// `AVAudioSourceNode`, `OpusDecoder`, and lock-free `AudioRingBuffer`.
///
/// Decodes incoming `AudioPacket`s off the real-time audio thread and feeds interleaved stereo
/// Float32 PCM into `AudioRingBuffer`; the Core Audio render block only reads from the ring
/// buffer with zero locks and zero allocations.
public final class AudioPlayer: AudioOutput, @unchecked Sendable {
    private struct DecoderState {
        var decoder: OpusDecoder?
        var channels: AudioChannels?
        var samples: AudioSamples?
        var scratch: [Float] = []
        var stereoScratch: [Float] = []
        var muted = false
        var running = false
    }

    /// 32,768 Float32 samples (~341 ms stereo at 48 kHz) bounds worst-case jitter latency.
    private let ring = AudioRingBuffer(minimumCapacity: 32_768)
    private let state = Mutex(DecoderState())
    private let engine = AVAudioEngine()
    private var sourceNode: AVAudioSourceNode?

    public init() {}

    deinit {
        stop()
    }

    /// Enables or mutes playback without tearing down the audio stream.
    public func setMuted(_ muted: Bool) {
        state.withLock { $0.muted = muted }
        if muted {
            ring.reset()
        }
    }

    /// Starts the `AVAudioEngine` playback graph if not already running.
    public func start() throws {
        let alreadyRunning = state.withLock { $0.running }
        if alreadyRunning { return }

        #if os(iOS)
            try configurePlaybackSession()
        #endif

        let renderFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: OpusFormat.sampleRate,
            channels: 2,
            interleaved: false)
        guard let format = renderFormat else {
            throw OpusCodecError.emptyOutput
        }

        let ringBuffer = ring
        let node = AVAudioSourceNode(format: format) {
            _, _, frameCount, audioBufferList -> OSStatus in
            let buffers = UnsafeMutableAudioBufferListPointer(audioBufferList)
            guard buffers.count >= 2,
                let leftRaw = buffers[0].mData,
                let rightRaw = buffers[1].mData
            else {
                return noErr
            }
            let left = leftRaw.assumingMemoryBound(to: Float.self)
            let right = rightRaw.assumingMemoryBound(to: Float.self)
            ringBuffer.readDeinterleavedStereo(
                left: left,
                right: right,
                frameCount: Int(frameCount))
            return noErr
        }

        if let existing = sourceNode {
            engine.detach(existing)
        }
        sourceNode = node
        engine.attach(node)
        engine.connect(node, to: engine.mainMixerNode, format: format)
        engine.prepare()
        try engine.start()
        state.withLock { $0.running = true }
    }

    /// Stops playback and resets buffered audio.
    public func stop() {
        let wasRunning = state.withLock { state -> Bool in
            let prev = state.running
            state.running = false
            return prev
        }
        if wasRunning {
            engine.stop()
        }
        if let node = sourceNode {
            engine.detach(node)
            sourceNode = nil
        }
        ring.reset()
    }

    /// Decodes one incoming `AudioPacket` and pushes stereo Float32 PCM into the ring buffer.
    ///
    /// Audio errors are absorbed cleanly (recreating the decoder on the next packet) so
    /// transient audio faults never terminate the desktop session.
    public func play(_ packet: AudioPacket) async {
        let muted = state.withLock { $0.muted }
        guard !muted else { return }

        let isRunning = state.withLock { $0.running }
        if !isRunning {
            do {
                try start()
            } catch {
                return
            }
        }

        state.withLock { state in
            if state.decoder == nil
                || state.channels != packet.channels
                || state.samples != packet.samples
            {
                state.decoder = try? OpusDecoder(
                    channels: packet.channels, samples: packet.samples)
                state.channels = packet.channels
                state.samples = packet.samples
            }
            guard let decoder = state.decoder else { return }

            do {
                let decodedFrames = try decoder.decode(packet.opus, into: &state.scratch)
                guard decodedFrames > 0 else { return }
                switch packet.channels {
                case .stereo:
                    let count = decodedFrames * 2
                    state.scratch.withUnsafeBufferPointer { buf in
                        guard let base = buf.baseAddress else { return }
                        ring.write(UnsafeBufferPointer(start: base, count: count))
                    }
                case .mono:
                    let stereoCount = decodedFrames * 2
                    if state.stereoScratch.count < stereoCount {
                        state.stereoScratch = [Float](repeating: 0, count: stereoCount)
                    }
                    for i in 0..<decodedFrames {
                        let sample = state.scratch[i]
                        state.stereoScratch[i * 2] = sample
                        state.stereoScratch[i * 2 + 1] = sample
                    }
                    state.stereoScratch.withUnsafeBufferPointer { buf in
                        guard let base = buf.baseAddress else { return }
                        ring.write(UnsafeBufferPointer(start: base, count: stereoCount))
                    }
                }
            } catch {
                // Drop corrupted packet and rebuild decoder on next packet.
                state.decoder = nil
            }
        }
    }

    #if os(iOS)
        private func configurePlaybackSession() throws {
            let session = AVAudioSession.sharedInstance()
            if session.category != .playAndRecord {
                try session.setCategory(
                    .playback,
                    mode: .default,
                    options: [.mixWithOthers])
            }
            try session.setPreferredSampleRate(OpusFormat.sampleRate)
            try session.setPreferredIOBufferDuration(0.01)
            try session.setActive(true)
        }
    #endif
}
