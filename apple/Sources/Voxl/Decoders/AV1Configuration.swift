import Foundation

extension AV1 {
    /// Parsed AV1 sequence header configuration and ISO media `av1C` record.
    public struct Configuration: Equatable, Sendable {
        public let width: Int
        public let height: Int
        public let profile: UInt8
        public let level: UInt8
        public let tier: UInt8
        public let highBitDepth: Bool
        public let twelveBit: Bool
        public let monochrome: Bool
        public let subsamplingX: Bool
        public let subsamplingY: Bool
        public let chromaSamplePosition: UInt8
        public let sequenceHeader: [UInt8]

        public init(
            width: Int,
            height: Int,
            profile: UInt8,
            level: UInt8,
            tier: UInt8,
            highBitDepth: Bool,
            twelveBit: Bool,
            monochrome: Bool,
            subsamplingX: Bool,
            subsamplingY: Bool,
            chromaSamplePosition: UInt8,
            sequenceHeader: [UInt8]
        ) {
            self.width = width
            self.height = height
            self.profile = profile
            self.level = level
            self.tier = tier
            self.highBitDepth = highBitDepth
            self.twelveBit = twelveBit
            self.monochrome = monochrome
            self.subsamplingX = subsamplingX
            self.subsamplingY = subsamplingY
            self.chromaSamplePosition = chromaSamplePosition
            self.sequenceHeader = sequenceHeader
        }

        public var bitDepth: Int {
            highBitDepth ? (twelveBit ? 12 : 10) : 8
        }

        /// `AV1CodecConfigurationRecord` (`av1C` box body).
        public var record: [UInt8] {
            func bit(_ on: Bool, _ at: UInt8) -> UInt8 { on ? 1 << at : 0 }
            let format =
                (tier << 7) | bit(highBitDepth, 6) | bit(twelveBit, 5) | bit(monochrome, 4)
                | bit(subsamplingX, 3) | bit(subsamplingY, 2) | chromaSamplePosition
            return [0x81, (profile << 5) | level, format, 0] + sequenceHeader
        }

        /// WebCodecs AV1 codec string (`av01.P.LLT.DD`).
        public var codec: String {
            func two(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }
            return "av01.\(profile).\(two(Int(level)))\(tier == 0 ? "M" : "H").\(two(bitDepth))"
        }
    }

    /// Parses the sequence header configuration from a keyframe temporal unit (`[UInt8]`).
    public static func configuration(ofKeyframe unit: [UInt8]) throws(Fault) -> Configuration {
        var rest = try sample(of: unit)
        while !rest.isEmpty {
            let obu = try OBU(first: &rest)
            if obu.type == OBU.sequenceHeader {
                return try Configuration(sequenceHeader: obu)
            }
        }
        throw .noSequenceHeader
    }

    /// Parses the sequence header configuration from a keyframe temporal unit (`Data`).
    public static func configuration(ofKeyframe unit: Data) throws(Fault) -> Configuration {
        try validateTemporalDelimiter(in: unit)
        // Sequence header is typically within the first few dozen bytes after the delimiter.
        let scanCount = min(unit.count, 512)
        let prefix = Array(unit.prefix(scanCount))
        do throws(Fault) {
            return try configuration(ofKeyframe: prefix)
        } catch {
            if scanCount == unit.count { throw error }
            return try configuration(ofKeyframe: Array(unit))
        }
    }
}

extension AV1.Configuration {
    init(sequenceHeader obu: AV1.OBU) throws(AV1.Fault) {
        var bits = AV1.Bits(obu.payload)
        let profile = UInt8(try bits.take(3))
        guard profile <= 2 else { throw .profile(profile) }
        _ = try bits.flag()  // still_picture
        let reduced = try bits.flag()  // reduced_still_picture_header
        let level: UInt8
        var tier: UInt8 = 0
        if reduced {
            level = UInt8(try bits.take(5))
        } else {
            var bufferDelayLength = 0
            var decoderModel = false
            if try bits.flag() {  // timing_info_present_flag
                _ = try bits.take(32)
                _ = try bits.take(32)
                if try bits.flag() { try bits.skipUvlc() }
                decoderModel = try bits.flag()
                if decoderModel {
                    bufferDelayLength = Int(try bits.take(5)) + 1
                    _ = try bits.take(32)
                    _ = try bits.take(5)
                    _ = try bits.take(5)
                }
            }
            let initialDisplayDelay = try bits.flag()
            let points = Int(try bits.take(5)) + 1
            var first: (level: UInt8, tier: UInt8) = (0, 0)
            for point in 0..<points {
                _ = try bits.take(12)
                let pointLevel = UInt8(try bits.take(5))
                let pointTier: UInt8 = pointLevel > 7 ? UInt8(try bits.take(1)) : 0
                if point == 0 { first = (pointLevel, pointTier) }
                if decoderModel, try bits.flag() {
                    _ = try bits.take(bufferDelayLength)
                    _ = try bits.take(bufferDelayLength)
                    _ = try bits.flag()
                }
                if initialDisplayDelay, try bits.flag() {
                    _ = try bits.take(4)
                }
            }
            (level, tier) = first
        }
        let widthBits = Int(try bits.take(4)) + 1
        let heightBits = Int(try bits.take(4)) + 1
        let width = Int(try bits.take(widthBits)) + 1
        let height = Int(try bits.take(heightBits)) + 1
        if !reduced {
            if try bits.flag() {
                _ = try bits.take(4)
                _ = try bits.take(3)
            }
        }
        _ = try bits.take(3)
        if !reduced {
            _ = try bits.take(4)
            let orderHint = try bits.flag()
            if orderHint { _ = try bits.take(2) }
            let screenContentTools: UInt32 = try bits.flag() ? 2 : try bits.take(1)
            if screenContentTools > 0 {
                if try !bits.flag() { _ = try bits.take(1) }
            }
            if orderHint { _ = try bits.take(3) }
        }
        _ = try bits.take(3)

        let highBitDepth = try bits.flag()
        let twelveBit = profile == 2 && highBitDepth ? try bits.flag() : false
        let monochrome = profile == 1 ? false : try bits.flag()
        var (primaries, transfer, matrix) = (UInt32(2), UInt32(2), UInt32(2))
        if try bits.flag() {
            primaries = try bits.take(8)
            transfer = try bits.take(8)
            matrix = try bits.take(8)
        }
        let (subsamplingX, subsamplingY): (Bool, Bool)
        var chromaSamplePosition: UInt8 = 0
        if monochrome {
            _ = try bits.flag()
            (subsamplingX, subsamplingY) = (true, true)
        } else if primaries == 1, transfer == 13, matrix == 0 {
            (subsamplingX, subsamplingY) = (false, false)
        } else {
            _ = try bits.flag()
            switch profile {
            case 0: (subsamplingX, subsamplingY) = (true, true)
            case 1: (subsamplingX, subsamplingY) = (false, false)
            default:
                if twelveBit {
                    let x = try bits.flag()
                    (subsamplingX, subsamplingY) = (x, x ? try bits.flag() : false)
                } else {
                    (subsamplingX, subsamplingY) = (true, false)
                }
            }
            if subsamplingX, subsamplingY { chromaSamplePosition = UInt8(try bits.take(2)) }
        }

        self.init(
            width: width,
            height: height,
            profile: profile,
            level: level,
            tier: tier,
            highBitDepth: highBitDepth,
            twelveBit: twelveBit,
            monochrome: monochrome,
            subsamplingX: subsamplingX,
            subsamplingY: subsamplingY,
            chromaSamplePosition: chromaSamplePosition,
            sequenceHeader: Array(obu.bytes))
    }
}
