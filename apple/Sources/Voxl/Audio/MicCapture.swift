@preconcurrency import AVFoundation
import Foundation
import Synchronization
import VoxlWire

/// Native macOS & iOS/iPadOS microphone capture producing 48 kHz mono 960-sample (20 ms)
/// Opus `AudioPacket`s for `Up.micPacket`.
///
/// Resamples hardware microphone input via `AVAudioConverter`, buffers exact 960-sample
/// frames, and encodes through `OpusEncoder` on a dedicated capture state lock.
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
        var frameIndex: UInt64 = 0
        var onPacket: (@Sendable (AudioPacket) -> Void)?
    }

    private let state = Mutex(CaptureState())
    private let engine = AVAudioEngine()

    public init() {}

    deinit {
        stop()
    }

    public var isRunning: Bool {
        state.withLock { $0.running }
    }

    /// Starts microphone capture, invoking `onPacket` for each encoded 20 ms mono Opus packet.
    public func start(onPacket: @escaping @Sendable (AudioPacket) -> Void) throws {
        if isRunning { return }

        #if os(iOS)
            try configureCaptureSession()
        #endif

        let encoder: OpusEncoder
        do throws(OpusCodecError) {
            encoder = try OpusEncoder(channels: .mono, samples: Self.frameSamples)
        } catch {
            throw Fault.codec(error)
        }

        let inputNode = engine.inputNode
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

        state.withLock { state in
            state.encoder = encoder
            state.pending.removeAll(keepingCapacity: true)
            state.pending.reserveCapacity(Self.frameLength * 4)
            state.frameIndex = 0
            state.onPacket = onPacket
            state.running = true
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

        engine.prepare()
        do {
            try engine.start()
        } catch {
            stop()
            throw error
        }
    }

    /// Stops microphone capture and tears down the input tap cleanly.
    public func stop() {
        let wasRunning = state.withLock { state -> Bool in
            let prev = state.running
            state.running = false
            state.encoder = nil
            state.pending.removeAll(keepingCapacity: false)
            state.onPacket = nil
            return prev
        }
        if wasRunning {
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
        }
    }

    private func processTap(
        buffer: AVAudioPCMBuffer,
        converter: AVAudioConverter,
        targetFormat: AVAudioFormat,
        sampleRateRatio: Double
    ) {
        let outCapacity = AVAudioFrameCount(
            max(Self.frameLength, Int(ceil(Double(buffer.frameLength) * sampleRateRatio)) + 64))
        guard let converted = AVAudioPCMBuffer(
            pcmFormat: targetFormat, frameCapacity: outCapacity)
        else { return }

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

        let incoming = UnsafeBufferPointer(start: channelData, count: Int(converted.frameLength))
        var emitted: [AudioPacket] = []
        var callback: (@Sendable (AudioPacket) -> Void)?

        state.withLock { state in
            guard state.running, let encoder = state.encoder else { return }
            callback = state.onPacket
            state.pending.append(contentsOf: incoming)

            var offset = 0
            while state.pending.count - offset >= Self.frameLength {
                let frameSlice = Array(state.pending[offset..<(offset + Self.frameLength)])
                offset += Self.frameLength
                let ptsUs = state.frameIndex * Self.frameDurationUs
                state.frameIndex += 1
                if let opus = try? encoder.encode(interleavedPCM: frameSlice),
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

        if let callback {
            for packet in emitted {
                callback(packet)
            }
        }
    }

    #if os(iOS)
        private func configureCaptureSession() throws {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(
                .playAndRecord,
                mode: .voiceChat,
                options: [.defaultToSpeaker, .allowBluetoothHFP])
            try session.setPreferredSampleRate(OpusFormat.sampleRate)
            try session.setPreferredIOBufferDuration(0.02)
            try session.setActive(true)
        }
    #endif
}
