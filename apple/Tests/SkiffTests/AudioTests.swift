import Foundation
import Testing

@testable import Skiff
@testable import SkiffWire

@Suite struct AudioTests {
    /// Generates interleaved 48 kHz Float32 sine wave samples across `frameCount` frames.
    private static func sineWave(
        channels: AudioChannels,
        startFrame: Int,
        frameCount: Int
    ) -> [Float] {
        var pcm = [Float](repeating: 0, count: frameCount * channels.count)
        let sampleRate = OpusFormat.sampleRate
        for i in 0..<frameCount {
            let t = Double(startFrame + i) / sampleRate
            let left = Float(0.5 * sin(2.0 * .pi * 440.0 * t))
            switch channels {
            case .mono:
                pcm[i] = left
            case .stereo:
                let right = Float(0.5 * sin(2.0 * .pi * 660.0 * t))
                pcm[i * 2] = left
                pcm[i * 2 + 1] = right
            }
        }
        return pcm
    }

    private static func rms(_ samples: [Float]) -> Float {
        guard !samples.isEmpty else { return 0 }
        let sumSq = samples.reduce(0.0) { $0 + Double($1) * Double($1) }
        return Float(sqrt(sumSq / Double(samples.count)))
    }

    @Test func realAudioToolboxOpusRoundTripMonoAndStereo480And960() throws {
        let configs: [(AudioChannels, AudioSamples)] = [
            (.mono, .ms10),     // 480 samples
            (.mono, .ms20),     // 960 samples (microphone)
            (.stereo, .ms10),   // 480 samples (desktop playback)
            (.stereo, .ms20),   // 960 samples
        ]

        for (channels, samples) in configs {
            let encoder = try OpusEncoder(channels: channels, samples: samples)
            let decoder = try OpusDecoder(channels: channels, samples: samples)
            let frameLen = Int(samples.count)

            var totalEncodedBytes = 0
            var decodedFrames: [[Float]] = []

            // Encode and decode 10 consecutive frames (~100-200 ms) so Opus lookahead settles.
            for frameIndex in 0..<10 {
                let inputPCM = Self.sineWave(
                    channels: channels,
                    startFrame: frameIndex * frameLen,
                    frameCount: frameLen)
                let opusBytes = try encoder.encode(interleavedPCM: inputPCM)
                #expect(!opusBytes.isEmpty)
                #expect(opusBytes.count <= AudioPacket.maxOpusBytes)
                totalEncodedBytes += opusBytes.count

                // Round-trip through SkiffWire AudioPacket + Down.audio / Up.micPacket!
                let packet = try AudioPacket(
                    ptsUs: UInt64(frameIndex) * UInt64(frameLen) * 1_000_000 / 48_000,
                    samples: samples,
                    channels: channels,
                    opus: opusBytes)
                let downEncoded = Down.audio(packet).encode()
                guard case .audio(let downPacket) = try Down.decode(downEncoded) else {
                    Issue.record("expected Down.audio")
                    continue
                }
                #expect(downPacket == packet)

                let upEncoded = Up.micPacket(packet).encode()
                guard case .micPacket(let upPacket) = try Up.decode(upEncoded) else {
                    Issue.record("expected Up.micPacket")
                    continue
                }
                #expect(upPacket == packet)

                let decodedPCM = try decoder.decode(downPacket.opus)
                let decodedFrameCount = decodedPCM.count / channels.count
                #expect(decodedPCM.count == decodedFrameCount * channels.count)
                if frameIndex == 0 {
                    // Apple AudioToolbox's Opus decoder trims the initial 2.5 ms (120-frame)
                    // algorithmic priming delay on the first packet.
                    #expect(decodedFrameCount > 0 && decodedFrameCount <= frameLen)
                } else {
                    #expect(decodedFrameCount == frameLen)
                }
                #expect(decodedPCM.allSatisfy { $0.isFinite })
                decodedFrames.append(decodedPCM)
            }

            // Encoded Opus should achieve strong compression vs raw Float32 PCM.
            let rawPCMBytes = 10 * frameLen * channels.count * MemoryLayout<Float>.size
            #expect(totalEncodedBytes < rawPCMBytes / 4)

            // Steady-state decoded sine wave (frames 3..9) should closely match 0.5-amp sine RMS (~0.353).
            let steady = decodedFrames.dropFirst(3).flatMap { $0 }
            let level = Self.rms(steady)
            #expect(
                level > 0.20 && level < 0.50,
                "(\(channels), \(samples)) decoded RMS out of range: \(level)")
        }
    }

    @Test func opusEncoderRejectsWrongSampleCount() throws {
        let encoder = try OpusEncoder(channels: .mono, samples: .ms20)
        #expect(throws: OpusCodecError.invalidInputSampleCount(expected: 960, got: 100)) {
            _ = try encoder.encode(interleavedPCM: [Float](repeating: 0, count: 100))
        }
    }

    @Test func audioRingBufferWrapAroundDeinterleaveAndUnderrunZeroFill() {
        let ring = AudioRingBuffer(minimumCapacity: 16)
        #expect(ring.capacity == 16)
        #expect(ring.availableToRead == 0)
        #expect(ring.availableToWrite == 16)

        // Write 10 stereo-interleaved samples (5 stereo frames).
        let first: [Float] = [1, -1, 2, -2, 3, -3, 4, -4, 5, -5]
        #expect(ring.write(first) == 10)
        #expect(ring.availableToRead == 10)

        // Read 3 stereo frames deinterleaved.
        var left = [Float](repeating: 99, count: 4)
        var right = [Float](repeating: 99, count: 4)
        let got1 = left.withUnsafeMutableBufferPointer { lBuf in
            right.withUnsafeMutableBufferPointer { rBuf in
                ring.readDeinterleavedStereo(
                    left: lBuf.baseAddress!, right: rBuf.baseAddress!, frameCount: 3)
            }
        }
        #expect(got1 == 3)
        #expect(Array(left.prefix(3)) == [1, 2, 3])
        #expect(Array(right.prefix(3)) == [-1, -2, -3])

        // Write 12 more samples across wrap boundary (total 4 + 12 = 16, exact capacity).
        let second: [Float] = [6, -6, 7, -7, 8, -8, 9, -9, 10, -10, 11, -11]
        #expect(ring.write(second) == 12)
        #expect(ring.availableToRead == 16)
        #expect(ring.availableToWrite == 0)

        // Overflow drops cleanly without corrupting buffered samples.
        #expect(ring.write([99, 99]) == 0)

        // Read 10 stereo frames (8 buffered + 2 underrun frames zero-filled).
        var outL = [Float](repeating: 77, count: 10)
        var outR = [Float](repeating: 77, count: 10)
        let got2 = outL.withUnsafeMutableBufferPointer { lBuf in
            outR.withUnsafeMutableBufferPointer { rBuf in
                ring.readDeinterleavedStereo(
                    left: lBuf.baseAddress!, right: rBuf.baseAddress!, frameCount: 10)
            }
        }
        #expect(got2 == 8)
        #expect(outL == [4, 5, 6, 7, 8, 9, 10, 11, 0, 0])
        #expect(outR == [-4, -5, -6, -7, -8, -9, -10, -11, 0, 0])
    }

    @Test func audioRingBufferConcurrentSPSCTransfersExactStream() async {
        let ring = AudioRingBuffer(minimumCapacity: 1024)
        let total = 20_000

        let producer = Task.detached {
            var sent = 0
            var chunk = [Float](repeating: 0, count: 64)
            while sent < total {
                let count = min(chunk.count, total - sent)
                for i in 0..<count {
                    chunk[i] = Float(sent + i)
                }
                let wrote = chunk.withUnsafeBufferPointer { buf in
                    ring.write(UnsafeBufferPointer(start: buf.baseAddress, count: count))
                }
                sent += wrote
                if wrote == 0 {
                    await Task.yield()
                }
            }
        }

        let consumer = Task.detached { () -> Bool in
            var received = 0
            var out = [Float](repeating: 0, count: 48)
            while received < total {
                let avail = ring.availableToRead
                if avail == 0 {
                    await Task.yield()
                    continue
                }
                let want = min(out.count, avail)
                let got = out.withUnsafeMutableBufferPointer { buf in
                    ring.read(into: UnsafeMutableBufferPointer(start: buf.baseAddress, count: want))
                }
                for i in 0..<got {
                    if out[i] != Float(received + i) { return false }
                }
                received += got
            }
            return true
        }

        await producer.value
        let ok = await consumer.value
        #expect(ok)
    }

    @Test func audioSessionModeAndCoordinatorSerializeTransitionsAndDeactivateWhenIdle() throws {
        #expect(AudioSessionMode(playerRunning: false, micRunning: false) == .inactive)
        #expect(AudioSessionMode(playerRunning: true, micRunning: false) == .playback)
        #expect(AudioSessionMode(playerRunning: false, micRunning: true) == .playAndRecord)
        #expect(AudioSessionMode(playerRunning: true, micRunning: true) == .playAndRecord)

        final class Log: @unchecked Sendable {
            var modes: [AudioSessionMode] = []
            var shouldFail = false
        }
        struct Boom: Error {}

        let log = Log()
        let coord = AudioSessionCoordinator { mode in
            if log.shouldFail { throw Boom() }
            log.modes.append(mode)
        }

        #expect(coord.mode == .inactive)

        // inactive -> playback -> playAndRecord -> playback -> inactive
        try coord.activatePlayer()
        #expect(coord.mode == .playback)
        // Redundant activation does not reapply.
        try coord.activatePlayer()

        try coord.activateMic()
        #expect(coord.mode == .playAndRecord)

        coord.deactivateMic()
        #expect(coord.mode == .playback)

        coord.deactivatePlayer()
        #expect(coord.mode == .inactive)
        // Redundant deactivation does not reapply.
        coord.deactivatePlayer()

        // Mic-only path: inactive -> playAndRecord -> inactive.
        try coord.activateMic()
        #expect(coord.mode == .playAndRecord)
        coord.deactivateMic()
        #expect(coord.mode == .inactive)

        #expect(log.modes == [
            .playback,
            .playAndRecord,
            .playback,
            .inactive,
            .playAndRecord,
            .inactive,
        ])

        // Activation failure leaves coordinator cleanly in .inactive.
        log.shouldFail = true
        #expect(throws: Boom.self) {
            try coord.activatePlayer()
        }
        #expect(coord.mode == .inactive)
    }

    @Test func audioRingBufferPacedPrebuffersTrimsOverrunAndReprimesOnUnderrun() {
        let ring = AudioRingBuffer(minimumCapacity: 64)
        var priming = true
        var outL = [Float](repeating: 99, count: 4)
        var outR = [Float](repeating: 99, count: 4)

        // Write 3 stereo frames (< prebufferFrames=4) -> outputs silence and remains priming.
        #expect(ring.write([1, -1, 2, -2, 3, -3]) == 6)
        let got0 = outL.withUnsafeMutableBufferPointer { l in
            outR.withUnsafeMutableBufferPointer { r in
                ring.readDeinterleavedStereoPaced(
                    left: l.baseAddress!,
                    right: r.baseAddress!,
                    frameCount: 2,
                    priming: &priming,
                    prebufferFrames: 4,
                    maxLatencyFrames: 8,
                    targetLatencyFrames: 4)
            }
        }
        #expect(got0 == 0)
        #expect(priming)
        #expect(Array(outL.prefix(2)) == [0, 0])
        #expect(Array(outR.prefix(2)) == [0, 0])

        // Write 1 more frame -> reaches 4 frames == prebufferFrames -> plays immediately!
        #expect(ring.write([4, -4]) == 2)
        let got1 = outL.withUnsafeMutableBufferPointer { l in
            outR.withUnsafeMutableBufferPointer { r in
                ring.readDeinterleavedStereoPaced(
                    left: l.baseAddress!,
                    right: r.baseAddress!,
                    frameCount: 2,
                    priming: &priming,
                    prebufferFrames: 4,
                    maxLatencyFrames: 8,
                    targetLatencyFrames: 4)
            }
        }
        #expect(got1 == 2)
        #expect(!priming)
        #expect(Array(outL.prefix(2)) == [1, 2])
        #expect(Array(outR.prefix(2)) == [-1, -2])

        // Push 10 more frames (total 12 buffered > maxLatencyFrames=8):
        // trims oldest 8 frames down to targetLatencyFrames=4 (frames 11..14) before reading!
        var burst: [Float] = []
        for f in 5...14 {
            burst.append(Float(f))
            burst.append(Float(-f))
        }
        #expect(ring.write(burst) == 20)
        let got2 = outL.withUnsafeMutableBufferPointer { l in
            outR.withUnsafeMutableBufferPointer { r in
                ring.readDeinterleavedStereoPaced(
                    left: l.baseAddress!,
                    right: r.baseAddress!,
                    frameCount: 2,
                    priming: &priming,
                    prebufferFrames: 4,
                    maxLatencyFrames: 8,
                    targetLatencyFrames: 4)
            }
        }
        #expect(got2 == 2)
        #expect(!priming)
        #expect(Array(outL.prefix(2)) == [11, 12])
        #expect(Array(outR.prefix(2)) == [-11, -12])

        // Reading 4 frames when only 2 remain zero-fills tail and re-arms priming!
        let got3 = outL.withUnsafeMutableBufferPointer { l in
            outR.withUnsafeMutableBufferPointer { r in
                ring.readDeinterleavedStereoPaced(
                    left: l.baseAddress!,
                    right: r.baseAddress!,
                    frameCount: 4,
                    priming: &priming,
                    prebufferFrames: 4,
                    maxLatencyFrames: 8,
                    targetLatencyFrames: 4)
            }
        }
        #expect(got3 == 2)
        #expect(priming)
        #expect(outL == [13, 14, 0, 0])
        #expect(outR == [-13, -14, 0, 0])
    }

    @Test func audioPlayerSessionTaggingAndMutedNonBlockingBehavior() async throws {
        let coord = AudioSessionCoordinator { _ in }
        let player = AudioPlayer(session: coord)
        player.beginSession(id: 1)
        player.setMuted(true)
        let pkt = try AudioPacket(
            ptsUs: 0, samples: .ms10, channels: .stereo, opus: Data([0xFC, 0x00]))
        // Muted & stale-session sinks return immediately without starting AVAudioEngine.
        await player.output(forSession: 1).play(pkt)
        await player.output(forSession: 999).play(pkt)
        #expect(coord.mode == .inactive)
        player.endSession(id: 1)
        #expect(coord.mode == .inactive)
    }

    @Test func audioPlayerSilenceGateKeepsSessionInactiveOnSilenceWakesOnSoundAndSleepsAfterTwoSeconds()
        throws
    {
        final class FakeAudioBackend: AudioPlayerBackend, @unchecked Sendable {
            private let lock = NSLock()
            private var running = false
            private var starts = 0
            private var stops = 0

            var isRunning: Bool {
                lock.withLock { running }
            }

            var startCount: Int {
                lock.withLock { starts }
            }

            var stopCount: Int {
                lock.withLock { stops }
            }

            var configurationChangeObject: AnyObject? { nil }

            func start(
                render: @escaping @Sendable (
                    UnsafeMutablePointer<Float>, UnsafeMutablePointer<Float>, Int
                ) -> Void
            ) throws {
                _ = render
                lock.withLock {
                    running = true
                    starts += 1
                }
            }

            func stop() {
                lock.withLock {
                    if running {
                        running = false
                        stops += 1
                    }
                }
            }

            func simulateEngineDrop() {
                lock.withLock {
                    running = false
                }
            }
        }

        final class ModeLog: @unchecked Sendable {
            private let lock = NSLock()
            private var items: [AudioSessionMode] = []
            func append(_ mode: AudioSessionMode) { lock.withLock { items.append(mode) } }
            var snapshot: [AudioSessionMode] { lock.withLock { items } }
        }

        let log = ModeLog()
        let coord = AudioSessionCoordinator { mode in log.append(mode) }
        let backend = FakeAudioBackend()
        let player = AudioPlayer(session: coord, backend: backend)
        player.beginSession(id: 7)

        let encoder = try OpusEncoder(channels: .stereo, samples: .ms10)
        let frameLen = Int(AudioSamples.ms10.count)  // 480 frames = 10 ms at 48 kHz
        let zeroPCM = [Float](repeating: 0, count: frameLen * 2)
        let subThresholdPCM = [Float](repeating: 4e-5, count: frameLen * 2)
        var ptsIndex: UInt64 = 0

        func makePacket(pcm: [Float]) throws -> AudioPacket {
            let opus = try encoder.encode(interleavedPCM: pcm)
            let packet = try AudioPacket(
                ptsUs: ptsIndex * 10_000,
                samples: .ms10,
                channels: .stereo,
                opus: opus)
            ptsIndex += 1
            return packet
        }

        // 1. Continuous PipeWire silence (zeros & sub-threshold noise) must NEVER activate
        //    AVAudioEngine or AVAudioSession (leaving Wispr Flow completely undisturbed).
        for i in 0..<50 {
            let pcm = i % 2 == 0 ? zeroPCM : subThresholdPCM
            player.processSync(try makePacket(pcm: pcm), sessionID: 7)
        }
        #expect(coord.mode == .inactive)
        #expect(!backend.isRunning)
        #expect(backend.startCount == 0)

        // 2. Route / configuration-change recovery while silence-gated MUST NOT wake Core Audio.
        player.scheduleRecovery()
        player.drainDecodeQueue()
        #expect(coord.mode == .inactive)
        #expect(!backend.isRunning)
        #expect(backend.startCount == 0)

        // 3. First audible packet wakes AVAudioEngine + AVAudioSession (.playback) immediately.
        for f in 0..<5 {
            let pcm = Self.sineWave(channels: .stereo, startFrame: f * frameLen, frameCount: frameLen)
            player.processSync(try makePacket(pcm: pcm), sessionID: 7)
        }
        #expect(coord.mode == .playback)
        #expect(backend.isRunning)
        #expect(backend.startCount == 1)

        // 4. Route/config drop while actively playing DOES recover cleanly.
        backend.simulateEngineDrop()
        player.scheduleRecovery()
        player.drainDecodeQueue()
        #expect(coord.mode == .playback)
        #expect(backend.isRunning)
        #expect(backend.startCount == 2)

        // 5. Less than 2.0 s of silence (1.5 s = 150 packets) keeps playback active;
        //    a fresh audible burst resets the silence window.
        for _ in 0..<150 {
            player.processSync(try makePacket(pcm: zeroPCM), sessionID: 7)
        }
        #expect(coord.mode == .playback)
        #expect(backend.isRunning)

        for f in 0..<3 {
            let pcm = Self.sineWave(channels: .stereo, startFrame: f * frameLen, frameCount: frameLen)
            player.processSync(try makePacket(pcm: pcm), sessionID: 7)
        }
        #expect(coord.mode == .playback)

        // 6. >= 2.0 s (96,000 frames = 200 × 10 ms packets, plus a tiny margin for Opus LPC
        //    ring-down after the sine burst) automatically sleeps Core Audio & returns
        //    AudioSessionCoordinator to .inactive.
        for _ in 0..<180 {
            player.processSync(try makePacket(pcm: zeroPCM), sessionID: 7)
        }
        #expect(coord.mode == .playback)

        for _ in 0..<35 {
            player.processSync(try makePacket(pcm: zeroPCM), sessionID: 7)
        }
        #expect(coord.mode == .inactive)
        #expect(!backend.isRunning)

        // 7. Recovery after returning to silence-gated MUST NOT wake Core Audio.
        player.scheduleRecovery()
        player.drainDecodeQueue()
        #expect(coord.mode == .inactive)
        #expect(!backend.isRunning)
        #expect(backend.startCount == 2)

        // 8. A new audible packet wakes playback again cleanly, and muting deactivates immediately.
        for f in 0..<3 {
            let pcm = Self.sineWave(channels: .stereo, startFrame: f * frameLen, frameCount: frameLen)
            player.processSync(try makePacket(pcm: pcm), sessionID: 7)
        }
        #expect(coord.mode == .playback)
        #expect(backend.isRunning)
        #expect(backend.startCount == 3)

        player.setMuted(true)
        #expect(coord.mode == .inactive)
        #expect(!backend.isRunning)
        #expect(log.snapshot == [.playback, .inactive, .playback, .inactive])
    }
}
