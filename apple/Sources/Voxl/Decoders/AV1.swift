// What a decoder is told of an AV1 stream before its first picture, read from the stream's
// own keyframe: the sequence header's shape, level and sample format, and the
// `AV1CodecConfigurationRecord` (`av1C`) they make, as the daemon's recorder writes it
// (src/mp4.rs) and its codec string names it (src/av1.rs). Nothing here decodes.
//
// The record says what the sequence header says, as AV1's ISO media binding has it. The
// daemon's recorder writes the level the crate worked out for the stream's shape instead,
// which is the header's for every shape of level 3.0 or more; libaom gives a smaller stream
// a lower level than the crate names, and there this record says the header's.
//
// A temporal unit of the daemon's begins with a temporal delimiter and, when it is a
// keyframe, carries the sequence header next; every OBU has its size field (libaom's do).
// Bytes that are not that are a fault (`AV1.Fault`), never a guess.

public enum AV1 {
    /// The temporal delimiter OBU every temporal unit of the daemon's begins with
    /// (`TEMPORAL_DELIMITER` in src/av1.rs): type 2 with its size field, and that size, 0.
    public static let temporalDelimiter: [UInt8] = [0x12, 0x00]

    /// Why bytes are no temporal unit this can read.
    public enum Fault: Error, Equatable, Sendable {
        /// The unit does not begin with the temporal delimiter.
        case undelimited
        /// The unit ends inside an OBU, or the sequence header inside a field.
        case truncated
        /// An OBU's forbidden bit is set.
        case forbidden
        /// An OBU with no size field.
        case unsized
        /// A size that is no `leb128` of 32 bits.
        case size
        /// The unit carries no sequence header: it is no keyframe of the daemon's.
        case noSequenceHeader
        /// The sequence header names a profile AV1 has none of.
        case profile(UInt8)
    }

    /// The temporal unit without its temporal delimiter, as a sample holds it (`undelimited`
    /// in src/av1.rs): what a decoder that reads samples is handed.
    public static func sample(of unit: [UInt8]) throws(Fault) -> ArraySlice<UInt8> {
        guard unit.starts(with: temporalDelimiter) else { throw .undelimited }
        return unit.dropFirst(temporalDelimiter.count)
    }

    /// An AV1 stream as a decoder is configured for it (`Configuration` in src/av1.rs, with
    /// what its sequence header says of the samples).
    public struct Configuration: Equatable, Sendable {
        /// The pictures' size, in pixels: the most the sequence allows, which is the size
        /// of every picture of a stream the daemon codes.
        public let width: Int
        public let height: Int
        /// `seq_profile`: 0 Main, 1 High, 2 Professional.
        public let profile: UInt8
        /// `seq_level_idx` of the first operating point.
        public let level: UInt8
        /// `seq_tier` of the first operating point: 0 Main, 1 High.
        public let tier: UInt8
        public let highBitDepth: Bool
        public let twelveBit: Bool
        public let monochrome: Bool
        public let subsamplingX: Bool
        public let subsamplingY: Bool
        /// `chroma_sample_position`, two bits.
        public let chromaSamplePosition: UInt8
        /// The sequence header OBU, with its header and its size field.
        public let sequenceHeader: [UInt8]

        /// Bits a sample.
        public var bitDepth: Int {
            highBitDepth ? (twelveBit ? 12 : 10) : 8
        }

        /// The `av1C` box's body, the stream's `AV1CodecConfigurationRecord` (AV1 Codec ISO
        /// Media File Format Binding): the marker and version 1, the profile and level, the
        /// tier and sample format, no initial presentation delay, then the sequence header
        /// OBU.
        public var record: [UInt8] {
            func bit(_ on: Bool, _ at: UInt8) -> UInt8 { on ? 1 << at : 0 }
            let format =
                tier << 7 | bit(highBitDepth, 6) | bit(twelveBit, 5) | bit(monochrome, 4)
                | bit(subsamplingX, 3) | bit(subsamplingY, 2) | chromaSamplePosition
            return [0x81, profile << 5 | level, format, 0] + sequenceHeader
        }

        /// The stream as its hello names its codec (`Stream::codec` in src/av1.rs):
        /// `av01.P.LLT.DD`, the profile, the level, the tier and the bit depth.
        public var codec: String {
            func two(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }
            return "av01.\(profile).\(two(Int(level)))\(tier == 0 ? "M" : "H").\(two(bitDepth))"
        }
    }

    /// The configuration of the stream a keyframe begins: its first sequence header's.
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

    /// One OBU of a unit: its type, all its bytes, and its payload among them.
    struct OBU {
        static let sequenceHeader: UInt8 = 1

        let type: UInt8
        let bytes: ArraySlice<UInt8>
        let payload: ArraySlice<UInt8>

        /// The OBU `rest` begins with, which `rest` then no longer holds (`obu_header` and
        /// `obu_size` in the AV1 specification's OBU syntax).
        init(first rest: inout ArraySlice<UInt8>) throws(Fault) {
            let all = rest
            guard let header = rest.popFirst() else { throw .truncated }
            guard header & 0x80 == 0 else { throw .forbidden }
            type = header >> 3 & 0xF
            let (extended, sized) = (header & 0b100 != 0, header & 0b010 != 0)
            if extended {
                guard rest.popFirst() != nil else { throw .truncated }
            }
            guard sized else { throw .unsized }
            // leb128: seven bits a byte, the low ones first, at most eight bytes, and a
            // value of at most 32 bits.
            var (size, shift, more) = (UInt64(0), UInt64(0), true)
            while more {
                guard let byte = rest.popFirst() else { throw .truncated }
                guard shift < 56 else { throw .size }
                size |= UInt64(byte & 0x7F) << shift
                shift += 7
                more = byte & 0x80 != 0
            }
            guard size <= UInt64(UInt32.max) else { throw .size }
            guard Int(size) <= rest.count else { throw .truncated }
            payload = rest.prefix(Int(size))
            rest = rest.dropFirst(Int(size))
            bytes = all.prefix(all.count - rest.count)
        }
    }

    /// A payload's bits, the high bit of each byte first (`f(n)`).
    struct Bits {
        private let bytes: ArraySlice<UInt8>
        private var at = 0

        init(_ bytes: ArraySlice<UInt8>) {
            self.bytes = bytes
        }

        /// The next `count` bits, at most 32, as a number.
        mutating func take(_ count: Int) throws(Fault) -> UInt32 {
            guard at + count <= bytes.count * 8 else { throw .truncated }
            var value: UInt32 = 0
            for bit in at..<at + count {
                let byte = bytes[bytes.startIndex + bit / 8]
                value = value << 1 | UInt32(byte >> (7 - bit % 8) & 1)
            }
            at += count
            return value
        }

        mutating func flag() throws(Fault) -> Bool {
            try take(1) == 1
        }

        /// A `uvlc()`: its value is read and let go.
        mutating func skipUvlc() throws(Fault) {
            var zeros = 0
            while try !flag() { zeros += 1 }
            // Thirty-two zeros or more say the value 2^32 - 1, and no bits follow.
            if zeros < 32 { _ = try take(zeros) }
        }
    }
}

extension AV1.Configuration {
    /// What a sequence header OBU says (`sequence_header_obu` and `color_config` in the AV1
    /// specification's syntax, field for field: what a decoder's configuration does not
    /// need is read past).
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
                _ = try bits.take(32)  // num_units_in_display_tick
                _ = try bits.take(32)  // time_scale
                if try bits.flag() { try bits.skipUvlc() }  // num_ticks_per_picture_minus_1
                decoderModel = try bits.flag()  // decoder_model_info_present_flag
                if decoderModel {
                    bufferDelayLength = Int(try bits.take(5)) + 1
                    _ = try bits.take(32)  // num_units_in_decoding_tick
                    _ = try bits.take(5)  // buffer_removal_time_length_minus_1
                    _ = try bits.take(5)  // frame_presentation_time_length_minus_1
                }
            }
            let initialDisplayDelay = try bits.flag()
            let points = Int(try bits.take(5)) + 1  // operating_points_cnt_minus_1
            // The first operating point's level and tier are the stream's.
            var first: (level: UInt8, tier: UInt8) = (0, 0)
            for point in 0..<points {
                _ = try bits.take(12)  // operating_point_idc
                let pointLevel = UInt8(try bits.take(5))
                let pointTier: UInt8 = pointLevel > 7 ? UInt8(try bits.take(1)) : 0
                if point == 0 { first = (pointLevel, pointTier) }
                if decoderModel, try bits.flag() {  // decoder_model_present_for_this_op
                    _ = try bits.take(bufferDelayLength)  // decoder_buffer_delay
                    _ = try bits.take(bufferDelayLength)  // encoder_buffer_delay
                    _ = try bits.flag()  // low_delay_mode_flag
                }
                if initialDisplayDelay, try bits.flag() {
                    _ = try bits.take(4)  // initial_display_delay_minus_1
                }
            }
            (level, tier) = first
        }
        let widthBits = Int(try bits.take(4)) + 1
        let heightBits = Int(try bits.take(4)) + 1
        let width = Int(try bits.take(widthBits)) + 1
        let height = Int(try bits.take(heightBits)) + 1
        if !reduced {
            if try bits.flag() {  // frame_id_numbers_present_flag
                _ = try bits.take(4)  // delta_frame_id_length_minus_2
                _ = try bits.take(3)  // additional_frame_id_length_minus_1
            }
        }
        _ = try bits.take(3)  // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
        if !reduced {
            // enable_interintra_compound, enable_masked_compound, enable_warped_motion,
            // enable_dual_filter
            _ = try bits.take(4)
            let orderHint = try bits.flag()
            if orderHint { _ = try bits.take(2) }  // enable_jnt_comp, enable_ref_frame_mvs
            // seq_force_screen_content_tools: chosen a frame (2), or the bit that follows.
            let screenContentTools: UInt32 = try bits.flag() ? 2 : try bits.take(1)
            if screenContentTools > 0 {
                // seq_choose_integer_mv, and seq_force_integer_mv where it is not chosen.
                if try !bits.flag() { _ = try bits.take(1) }
            }
            if orderHint { _ = try bits.take(3) }  // order_hint_bits_minus_1
        }
        _ = try bits.take(3)  // enable_superres, enable_cdef, enable_restoration

        // color_config()
        let highBitDepth = try bits.flag()
        let twelveBit = profile == 2 && highBitDepth ? try bits.flag() : false
        let monochrome = profile == 1 ? false : try bits.flag()
        // Unspecified (2), where the stream does not describe its colours.
        var (primaries, transfer, matrix) = (UInt32(2), UInt32(2), UInt32(2))
        if try bits.flag() {  // color_description_present_flag
            primaries = try bits.take(8)
            transfer = try bits.take(8)
            matrix = try bits.take(8)
        }
        let (subsamplingX, subsamplingY): (Bool, Bool)
        var chromaSamplePosition: UInt8 = 0
        if monochrome {
            _ = try bits.flag()  // color_range
            (subsamplingX, subsamplingY) = (true, true)
        } else if primaries == 1, transfer == 13, matrix == 0 {
            // BT.709 primaries, sRGB transfer, identity matrix: RGB, never subsampled.
            (subsamplingX, subsamplingY) = (false, false)
        } else {
            _ = try bits.flag()  // color_range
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
        // separate_uv_delta_q (where there is colour) and film_grain_params_present follow,
        // and configure nothing here.

        self.init(
            width: width, height: height, profile: profile, level: level, tier: tier,
            highBitDepth: highBitDepth, twelveBit: twelveBit, monochrome: monochrome,
            subsamplingX: subsamplingX, subsamplingY: subsamplingY,
            chromaSamplePosition: chromaSamplePosition, sequenceHeader: Array(obu.bytes))
    }
}
