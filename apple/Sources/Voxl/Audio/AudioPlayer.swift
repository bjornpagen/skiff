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
    }

    private struct EngineState {
        let engine = AVAudioEngine()
        var sourceNode: AVAudioSourceNode?
        var running = false
    }

    /// 32,768 Float32 samples (~341 ms stereo at 48 kHz) bounds worst-case jitter latency.
    private let ring = AudioRingBuffer(minimumCapacity: 32_768)
    private let state = Mutex(DecoderState())
    private let engineState = Mutex(EngineState())
    private let session: AudioSessionCoordinator

    public init(session: AudioSessionCoordinator = .shared) {
        self.session = session
    }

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
        try engineState.withLock { eng in
            if eng.running { return }

            try session.activatePlayer()
            var started = false
            defer {
                if !started {
                    session.deactivatePlayer()
                }
            }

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

            if let existing = eng.sourceNode {
                eng.engine.detach(existing)
            }
            eng.sourceNode = node
            eng.engine.attach(node)
            eng.engine.connect(node, to: eng.engine.mainMixerNode, format: format)
            eng.engine.prepare()
            try eng.engine.start()
            eng.running = true
            started = true
        }
    }

    /// Stops playback, resets buffered audio, and releases the shared `AVAudioSession` if idle.
    public func stop() {
        let wasRunning = engineState.withLock { eng -> Bool in
            let prev = eng.running
            eng.running = false
            if prev {
                eng.engine.stop()
            }
            if let node = eng.sourceNode {
                eng.engine.detach(node)
                eng.sourceNode = nil
            }
            return prev
        }
        ring.reset()
        if wasRunning {
            session.deactivatePlayer()
        }
    }

    /// Decodes one incoming `AudioPacket` and pushes stereo Float32 PCM into the ring buffer.
    ///
    /// Audio errors are absorbed cleanly (recreating the decoder on the next packet) so
    /// transient audio faults never terminate the desktop session.
    public func play(_ packet: AudioPacket) async {
        let muted = state.withLock { $0.muted }
        guard !muted else { return }

        let isRunning = engineState.withLock { $0.running }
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
}
