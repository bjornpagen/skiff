@preconcurrency import AVFoundation
import Dispatch
import Foundation
import SkiffWire
import Synchronization

/// Native macOS & iOS/iPadOS 48 kHz Opus audio player backed by `AVAudioEngine`,
/// `AVAudioSourceNode`, `OpusDecoder`, and lock-free `AudioRingBuffer`.
///
/// Decodes incoming `AudioPacket`s asynchronously on a dedicated serial queue so `Driver`
/// never blocks on audio decoding or Core Audio startup. The Core Audio render block reads
/// from `AudioRingBuffer` with zero locks and zero heap allocations, with a 2-packet pre-buffer
/// and SPSC-safe overrun trimming.
public final class AudioPlayer: AudioOutput, @unchecked Sendable {
    /// 2 × 10 ms packets (20 ms at 48 kHz) pre-buffer prevents startup/underrun clicks.
    public static let prebufferFrames = 960
    /// Trim oldest audio down to 40 ms if drift ever exceeds 120 ms.
    public static let maxLatencyFrames = 5_760
    public static let targetLatencyFrames = 1_920
    /// Caps pending packets on the async decode queue to keep latency strictly bounded.
    private static let maxQueuedPackets = 12

    private struct DecoderState {
        var decoder: OpusDecoder?
        var channels: AudioChannels?
        var samples: AudioSamples?
        var scratch: [Float] = []
        var stereoScratch: [Float] = []
    }

    private struct EngineState {
        let engine = AVAudioEngine()
        var sourceNode: AVAudioSourceNode?
        var running = false
        var wantRunning = false
        var muted = false
        var interrupted = false
        var activeSessionID: UInt64?
    }

    private final class PrimingFlag: @unchecked Sendable {
        let atomic = Atomic<Bool>(true)
    }

    /// Session-ID-scoped `AudioOutput` sink so stale packets from a closing session can never
    /// play into a newer session.
    private struct SessionSink: AudioOutput {
        weak var player: AudioPlayer?
        let sessionID: UInt64

        func play(_ packet: AudioPacket) async {
            player?.enqueue(packet, sessionID: sessionID)
        }
    }

    /// 32,768 Float32 samples (~341 ms stereo at 48 kHz) bounds worst-case jitter latency.
    private let ring = AudioRingBuffer(minimumCapacity: 32_768)
    private let primingFlag = PrimingFlag()
    private let decodeQueue = DispatchQueue(label: "skiff.audio.decode", qos: .userInteractive)
    private let queuedPackets = Atomic<Int>(0)
    private let decoderState = Mutex(DecoderState())
    private let engineState = Mutex(EngineState())
    private let session: AudioSessionCoordinator
    private struct ObserverBox: @unchecked Sendable {
        let token: NSObjectProtocol
    }

    private let observers = Mutex<[ObserverBox]>([])

    public init(session: AudioSessionCoordinator = .shared) {
        self.session = session
        installObservers()
    }

    deinit {
        let tokens = observers.withLock { list -> [ObserverBox] in
            let copy = list
            list.removeAll()
            return copy
        }
        for box in tokens {
            NotificationCenter.default.removeObserver(box.token)
        }
        stop()
    }

    /// Tags subsequent playback with `id` and clears any stale decoder state.
    public func beginSession(id: UInt64) {
        engineState.withLock { eng in
            eng.activeSessionID = id
        }
        decoderState.withLock { dec in
            dec.decoder = nil
            dec.channels = nil
            dec.samples = nil
        }
    }

    /// Ends playback for `id` if it is still the active session.
    public func endSession(id: UInt64) {
        let matches = engineState.withLock { eng -> Bool in
            guard eng.activeSessionID == id else { return false }
            eng.activeSessionID = nil
            return true
        }
        if matches {
            stop()
        }
    }

    /// Returns a non-blocking, session-tagged `AudioOutput` sink for `Driver`.
    public func output(forSession id: UInt64) -> any AudioOutput {
        SessionSink(player: self, sessionID: id)
    }

    /// Enables or mutes playback cleanly, stopping Core Audio *before* resetting the ring buffer.
    public func setMuted(_ muted: Bool) {
        let shouldDeactivate = engineState.withLock { eng -> Bool in
            eng.muted = muted
            if muted {
                eng.wantRunning = false
                let wasRunning = stopEngineLocked(&eng)
                ring.reset()
                primingFlag.atomic.store(true, ordering: .releasing)
                return wasRunning
            }
            return false
        }
        if shouldDeactivate {
            session.deactivatePlayer()
        }
    }

    /// Starts the `AVAudioEngine` playback graph if not muted and not already running.
    public func start() throws {
        try engineState.withLock { eng in
            guard !eng.muted else { return }
            eng.wantRunning = true
            guard !eng.interrupted else { return }
            try startEngineLocked(&eng)
        }
    }

    /// Stops playback *before* resetting buffered audio, then releases `AVAudioSession` if idle.
    public func stop() {
        let wasRunning = engineState.withLock { eng -> Bool in
            eng.wantRunning = false
            let prev = stopEngineLocked(&eng)
            ring.reset()
            primingFlag.atomic.store(true, ordering: .releasing)
            return prev
        }
        if wasRunning {
            session.deactivatePlayer()
        }
    }

    /// Non-blocking `AudioOutput` entry point: dispatches Opus decode + ring enqueue to the
    /// serial audio decode queue so `Driver` never stalls waiting on audio I/O or codec startup.
    public func play(_ packet: AudioPacket) async {
        enqueue(packet, sessionID: nil)
    }

    /// Synchronously decodes and enqueues `packet` on the caller's thread (used by unit tests
    /// and internal serial decode worker).
    public func enqueue(_ packet: AudioPacket, sessionID: UInt64? = nil) {
        let accepted = engineState.withLock { eng -> Bool in
            guard !eng.muted, !eng.interrupted else { return false }
            if let sessionID, eng.activeSessionID != sessionID { return false }
            return true
        }
        guard accepted else { return }

        let prev = queuedPackets.wrappingAdd(1, ordering: .relaxed).oldValue
        if prev >= Self.maxQueuedPackets {
            queuedPackets.wrappingSubtract(1, ordering: .relaxed)
            return
        }

        decodeQueue.async { [weak self] in
            guard let self else { return }
            defer { self.queuedPackets.wrappingSubtract(1, ordering: .relaxed) }
            self.decodeAndPush(packet, sessionID: sessionID)
        }
    }

    // MARK: Private (`decodeQueue` and `engineState` lock helpers)

    private func decodeAndPush(_ packet: AudioPacket, sessionID: UInt64?) {
        // Hold `engineState` across muted/session check AND engine start to eliminate TOCTOU.
        let canPlay: Bool = engineState.withLock { eng in
            guard !eng.muted, !eng.interrupted else { return false }
            if let sessionID, eng.activeSessionID != sessionID { return false }
            eng.wantRunning = true
            if !eng.running || !eng.engine.isRunning {
                do {
                    try startEngineLocked(&eng)
                } catch {
                    return false
                }
            }
            return true
        }
        guard canPlay else { return }

        decoderState.withLock { state in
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

    private func startEngineLocked(_ eng: inout EngineState) throws {
        if eng.running && eng.engine.isRunning { return }

        try session.activatePlayer()
        var started = false
        defer {
            if !started && !eng.running {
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

        if eng.engine.isRunning {
            eng.engine.stop()
        }
        if let existing = eng.sourceNode {
            eng.engine.detach(existing)
            eng.sourceNode = nil
        }

        primingFlag.atomic.store(true, ordering: .releasing)
        let ringBuffer = ring
        let primingBox = primingFlag
        let prebuffer = Self.prebufferFrames
        let maxLatency = Self.maxLatencyFrames
        let targetLatency = Self.targetLatencyFrames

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
            var isPriming = primingBox.atomic.load(ordering: .acquiring)
            ringBuffer.readDeinterleavedStereoPaced(
                left: left,
                right: right,
                frameCount: Int(frameCount),
                priming: &isPriming,
                prebufferFrames: prebuffer,
                maxLatencyFrames: maxLatency,
                targetLatencyFrames: targetLatency)
            primingBox.atomic.store(isPriming, ordering: .releasing)
            return noErr
        }

        eng.sourceNode = node
        eng.engine.attach(node)
        eng.engine.connect(node, to: eng.engine.mainMixerNode, format: format)
        eng.engine.prepare()
        try eng.engine.start()
        eng.running = true
        started = true
    }

    private func stopEngineLocked(_ eng: inout EngineState) -> Bool {
        let prev = eng.running
        eng.running = false
        if prev || eng.engine.isRunning {
            eng.engine.stop()
        }
        if let node = eng.sourceNode {
            eng.engine.detach(node)
            eng.sourceNode = nil
        }
        return prev
    }

    // MARK: System audio interruption & route / configuration-change recovery

    private func installObservers() {
        let center = NotificationCenter.default
        let engine = engineState.withLock { $0.engine }
        var installed: [ObserverBox] = []

        installed.append(
            ObserverBox(
                token: center.addObserver(
                    forName: .AVAudioEngineConfigurationChange,
                    object: engine,
                    queue: nil
                ) { [weak self] _ in
                    self?.scheduleRecovery()
                }))

        #if os(iOS)
            installed.append(
                ObserverBox(
                    token: center.addObserver(
                        forName: AVAudioSession.interruptionNotification,
                        object: AVAudioSession.sharedInstance(),
                        queue: nil
                    ) { [weak self] notification in
                        let rawType =
                            notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
                        let type = rawType.flatMap(AVAudioSession.InterruptionType.init(rawValue:))
                        self?.handleInterruption(type)
                    }))

            installed.append(
                ObserverBox(
                    token: center.addObserver(
                        forName: AVAudioSession.routeChangeNotification,
                        object: AVAudioSession.sharedInstance(),
                        queue: nil
                    ) { [weak self] _ in
                        self?.scheduleRecovery()
                    }))
        #endif

        observers.withLock { $0 = installed }
    }

    #if os(iOS)
        private func handleInterruption(_ type: AVAudioSession.InterruptionType?) {
            guard let type else { return }
            switch type {
            case .began:
                engineState.withLock { eng in
                    eng.interrupted = true
                    if eng.engine.isRunning {
                        eng.engine.pause()
                    }
                    eng.running = false
                }
            case .ended:
                engineState.withLock { eng in
                    eng.interrupted = false
                }
                scheduleRecovery()
            @unknown default:
                break
            }
        }
    #endif

    private func scheduleRecovery() {
        decodeQueue.async { [weak self] in
            guard let self else { return }
            self.engineState.withLock { eng in
                guard eng.wantRunning, !eng.muted, !eng.interrupted else { return }
                guard !eng.engine.isRunning else { return }
                try? self.startEngineLocked(&eng)
            }
        }
    }
}
