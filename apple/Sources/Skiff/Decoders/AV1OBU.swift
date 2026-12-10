import Foundation

/// AV1 temporal unit and OBU bit-level parsing primitives (zero-copy over `Data` or `[UInt8]`).
public enum AV1 {
    /// Temporal delimiter OBU prefix on every daemon AV1 temporal unit (type 2, sized, size 0).
    public static let temporalDelimiter: [UInt8] = [0x12, 0x00]

    public enum Fault: Error, Equatable, Sendable {
        case undelimited
        case truncated
        case forbidden
        case unsized
        case size
        case noSequenceHeader
        case profile(UInt8)
    }

    /// Returns the temporal unit without its leading 2-byte temporal delimiter.
    public static func sample(of unit: [UInt8]) throws(Fault) -> ArraySlice<UInt8> {
        guard unit.starts(with: temporalDelimiter) else { throw .undelimited }
        return unit.dropFirst(temporalDelimiter.count)
    }

    /// Returns whether `unit` begins with the 2-byte temporal delimiter OBU.
    public static func validateTemporalDelimiter(in unit: Data) throws(Fault) {
        guard unit.count >= temporalDelimiter.count else { throw .undelimited }
        let start = unit.startIndex
        guard unit[start] == temporalDelimiter[0],
            unit[unit.index(after: start)] == temporalDelimiter[1]
        else { throw .undelimited }
    }

    /// One OBU parsed from an AV1 temporal unit.
    struct OBU {
        static let sequenceHeader: UInt8 = 1

        let type: UInt8
        let bytes: ArraySlice<UInt8>
        let payload: ArraySlice<UInt8>

        init(first rest: inout ArraySlice<UInt8>) throws(Fault) {
            let all = rest
            guard let header = rest.popFirst() else { throw .truncated }
            guard header & 0x80 == 0 else { throw .forbidden }
            type = (header >> 3) & 0xF
            let extended = (header & 0b100) != 0
            let sized = (header & 0b010) != 0
            if extended {
                guard rest.popFirst() != nil else { throw .truncated }
            }
            guard sized else { throw .unsized }
            var (size, shift, more) = (UInt64(0), UInt64(0), true)
            while more {
                guard let byte = rest.popFirst() else { throw .truncated }
                guard shift < 56 else { throw .size }
                size |= UInt64(byte & 0x7F) << shift
                shift += 7
                more = (byte & 0x80) != 0
            }
            guard size <= UInt64(UInt32.max) else { throw .size }
            guard Int(size) <= rest.count else { throw .truncated }
            payload = rest.prefix(Int(size))
            rest = rest.dropFirst(Int(size))
            bytes = all.prefix(all.count - rest.count)
        }
    }

    /// MSB-first bit reader over an OBU payload (`f(n)` and `uvlc()`).
    struct Bits {
        private let bytes: ArraySlice<UInt8>
        private var at = 0

        init(_ bytes: ArraySlice<UInt8>) {
            self.bytes = bytes
        }

        mutating func take(_ count: Int) throws(Fault) -> UInt32 {
            guard at + count <= bytes.count * 8 else { throw .truncated }
            var value: UInt32 = 0
            for bit in at..<(at + count) {
                let byte = bytes[bytes.startIndex + bit / 8]
                value = (value << 1) | UInt32((byte >> (7 - (bit % 8))) & 1)
            }
            at += count
            return value
        }

        mutating func flag() throws(Fault) -> Bool {
            try take(1) == 1
        }

        mutating func skipUvlc() throws(Fault) {
            var zeros = 0
            while try !flag() { zeros += 1 }
            if zeros < 32 { _ = try take(zeros) }
        }
    }
}
