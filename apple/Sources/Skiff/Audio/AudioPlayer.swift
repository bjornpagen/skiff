@preconcurrency import AVFoundation
import Dispatch
import Foundation
import SkiffWire
import Synchronization

/// Internal render-graph seam so production drives real `AVAudioEngine` while unit tests
/// exercise full silence-gating, Opus decode, and `AudioSessionCoordinator` transitions
/// without emitting audio or requiring output hardware.
protocol AudioPlayerBackend: AnyObject, Sendable {
    var isRunning: Bool { get }
    var configurationChangeObject: AnyObject? { get }
    func start(
        render: @escaping @Sendable (
            UnsafeMutablePointer<Float>, UnsafeMutablePointer<Float>, Int
        ) -> Void
    ) throws
    func stop()
}

private final class AVAudioEngineBackend: AudioPlayerBackend, @unchecked Sendable {
    private let engine = AVAudioEngine()
    private var sourceNode: AVAudioSourceNode?

    var isRunning: Bool { engine.isRunning }
    var configurationChangeObject: AnyObject? { engine }

    func start(
        render: @escaping @Sendable (
            UnsafeMutablePointer<Float>, UnsafeMutablePointer<Float>, Int
        ) -> Void
    ) throws {
        guard
            let format = AVAudioFormat(
                commonFormat: .pcmFormatFloat32,
                sampleRate: OpusFormat.sampleRate,
                channels: 2,
                interleaved: false)
        else {
            throw OpusCodecError.emptyOutput
        }

        if engine.isRunning {
            engine.stop()
        }
        if let existing = sourceNode {
            engine.detach(existing)
            sourceNode = nil
        }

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
            render(left, right, Int(frameCount))
            return noErr
        }

        sourceNode = node
        engine.attach(node)
        engine.connect(node, to: engine.mainMixerNode, format: format)
        engine.prepare()
        do {
            try engine.start()
        } catch {
            engine.detach(node)
            sourceNode = nil
            throw error
        }
    }

    func stop() {
        if engine.isRunning {
            engine.stop()
        }
        if let node = sourceNode {
            engine.detach(node)
            sourceNode = nil
        }
    }
}

/// Native macOS & iOS/iPadOS 48 kHz Opus audio player backed by `AVAudioEngine`,
/// `AVAudioSourceNode`, `OpusDecoder`, and lock-free `AudioRingBuffer`.
///
/// Decodes incoming `AudioPacket`s asynchronously on a dedicated serial queue so `Driver`
/// never blocks on audio decoding or Core Audio startup. Playback is **silence-gated**:
/// `AVAudioEngine` and `AVAudioSession` stay completely idle while receiving PipeWire silence,
/// wake instantaneously on the first audible packet (`|sample| > silenceThreshold`), and return
/// to idle automatically after `silenceHoldFrames` (2.0 s) of continuous silence so dictation
/// tools such as Wispr Flow never fight an idle 48 kHz audio session.
public final class AudioPlayer: AudioOutput, @unchecked Sendable {
    /// 2 × 10 ms packets (20 ms at 48 kHz) pre-buffer prevents startup/underrun clicks.
    public static let prebufferFrames = 960
    /// Trim oldest audio down to 40 ms if drift ever exceeds 120 ms.
    public static let maxLatencyFrames = 5_760
    public static let targetLatencyFrames = 1_920
    /// Peak sample magnitude below which decoded PCM is treated as silence (~-80 dBFS).
    public static let silenceThreshold: Float = 1e-4
    /// Consecutive silent frames (2.0 s at 48 kHz) before sleeping Core Audio & `AVAudioSession`.
    public static let silenceHoldFrames = 96_000
    /// Caps pending packets on the async decode queue to keep latency strictly bounded.
    private static let maxQueuedPackets = 12
    private static let silenceHoldDuration = Duration.seconds(
        Double(silenceHoldFrames) / OpusFormat.sampleRate)

    private struct DecoderState {
        var decoder: OpusDecoder?
        var channels: AudioChannels?
        var samples: AudioSamples?
        var scratch: [Float] = []
        var stereoScratch: [Float] = []
    }

    /// Silence-gated engine lifecycle: `AVAudioEngine` and `AudioSessionCoordinator` player mode
    /// are active if and only if in `.playing`, making active Core Audio while muted or silent
    /// unrepresentable.
    private enum PlaybackActivity {
        case muted
        case silenceGated
        case playing(trailingSilentFrames: Int, lastAudible: ContinuousClock.Instant)

        var isPlaying: Bool {
            if case .playing = self { true } else { false }
        }

        var isMuted: Bool {
            if case .muted = self { true } else { false }
        }
    }

    private struct EngineState {
        let backend: any AudioPlayerBackend
        var activity: PlaybackActivity = .silenceGated
        var interrupted = false
        var activeSessionID: UInt64?
        var nextIdleGeneration: UInt64 = 0
        var activeIdleGeneration: UInt64?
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
    private let engineState: Mutex<EngineState>
    private let session: AudioSessionCoordinator
    private struct ObserverBox: @unchecked Sendable {
        let token: NSObjectProtocol
    }

    private let observers = Mutex<[ObserverBox]>([])

    public convenience init(session: AudioSessionCoordinator = .shared) {
        self.init(session: session, backend: AVAudioEngineBackend())
    }

    init(session: AudioSessionCoordinator, backend: any AudioPlayerBackend) {
        self.session = session
        self.engineState = Mutex(EngineState(backend: backend))
        installObservers(configurationChangeObject: backend.configurationChangeObject)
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

    /// Tags subsequent playback with `id`, resets any prior playback to idle, and clears stale
    /// decoder state.
    public func beginSession(id: UInt64) {
        let shouldDeactivate = engineState.withLock { eng -> Bool in
            eng.activeSessionID = id
            let wasPlaying = eng.activity.isPlaying
            if wasPlaying {
                stopEngineLocked(&eng)
                eng.activity = .silenceGated
            }
            ring.reset()
            primingFlag.atomic.store(true, ordering: .releasing)
            return wasPlaying
        }
        if shouldDeactivate {
            session.deactivatePlayer()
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
    /// Unmuting arms the silence gate without activating Core Audio until audible samples arrive.
    public func setMuted(_ muted: Bool) {
        let shouldDeactivate = engineState.withLock { eng -> Bool in
            if muted {
                let wasPlaying = eng.activity.isPlaying
                stopEngineLocked(&eng)
                ring.reset()
                primingFlag.atomic.store(true, ordering: .releasing)
                eng.activity = .muted
                return wasPlaying
            }
            if case .muted = eng.activity {
                eng.activity = .silenceGated
            }
            return false
        }
        if shouldDeactivate {
            session.deactivatePlayer()
        }
    }

    /// Arms playback if not muted. Core Audio stays silence-gated until audible samples arrive.
    public func start() throws {}

    /// Stops playback *before* resetting buffered audio, then releases `AVAudioSession` if active.
    public func stop() {
        let shouldDeactivate = engineState.withLock { eng -> Bool in
            let wasPlaying = eng.activity.isPlaying
            stopEngineLocked(&eng)
            ring.reset()
            primingFlag.atomic.store(true, ordering: .releasing)
            if wasPlaying {
                eng.activity = .silenceGated
            }
            return wasPlaying
        }
        if shouldDeactivate {
            session.deactivatePlayer()
        }
    }

    /// Non-blocking `AudioOutput` entry point: dispatches Opus decode + silence-gated ring enqueue
    /// to the serial audio decode queue so `Driver` never stalls on audio I/O or codec startup.
    public func play(_ packet: AudioPacket) async {
        enqueue(packet, sessionID: nil)
    }

    /// Enqueues `packet` onto the serial decode worker (dropping immediately if muted, interrupted,
    /// mismatched session, or backpressured).
    public func enqueue(_ packet: AudioPacket, sessionID: UInt64? = nil) {
        let accepted = engineState.withLock { eng -> Bool in
            guard !eng.interrupted, !eng.activity.isMuted else { return false }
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

    /// Synchronously decodes and processes `packet` on the serial decode queue (for unit tests).
    func processSync(_ packet: AudioPacket, sessionID: UInt64? = nil) {
        decodeQueue.sync {
            decodeAndPush(packet, sessionID: sessionID)
        }
    }

    /// Waits for all queued decode/recovery operations to finish (for unit tests).
    func drainDecodeQueue() {
        decodeQueue.sync {}
    }

    // MARK: Private (`decodeQueue` and `engineState` lock helpers)

    static func hasAudibleSample(_ samples: UnsafeBufferPointer<Float>) -> Bool {
        for sample in samples {
            if sample.isFinite, abs(sample) > silenceThreshold {
                return true
            }
        }
        return false
    }

    private func decodeAndPush(_ packet: AudioPacket, sessionID: UInt64?) {
        let allowed = engineState.withLock { eng -> Bool in
            guard !eng.interrupted, !eng.activity.isMuted else { return false }
            if let sessionID, eng.activeSessionID != sessionID { return false }
            return true
        }
        guard allowed else { return }

        var shouldDeactivate = false
        var scheduleIdleAfter: Duration?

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

            let decodedFrames: Int
            do {
                decodedFrames = try decoder.decode(packet.opus, into: &state.scratch)
            } catch {
                // Drop corrupted packet and rebuild decoder on next packet.
                state.decoder = nil
                return
            }
            guard decodedFrames > 0 else { return }

            let sampleCount = decodedFrames * packet.channels.count
            let audible = state.scratch.withUnsafeBufferPointer { buf -> Bool in
                guard let base = buf.baseAddress else { return false }
                return Self.hasAudibleSample(UnsafeBufferPointer(start: base, count: sampleCount))
            }

            // Lock ordering is strictly decoderState -> engineState so scratch buffers can be
            // written to the lock-free ring without copying or TOCTOU against stop/mute.
            engineState.withLock { eng in
                guard !eng.interrupted, !eng.activity.isMuted else { return }
                if let sessionID, eng.activeSessionID != sessionID { return }

                switch (eng.activity, audible) {
                case (.muted, _):
                    return
                case (.silenceGated, false):
                    // Still silent: keep Core Audio stopped and AVAudioSession inactive.
                    return
                case (.silenceGated, true):
                    do {
                        try startEngineLocked(&eng, alreadyActivated: false)
                    } catch {
                        return
                    }
                    writeStereoSamples(
                        from: &state,
                        channels: packet.channels,
                        decodedFrames: decodedFrames)
                    eng.activity = .playing(
                        trailingSilentFrames: 0, lastAudible: ContinuousClock.now)
                    scheduleIdleAfter = Self.silenceHoldDuration
                case (.playing, true):
                    if !eng.backend.isRunning {
                        do {
                            try startEngineLocked(&eng, alreadyActivated: true)
                        } catch {
                            return
                        }
                    }
                    writeStereoSamples(
                        from: &state,
                        channels: packet.channels,
                        decodedFrames: decodedFrames)
                    eng.activity = .playing(
                        trailingSilentFrames: 0, lastAudible: ContinuousClock.now)
                    if eng.activeIdleGeneration == nil {
                        scheduleIdleAfter = Self.silenceHoldDuration
                    }
                case (.playing(let silentFrames, let lastAudible), false):
                    let nextSilent = silentFrames + decodedFrames
                    if nextSilent >= Self.silenceHoldFrames {
                        stopEngineLocked(&eng)
                        ring.reset()
                        primingFlag.atomic.store(true, ordering: .releasing)
                        eng.activity = .silenceGated
                        shouldDeactivate = true
                    } else {
                        writeStereoSamples(
                            from: &state,
                            channels: packet.channels,
                            decodedFrames: decodedFrames)
                        eng.activity = .playing(
                            trailingSilentFrames: nextSilent, lastAudible: lastAudible)
                    }
                }
            }
        }

        if shouldDeactivate {
            session.deactivatePlayer()
        } else if let delay = scheduleIdleAfter {
            armIdleCheck(after: delay)
        }
    }

    private func writeStereoSamples(
        from state: inout DecoderState,
        channels: AudioChannels,
        decodedFrames: Int
    ) {
        let stereoCount = decodedFrames * 2
        switch channels {
        case .stereo:
            state.scratch.withUnsafeBufferPointer { buf in
                guard let base = buf.baseAddress else { return }
                ring.write(UnsafeBufferPointer(start: base, count: stereoCount))
            }
        case .mono:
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
    }

    private func startEngineLocked(
        _ eng: inout EngineState,
        alreadyActivated: Bool
    ) throws {
        if alreadyActivated && eng.backend.isRunning { return }

        if !alreadyActivated {
            try session.activatePlayer()
        }

        primingFlag.atomic.store(true, ordering: .releasing)
        let ringBuffer = ring
        let primingBox = primingFlag
        let prebuffer = Self.prebufferFrames
        let maxLatency = Self.maxLatencyFrames
        let targetLatency = Self.targetLatencyFrames

        do {
            try eng.backend.start { left, right, frameCount in
                var isPriming = primingBox.atomic.load(ordering: .acquiring)
                ringBuffer.readDeinterleavedStereoPaced(
                    left: left,
                    right: right,
                    frameCount: frameCount,
                    priming: &isPriming,
                    prebufferFrames: prebuffer,
                    maxLatencyFrames: maxLatency,
                    targetLatencyFrames: targetLatency)
                primingBox.atomic.store(isPriming, ordering: .releasing)
            }
        } catch {
            stopEngineLocked(&eng)
            if alreadyActivated {
                ring.reset()
                primingFlag.atomic.store(true, ordering: .releasing)
                eng.activity = .silenceGated
            }
            session.deactivatePlayer()
            throw error
        }
    }

    private func stopEngineLocked(_ eng: inout EngineState) {
        eng.activeIdleGeneration = nil
        eng.backend.stop()
    }

    /// Fallback silence timer if the remote host stops sending audio packets altogether after a
    /// sound (so Core Audio still sleeps once the ring drains and the 2.0 s silence window elapses).
    private func armIdleCheck(after delay: Duration) {
        let generation: UInt64? = engineState.withLock { eng in
            guard case .playing = eng.activity else { return nil }
            eng.nextIdleGeneration &+= 1
            let gen = eng.nextIdleGeneration
            eng.activeIdleGeneration = gen
            return gen
        }
        guard let generation else { return }
        let seconds = Double(delay.components.seconds) + Double(delay.components.attoseconds) * 1e-18
        decodeQueue.asyncAfter(deadline: .now() + max(0.05, seconds)) { [weak self] in
            self?.checkIdleSilence(generation: generation)
        }
    }

    private func checkIdleSilence(generation: UInt64) {
        var shouldDeactivate = false
        var rescheduleAfter: Duration?

        engineState.withLock { eng in
            guard eng.activeIdleGeneration == generation else { return }
            eng.activeIdleGeneration = nil
            guard case .playing(_, let lastAudible) = eng.activity else { return }
            let elapsed = ContinuousClock.now - lastAudible
            if elapsed >= Self.silenceHoldDuration && ring.availableToRead == 0 {
                stopEngineLocked(&eng)
                ring.reset()
                primingFlag.atomic.store(true, ordering: .releasing)
                eng.activity = .silenceGated
                shouldDeactivate = true
            } else if elapsed >= Self.silenceHoldDuration {
                rescheduleAfter = .milliseconds(100)
            } else {
                rescheduleAfter = Self.silenceHoldDuration - elapsed
            }
        }

        if shouldDeactivate {
            session.deactivatePlayer()
        } else if let delay = rescheduleAfter {
            armIdleCheck(after: delay)
        }
    }

    // MARK: System audio interruption & route / configuration-change recovery

    private func installObservers(configurationChangeObject: AnyObject?) {
        let center = NotificationCenter.default
        var installed: [ObserverBox] = []

        if let engineObject = configurationChangeObject {
            installed.append(
                ObserverBox(
                    token: center.addObserver(
                        forName: .AVAudioEngineConfigurationChange,
                        object: engineObject,
                        queue: nil
                    ) { [weak self] _ in
                        self?.scheduleRecovery()
                    }))
        }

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
                let shouldDeactivate = engineState.withLock { eng -> Bool in
                    eng.interrupted = true
                    let wasPlaying = eng.activity.isPlaying
                    if wasPlaying {
                        stopEngineLocked(&eng)
                        ring.reset()
                        primingFlag.atomic.store(true, ordering: .releasing)
                        eng.activity = .silenceGated
                    }
                    return wasPlaying
                }
                if shouldDeactivate {
                    session.deactivatePlayer()
                }
            case .ended:
                engineState.withLock { eng in
                    eng.interrupted = false
                }
                // Remain silence-gated until a real audible packet arrives so dictation /
                // background sessions never get stepped on after an interruption ends.
            @unknown default:
                break
            }
        }
    #endif

    /// Recovers the audio engine after a route or configuration change strictly when actively
    /// playing audible audio — never wakes Core Audio when silence-gated, muted, or interrupted.
    func scheduleRecovery() {
        decodeQueue.async { [weak self] in
            guard let self else { return }
            self.engineState.withLock { eng in
                guard !eng.interrupted, case .playing = eng.activity else { return }
                guard !eng.backend.isRunning else { return }
                try? self.startEngineLocked(&eng, alreadyActivated: true)
            }
        }
    }
}
