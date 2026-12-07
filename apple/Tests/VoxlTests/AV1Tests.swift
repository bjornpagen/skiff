// What the viewer reads of an AV1 stream, against streams the daemon's encoder coded and
// what the crate says of them (apple/Fixtures/av1.jsonl, which a test of the crate holds to
// its own word: the level, the codec string, the sequence header, and the `av1C` its
// recorder writes).
import Testing

@testable import Voxl

/// Bits written the high bit of each byte first, as a sequence header's are.
private struct BitsOut {
    var bits: [Bool] = []

    mutating func put(_ value: UInt32, _ count: Int) {
        for bit in (0..<count).reversed() { bits.append(value >> UInt32(bit) & 1 == 1) }
    }

    mutating func put(_ flag: Bool) {
        bits.append(flag)
    }

    /// The bytes, ended as an OBU's payload is: a one, then zeroes to the byte.
    var bytes: [UInt8] {
        var all = bits + [true]
        while all.count % 8 != 0 { all.append(false) }
        return stride(from: 0, to: all.count, by: 8).map { at in
            all[at..<at + 8].reduce(0) { $0 << 1 | ($1 ? 1 : 0) }
        }
    }
}

@Suite struct AV1Streams {
    /// Each stream of the fixture is configured as the crate says it is: its keyframe's
    /// sequence header is the crate's, its shape the crate's, and where the header's level
    /// is the one the crate names, its codec string the crate's and its `av1C` byte for byte
    /// what the recorder writes. A delta carries none.
    ///
    /// The crate names no level under 3.0 and libaom does: a stream small enough has a
    /// lower level in its header than the crate says of it. There the record says the
    /// header's, and is the recorder's in every other byte.
    @Test func aKeyframeConfiguresItsStreamAsTheCrateSays() throws {
        let streams = try vectors("av1.jsonl")
        var levels: Set<UInt8> = []
        for stream in streams {
            let configuration = try AV1.configuration(ofKeyframe: try stream["key"].bytes)
            #expect(try configuration.sequenceHeader == stream["sequenceHeader"].bytes, "\(stream)")
            #expect(try configuration.width == stream["width"].int, "\(stream)")
            #expect(try configuration.height == stream["height"].int, "\(stream)")
            var record = try stream["av1C"].bytes
            if try configuration.level == stream["level"].uint8 {
                #expect(try configuration.codec == stream["codec"].string, "\(stream)")
                levels.insert(configuration.level)
            } else {
                #expect(try configuration.level < stream["level"].uint8, "\(stream)")
                record[1] = record[1] & 0xE0 | configuration.level
            }
            #expect(configuration.record == record, "\(stream)")
            #expect(throws: AV1.Fault.noSequenceHeader, "\(stream)") {
                try AV1.configuration(ofKeyframe: try stream["delta"].bytes)
            }
        }
        #expect(levels.count >= 4, "the fixture's streams are of \(levels.count) levels the crate names")
    }

    /// A keyframe cut short anywhere is a fault where the sequence header is not all there,
    /// and the same stream where it is; one with bytes changed is a fault or a stream, and
    /// never a trap.
    @Test func aBrokenKeyframeIsAFault() throws {
        var rng = Xorshift(0x2545_F491_4F6C_DD1D)
        var (faults, read) = (0, 0)
        for stream in try vectors("av1.jsonl") {
            let key = try stream["key"].bytes
            let whole = try AV1.configuration(ofKeyframe: key)
            let headerEnd = AV1.temporalDelimiter.count + whole.sequenceHeader.count
            for cut in 0..<key.count {
                let result = Result { try AV1.configuration(ofKeyframe: Array(key.prefix(cut))) }
                let fault: AV1.Fault? =
                    cut < AV1.temporalDelimiter.count
                    ? .undelimited
                    : cut == AV1.temporalDelimiter.count ? .noSequenceHeader : cut < headerEnd ? .truncated : nil
                switch (result, fault) {
                case (.success(let configuration), nil): #expect(configuration == whole)
                case (.failure(let error), let fault?): #expect(error as? AV1.Fault == fault, "cut at \(cut)")
                default: Issue.record("\(stream) cut at \(cut): \(result)")
                }
            }
            for _ in 0..<2000 {
                var broken = Array(key.prefix(headerEnd + 8))
                for _ in 0..<rng.range(1, 4) {
                    broken[rng.below(broken.count)] ^= UInt8(1 << rng.below(8))
                }
                switch Result(catching: { try AV1.configuration(ofKeyframe: broken) }) {
                case .success: read += 1
                case .failure: faults += 1
                }
            }
        }
        #expect(faults > 1000 && read > 1000, "\(faults) \(read)")
    }

    /// A sequence header of any form the syntax allows is read to the fields written:
    /// generated headers, written here bit by bit from the AV1 specification's syntax
    /// (the fixture's streams are all of the one form libaom writes for the daemon). The
    /// header may follow another OBU, one with an extension byte, and its size may be
    /// written long.
    ///
    /// Its record holds each field where the recorder's test reads it: the places are read
    /// from src/mp4.rs, which lays the record out field by field, in the binding's order.
    @Test func aSequenceHeaderOfAnyFormIsReadToItsFields() throws {
        let places = try source("src/mp4.rs").matches(of: #/\(bits\((\d+), (\d+), (\d+)\), /#).map {
            (byte: try #require(Int($0.1)), from: try #require(Int($0.2)), bits: try #require(Int($0.3)))
        }
        try #require(places.count == 14, "the record's fields, as src/mp4.rs reads them")
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        var forms: Set<[Bool]> = []
        for _ in 0..<3000 {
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
                        // uvlc: as many zeroes as the bits that follow the one.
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
                    if model {
                        let present = rng.once(in: 2)
                        out.put(present)
                        if present {
                            out.put(UInt32(truncatingIfNeeded: rng.next()) >> UInt32(32 - delayBits), delayBits)
                            out.put(UInt32(truncatingIfNeeded: rng.next()) >> UInt32(32 - delayBits), delayBits)
                            out.put(rng.once(in: 2))
                        }
                    }
                    if delays {
                        let present = rng.once(in: 2)
                        out.put(present)
                        if present { out.put(UInt32(rng.below(16)), 4) }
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

            // The unit: the delimiter, sometimes an OBU of another type with an extension
            // byte, then the header, its size written as short as it goes or a byte longer.
            let payload = out.bytes
            let long = rng.once(in: 3)
            let size: [UInt8] = long ? [UInt8(payload.count) | 0x80, 0] : [UInt8(payload.count)]
            let header = [0x0A] + size + payload
            let before = rng.once(in: 3)
            let other: [UInt8] = before ? [0x2E, 0x08, 3] + rng.bytes(3) : []
            let read = try AV1.configuration(ofKeyframe: AV1.temporalDelimiter + other + header + rng.bytes(rng.below(9)))
            let wrote = AV1.Configuration(
                width: width + 1, height: height + 1, profile: profile, level: level, tier: tier,
                highBitDepth: high, twelveBit: twelve, monochrome: mono, subsamplingX: x,
                subsamplingY: y, chromaSamplePosition: position, sequenceHeader: header)
            try #require(read == wrote)
            // marker, version; seq_profile, seq_level_idx_0; seq_tier_0, high_bitdepth,
            // twelve_bit, monochrome, chroma_subsampling_x, chroma_subsampling_y,
            // chroma_sample_position; reserved, initial_presentation_delay_present, reserved.
            let fields: [UInt8] = [
                1, 1, profile, level, tier, high ? 1 : 0, twelve ? 1 : 0, mono ? 1 : 0, x ? 1 : 0,
                y ? 1 : 0, position, 0, 0, 0,
            ]
            let record = read.record
            for (place, field) in zip(places, fields) {
                let got = record[place.byte] >> UInt8(8 - place.from - place.bits) & (1 << UInt8(place.bits) - 1)
                try #require(got == field, "the record's bits \(place)")
            }
            try #require(record.dropFirst(4) == header[...])
            forms.insert([reduced, timing, model, mono, rgb, twelve, long, before])
        }
        #expect(forms.count > 60, "\(forms.count) forms")
    }
}
