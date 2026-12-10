import CoreMedia
import Foundation
import Testing

@testable import Skiff
@testable import SkiffVideoToolbox
@testable import SkiffWire

private struct BitsOut {
    var bits: [Bool] = []

    mutating func put(_ value: UInt32, _ count: Int) {
        for bit in (0..<count).reversed() { bits.append((value >> UInt32(bit)) & 1 == 1) }
    }

    mutating func put(_ flag: Bool) {
        bits.append(flag)
    }

    var bytes: [UInt8] {
        var all = bits + [true]
        while all.count % 8 != 0 { all.append(false) }
        return stride(from: 0, to: all.count, by: 8).map { at in
            all[at..<(at + 8)].reduce(0) { ($0 << 1) | ($1 ? 1 : 0) }
        }
    }
}

@Suite struct AV1Tests {
    @Test func av1BinpbStreamsParseSequenceHeadersAndWrapInZeroCopyBlockBuffer() throws {
        let clip = try decodeFixtureProto(
            Skiff_Fixtures_Av1Clip.self, from: try loadFixture("av1.binpb"))
        #expect(!hasUnknownFields(clip))
        #expect(clip.streams.count == 6)

        var levels: Set<UInt8> = []
        for stream in clip.streams {
            let fromBytes = try AV1.configuration(ofKeyframe: Array(stream.key))
            let fromData = try AV1.configuration(ofKeyframe: stream.key)
            #expect(fromBytes == fromData)
            #expect(fromData.sequenceHeader == Array(stream.sequenceHeader))
            #expect(fromData.width == Int(stream.width))
            #expect(fromData.height == Int(stream.height))

            var expectedRecord = Array(stream.av1C)
            if fromData.level == UInt8(stream.level) {
                #expect(fromData.codec == stream.codec)
                levels.insert(fromData.level)
            } else {
                #expect(fromData.level < UInt8(stream.level))
                expectedRecord[1] = (expectedRecord[1] & 0xE0) | fromData.level
            }
            #expect(fromData.record == expectedRecord)

            #expect(throws: AV1.Fault.noSequenceHeader) {
                _ = try AV1.configuration(ofKeyframe: stream.delta)
            }

            // Stage 5: verify ZeroCopyBlockBuffer wraps Data skipping the 2-byte temporal delimiter.
            for unit in [stream.key, stream.delta] {
                let block = try ZeroCopyBlockBuffer.make(from: unit, offset: AV1.temporalDelimiter.count)
                let expected = Data(unit.dropFirst(AV1.temporalDelimiter.count))
                #expect(CMBlockBufferGetDataLength(block) == expected.count)
                var copied = Data(count: expected.count)
                let status = copied.withUnsafeMutableBytes { dst in
                    CMBlockBufferCopyDataBytes(
                        block, atOffset: 0, dataLength: expected.count,
                        destination: dst.baseAddress!)
                }
                #expect(status == noErr)
                #expect(copied == expected)
            }
        }
        #expect(levels.count >= 4)
    }

    @Test func brokenAv1KeyframesAlwaysProduceTypedFaults() throws {
        let clip = try decodeFixtureProto(
            Skiff_Fixtures_Av1Clip.self, from: try loadFixture("av1.binpb"))
        var rng = Xorshift(0x2545_F491_4F6C_DD1D)
        var (faults, read) = (0, 0)

        for stream in clip.streams {
            let key = Array(stream.key)
            let whole = try AV1.configuration(ofKeyframe: key)
            let headerEnd = AV1.temporalDelimiter.count + whole.sequenceHeader.count
            for cut in 0..<min(key.count, headerEnd + 16) {
                let result = Result { try AV1.configuration(ofKeyframe: Array(key.prefix(cut))) }
                let expectedFault: AV1.Fault? =
                    cut < AV1.temporalDelimiter.count
                    ? .undelimited
                    : cut == AV1.temporalDelimiter.count
                        ? .noSequenceHeader
                        : cut < headerEnd ? .truncated : nil
                switch (result, expectedFault) {
                case (.success(let cfg), nil): #expect(cfg == whole)
                case (.failure(let err), let want?): #expect(err as? AV1.Fault == want)
                default: Issue.record("cut at \(cut): \(result)")
                }
            }
            for _ in 0..<500 {
                var broken = Array(key.prefix(min(key.count, headerEnd + 8)))
                for _ in 0..<rng.range(1, 4) {
                    broken[rng.below(broken.count)] ^= UInt8(1 << rng.below(8))
                }
                switch Result(catching: { try AV1.configuration(ofKeyframe: broken) }) {
                case .success: read += 1
                case .failure: faults += 1
                }
            }
        }
        #expect(faults > 200 && read > 200)
    }

    @Test func generatedSequenceHeadersParseAllSyntaxForms() throws {
        let places: [(byte: Int, from: Int, bits: Int)] = [
            (0, 0, 1), (0, 1, 7),
            (1, 0, 3), (1, 3, 5),
            (2, 0, 1), (2, 1, 1), (2, 2, 1), (2, 3, 1), (2, 4, 1), (2, 5, 1), (2, 6, 2),
            (3, 0, 3), (3, 3, 1), (3, 4, 4),
        ]
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        var forms: Set<[Bool]> = []
        for _ in 0..<1500 {
            var out = BitsOut()
            let profile = UInt8(rng.below(3))
            let reduced = rng.once(in: 4)
            out.put(UInt32(profile), 3)
            out.put(rng.once(in: 2))
            out.put(reduced)
            var (level, tier) = (UInt8(rng.below(32)), UInt8(0))
            var (timing, model) = (false, false)
            if reduced {
                out.put(UInt32(level), 5)
            } else {
                timing = rng.once(in: 2)
                out.put(timing)
                var delayBits = 0
                if timing {
                    out.put(UInt32(truncatingIfNeeded: rng.next()), 32)
                    out.put(UInt32(truncatingIfNeeded: rng.next()), 32)
                    let equal = rng.once(in: 2)
                    out.put(equal)
                    if equal {
                        let zeros = rng.below(6)
                        out.put(0, zeros)
                        out.put(true)
                        out.put(UInt32(rng.below(1 << zeros)), zeros)
                    }
                    model = rng.once(in: 2)
                    out.put(model)
                    if model {
                        delayBits = rng.range(1, 33)
                        out.put(UInt32(delayBits - 1), 5)
                        out.put(UInt32(truncatingIfNeeded: rng.next()), 32)
                        out.put(UInt32(rng.below(32)), 5)
                        out.put(UInt32(rng.below(32)), 5)
                    }
                }
                let delays = rng.once(in: 2)
                out.put(delays)
                let points = rng.range(1, 5)
                out.put(UInt32(points - 1), 5)
                for point in 0..<points {
                    out.put(UInt32(rng.below(1 << 12)), 12)
                    let pointLevel = UInt8(rng.below(32))
                    out.put(UInt32(pointLevel), 5)
                    let pointTier = UInt8(rng.below(2))
                    if pointLevel > 7 { out.put(UInt32(pointTier), 1) }
                    if point == 0 { (level, tier) = (pointLevel, pointLevel > 7 ? pointTier : 0) }
                    if model, rng.once(in: 2) {
                        out.put(true)
                        out.put(UInt32(truncatingIfNeeded: rng.next()) >> UInt32(32 - delayBits), delayBits)
                        out.put(UInt32(truncatingIfNeeded: rng.next()) >> UInt32(32 - delayBits), delayBits)
                        out.put(rng.once(in: 2))
                    } else if model {
                        out.put(false)
                    }
                    if delays, rng.once(in: 2) {
                        out.put(true)
                        out.put(UInt32(rng.below(16)), 4)
                    } else if delays {
                        out.put(false)
                    }
                }
            }
            let (widthBits, heightBits) = (rng.range(1, 17), rng.range(1, 17))
            let (width, height) = (rng.below(1 << widthBits), rng.below(1 << heightBits))
            out.put(UInt32(widthBits - 1), 4)
            out.put(UInt32(heightBits - 1), 4)
            out.put(UInt32(width), widthBits)
            out.put(UInt32(height), heightBits)
            if !reduced {
                let ids = rng.once(in: 2)
                out.put(ids)
                if ids { out.put(UInt32(rng.below(128)), 7) }
            }
            out.put(UInt32(rng.below(8)), 3)
            if !reduced {
                out.put(UInt32(rng.below(16)), 4)
                let orderHint = rng.once(in: 2)
                out.put(orderHint)
                if orderHint { out.put(UInt32(rng.below(4)), 2) }
                let chooses = rng.once(in: 2)
                out.put(chooses)
                let forced = rng.once(in: 2)
                if !chooses { out.put(forced) }
                if chooses || forced {
                    let choosesMv = rng.once(in: 2)
                    out.put(choosesMv)
                    if !choosesMv { out.put(rng.once(in: 2)) }
                }
                if orderHint { out.put(UInt32(rng.below(8)), 3) }
            }
            out.put(UInt32(rng.below(8)), 3)

            let high = rng.once(in: 2)
            out.put(high)
            let twelve = profile == 2 && high && rng.once(in: 2)
            if profile == 2 && high { out.put(twelve) }
            let mono = profile != 1 && rng.once(in: 3)
            if profile != 1 { out.put(mono) }
            let described = rng.once(in: 2)
            out.put(described)
            let rgb = described && rng.once(in: 3)
            if described {
                for code in rgb ? [1, 13, 0] : [rng.range(2, 23), rng.below(19), rng.range(1, 15)] {
                    out.put(UInt32(code), 8)
                }
            }
            var (x, y, position) = (true, true, UInt8(0))
            if mono {
                out.put(rng.once(in: 2))
            } else if rgb {
                (x, y) = (false, false)
            } else {
                out.put(rng.once(in: 2))
                switch profile {
                case 0: break
                case 1: (x, y) = (false, false)
                default:
                    if twelve {
                        x = rng.once(in: 2)
                        out.put(x)
                        y = x && rng.once(in: 2)
                        if x { out.put(y) }
                    } else {
                        y = false
                    }
                }
                if x && y {
                    position = UInt8(rng.below(4))
                    out.put(UInt32(position), 2)
                }
            }
            if !mono { out.put(rng.once(in: 2)) }
            out.put(rng.once(in: 2))

            let payload = out.bytes
            let long = rng.once(in: 3)
            let size: [UInt8] = long ? [UInt8(payload.count) | 0x80, 0] : [UInt8(payload.count)]
            let header = [0x0A] + size + payload
            let before = rng.once(in: 3)
            let other: [UInt8] = before ? [0x2E, 0x08, 3] + rng.bytes(3) : []
            let read = try AV1.configuration(
                ofKeyframe: AV1.temporalDelimiter + other + header + rng.bytes(rng.below(9)))
            let expected = AV1.Configuration(
                width: width + 1, height: height + 1, profile: profile, level: level, tier: tier,
                highBitDepth: high, twelveBit: twelve, monochrome: mono, subsamplingX: x,
                subsamplingY: y, chromaSamplePosition: position, sequenceHeader: header)
            try #require(read == expected)

            let fields: [UInt8] = [
                1, 1, profile, level, tier, high ? 1 : 0, twelve ? 1 : 0, mono ? 1 : 0, x ? 1 : 0,
                y ? 1 : 0, position, 0, 0, 0,
            ]
            let record = read.record
            for (place, field) in zip(places, fields) {
                let got =
                    (record[place.byte] >> UInt8(8 - place.from - place.bits))
                    & ((1 << UInt8(place.bits)) - 1)
                try #require(got == field)
            }
            forms.insert([reduced, timing, model, mono, rgb, twelve, long, before])
        }
        #expect(forms.count > 50)
    }

    @Test func sampleBufferPresenterPhaseTracksSessionIDAndRejectsStaleNotices() throws {
        let d1 = try Desk(width: 2388, height: 1668)
        let d2 = try Desk(width: 1668, height: 2388)

        var phase = SampleBufferPresenter.Phase.idle
        // Idle drops frames cleanly.
        #expect(phase.present(sessionID: 1, desk: d1, pipeUs: 100) == nil)
        #expect(phase == .idle)

        // Session 1 starts (alwaysNotify = false) -> first frame produces FrameNotice tagged with sessionID 1.
        phase = .awaitingFirstFrame(sessionID: 1, alwaysNotify: false)
        let first1 = phase.present(sessionID: 1, desk: d1, pipeUs: 150)
        #expect(
            first1
                == SampleBufferPresenter.FrameNotice(
                    sessionID: 1, desk: d1, isFirstFrame: true, sizeChanged: true, pipeUs: 150))
        #expect(phase == .presenting(sessionID: 1, desk: d1, alwaysNotify: false))

        // Steady-state frame with same geometry and alwaysNotify=false produces nil (zero hops).
        #expect(phase.present(sessionID: 1, desk: d1, pipeUs: 160) == nil)

        // Geometry change emits notice with sizeChanged=true.
        let resize1 = phase.present(sessionID: 1, desk: d2, pipeUs: 180)
        #expect(
            resize1
                == SampleBufferPresenter.FrameNotice(
                    sessionID: 1, desk: d2, isFirstFrame: false, sizeChanged: true, pipeUs: 180))
        #expect(phase == .presenting(sessionID: 1, desk: d2, alwaysNotify: false))

        // Diagnostics mode (alwaysNotify = true folded into Phase) emits notice on every frame.
        phase = .presenting(sessionID: 1, desk: d2, alwaysNotify: true)
        let diag1 = phase.present(sessionID: 1, desk: d2, pipeUs: 170)
        #expect(
            diag1
                == SampleBufferPresenter.FrameNotice(
                    sessionID: 1, desk: d2, isFirstFrame: false, sizeChanged: false, pipeUs: 170))

        // New session 2 starts -> stale frame from session 1 is ignored and never corrupts phase.
        phase = .awaitingFirstFrame(sessionID: 2, alwaysNotify: false)
        #expect(phase.present(sessionID: 1, desk: d2, pipeUs: 190) == nil)
        #expect(phase == .awaitingFirstFrame(sessionID: 2, alwaysNotify: false))

        // Session 2's first frame (even with identical desk d2) emits isFirstFrame=true for id 2.
        let first2 = phase.present(sessionID: 2, desk: d2, pipeUs: 200)
        #expect(
            first2
                == SampleBufferPresenter.FrameNotice(
                    sessionID: 2, desk: d2, isFirstFrame: true, sizeChanged: true, pipeUs: 200))
        #expect(phase == .presenting(sessionID: 2, desk: d2, alwaysNotify: false))

        // Stale frame from session 1 while session 2 is presenting is also dropped.
        #expect(phase.present(sessionID: 1, desk: d1, pipeUs: 210) == nil)
        #expect(phase == .presenting(sessionID: 2, desk: d2, alwaysNotify: false))
    }
}
