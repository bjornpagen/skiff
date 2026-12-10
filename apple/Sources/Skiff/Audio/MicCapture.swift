@preconcurrency import AVFoundation
import Foundation
import SkiffWire
import Synchronization

/// Native macOS & iOS/iPadOS microphone capture producing 48 kHz mono 960-sample (20 ms)
/// Opus `AudioPacket`s for `Up.micPacket`.
///
/// Serializes `start`/`stop` under a lifecycle mutex, reuses a preallocated conversion PCM
/// buffer inside the input tap, and encodes exact 960-sample frames via `OpusEncoder`.
public final class MicCapture: @unchecked Sendable {
    public static let frameSamples: AudioSamples = .ms20
    public static let frameLength = Int(frameSamples.count)  // 960 samples = 20 ms at 48 kHz
    public static let frameDurationUs: UInt64 = 20_000

    public enum Fault: Error, CustomStringConvertible {
        case invalidInputFormat
        case converterUnavailable
        case codec(OpusCodecError)

        public var description: String {
            switch self {
            case .invalidInputFormat: "microphone hardware input format is unavailable"
            case .converterUnavailable: "unable to create 48 kHz mono AVAudioConverter"
            case .codec(let error): "Opus encoder failed: \(error)"
            }
        }
    }

    private struct CaptureState {
        var running = false
        var encoder: OpusEncoder?
        var pending: [Float] = []
        var frameScratch: [Float] = []
        var frameIndex: UInt64 = 0
        var onPacket: (@Sendable (AudioPacket) -> Void)?
    }

    private struct TapBuffers {
        var converted: AVAudioPCMBuffer?
    }

    private struct EngineState {
        let engine = AVAudioEngine()
        var running = false
    }

    private let lifecycle = Mutex(EngineState())
    private let state = Mutex(CaptureState())
    private let tapBuffers = Mutex(TapBuffers())
    private let session: AudioSessionCoordinator

    public init(session: AudioSessionCoordinator = .shared) {
        self.session = session
    }

    deinit {
        stop()
    }

    public var isRunning: Bool {
        state.withLock { $0.running }
    }

    /// Starts microphone capture, invoking `onPacket` for each encoded 20 ms mono Opus packet.
    ///
    /// Serialized with `stop()` under `lifecycle` so concurrent start/stop calls can never race
    /// on `AVAudioEngine` tap installation or teardown.
    public func start(onPacket: @escaping @Sendable (AudioPacket) -> Void) throws {
        try lifecycle.withLock { eng in
            if eng.running { return }

            try session.activateMic()
            var started = false
            defer {
                if !started {
                    eng.engine.inputNode.removeTap(onBus: 0)
                    if eng.engine.isRunning {
                        eng.engine.stop()
                    }
                    state.withLock { s in
                        s.running = false
                        s.encoder = nil
                        s.pending.removeAll(keepingCapacity: false)
                        s.onPacket = nil
                    }
                    tapBuffers.withLock { $0.converted = nil }
                    session.deactivateMic()
                }
            }

            let encoder: OpusEncoder
            do throws(OpusCodecError) {
                encoder = try OpusEncoder(channels: .mono, samples: Self.frameSamples)
            } catch {
                throw Fault.codec(error)
            }

            let inputNode = eng.engine.inputNode
            let inputFormat = inputNode.outputFormat(forBus: 0)
            guard inputFormat.sampleRate > 0, inputFormat.channelCount > 0 else {
                throw Fault.invalidInputFormat
            }

            guard
                let targetFormat = AVAudioFormat(
                    commonFormat: .pcmFormatFloat32,
                    sampleRate: OpusFormat.sampleRate,
                    channels: 1,
                    interleaved: false)
            else {
                throw Fault.converterUnavailable
            }

            guard let converter = AVAudioConverter(from: inputFormat, to: targetFormat) else {
                throw Fault.converterUnavailable
            }

            let initialCapacity = AVAudioFrameCount(Self.frameLength * 4)
            let preallocated = AVAudioPCMBuffer(
                pcmFormat: targetFormat, frameCapacity: initialCapacity)
            tapBuffers.withLock { $0.converted = preallocated }

            state.withLock { s in
                s.encoder = encoder
                s.pending.removeAll(keepingCapacity: true)
                s.pending.reserveCapacity(Self.frameLength * 4)
                if s.frameScratch.count != Self.frameLength {
                    s.frameScratch = [Float](repeating: 0, count: Self.frameLength)
                }
                s.frameIndex = 0
                s.onPacket = onPacket
                s.running = true
            }

            let ratio = OpusFormat.sampleRate / inputFormat.sampleRate
            inputNode.removeTap(onBus: 0)
            inputNode.installTap(
                onBus: 0,
                bufferSize: AVAudioFrameCount(Self.frameLength),
                format: inputFormat
            ) { [weak self] buffer, _ in
                guard let self else { return }
                self.processTap(
                    buffer: buffer,
                    converter: converter,
                    targetFormat: targetFormat,
                    sampleRateRatio: ratio)
            }

            eng.engine.prepare()
            try eng.engine.start()
            eng.running = true
            started = true
        }
    }

    /// Stops microphone capture, tears down the input tap, and updates the shared `AVAudioSession`.
    public func stop() {
        let wasRunning = lifecycle.withLock { eng -> Bool in
            state.withLock { s in
                s.running = false
                s.encoder = nil
                s.pending.removeAll(keepingCapacity: false)
                s.onPacket = nil
            }
            let prev = eng.running
            eng.running = false
            if prev || eng.engine.isRunning {
                eng.engine.inputNode.removeTap(onBus: 0)
                eng.engine.stop()
            }
            tapBuffers.withLock { $0.converted = nil }
            return prev
        }
        if wasRunning {
            session.deactivateMic()
        }
    }

    private func processTap(
        buffer: AVAudioPCMBuffer,
        converter: AVAudioConverter,
        targetFormat: AVAudioFormat,
        sampleRateRatio: Double
    ) {
        let neededCapacity = AVAudioFrameCount(
            max(Self.frameLength, Int(ceil(Double(buffer.frameLength) * sampleRateRatio)) + 64))

        var emitted: [AudioPacket] = []
        var callback: (@Sendable (AudioPacket) -> Void)?

        tapBuffers.withLock { bufs in
            let converted: AVAudioPCMBuffer
            if let existing = bufs.converted, existing.frameCapacity >= neededCapacity {
                existing.frameLength = 0
                converted = existing
            } else if let grown = AVAudioPCMBuffer(
                pcmFormat: targetFormat, frameCapacity: neededCapacity)
            {
                bufs.converted = grown
                converted = grown
            } else {
                return
            }

            final class InputBox: @unchecked Sendable {
                var delivered = false
                let buffer: AVAudioPCMBuffer
                init(_ buffer: AVAudioPCMBuffer) { self.buffer = buffer }
            }
            let box = InputBox(buffer)
            var convertError: NSError?
            let status = converter.convert(to: converted, error: &convertError) { _, outStatus in
                if box.delivered {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                box.delivered = true
                outStatus.pointee = .haveData
                return box.buffer
            }
            guard status != .error, convertError == nil,
                let channelData = converted.floatChannelData?[0],
                converted.frameLength > 0
            else { return }

            let incoming = UnsafeBufferPointer(
                start: channelData, count: Int(converted.frameLength))

            state.withLock { state in
                guard state.running, let encoder = state.encoder else { return }
                callback = state.onPacket
                state.pending.append(contentsOf: incoming)

                var offset = 0
                while state.pending.count - offset >= Self.frameLength {
                    for i in 0..<Self.frameLength {
                        state.frameScratch[i] = state.pending[offset + i]
                    }
                    offset += Self.frameLength
                    let ptsUs = state.frameIndex * Self.frameDurationUs
                    state.frameIndex += 1
                    if let opus = try? encoder.encode(interleavedPCM: state.frameScratch),
                        let packet = try? AudioPacket(
                            ptsUs: ptsUs,
                            samples: Self.frameSamples,
                            channels: .mono,
                            opus: opus)
                    {
                        emitted.append(packet)
                    }
                }
                if offset > 0 {
                    state.pending.removeFirst(offset)
                }
            }
        }

        if let callback {
            for packet in emitted {
                callback(packet)
            }
        }
    }
}
