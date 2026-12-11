import Darwin
import Foundation

/// Maximum wire message or framed payload size in bytes (64 MiB).
public let maxMessage: Int = 64 << 20

/// Maximum combined payload bytes across all representations in a `Selection` (16 MiB).
public let maxSelectionBytes: Int = 16 << 20

/// Capability byte length (256 bits).
public let capabilityLength: Int = 32

/// SHA-256 schema digest byte length.
public let schemaDigestLength: Int = 32

// ---------------------------------------------------------------------------
// Branded & validated primitives.

/// A 256-bit session capability with constant-time equality and redacted formatting.
public struct Capability: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let bytes: [UInt8]

    public var data: Data { Data(bytes) }

    public init(bytes: [UInt8]) throws(ProtocolError) {
        guard bytes.count == capabilityLength else {
            throw .invalidLength("capability")
        }
        self.bytes = bytes
    }

    public init(data: Data) throws(ProtocolError) {
        try self.init(bytes: Array(data))
    }

    private init(uncheckedBytes: [UInt8]) {
        self.bytes = uncheckedBytes
    }

    /// Mints a fresh cryptographically random 256-bit capability.
    public static func mint() -> Capability {
        var rng = SystemRandomNumberGenerator()
        let raw = (0..<capabilityLength).map { _ in UInt8.random(in: 0...255, using: &rng) }
        return Capability(uncheckedBytes: raw)
    }

    public static func == (lhs: Capability, rhs: Capability) -> Bool {
        var diff: UInt8 = 0
        for i in 0..<capabilityLength {
            diff |= lhs.bytes[i] ^ rhs.bytes[i]
        }
        return diff == 0
    }

    public var description: String { "Capability([REDACTED])" }
    public var debugDescription: String { "Capability([REDACTED])" }
}

/// SHA-256 digest of `proto/skiff.proto`, distinct from `Capability`.
public struct SchemaDigest: Equatable, Hashable, Sendable, CustomStringConvertible {
    /// The digest compiled into this binary.
    public static let current = SchemaDigest(uncheckedBytes: schemaDigestBytes)

    public let bytes: [UInt8]

    public var data: Data { Data(bytes) }

    public var isCurrent: Bool { self == Self.current }

    public init(bytes: [UInt8]) throws(ProtocolError) {
        guard bytes.count == schemaDigestLength else {
            throw .invalidLength("schema")
        }
        self.bytes = bytes
    }

    public init(data: Data) throws(ProtocolError) {
        try self.init(bytes: Array(data))
    }

    private init(uncheckedBytes: [UInt8]) {
        self.bytes = uncheckedBytes
    }

    public var hex: String {
        bytes.map { b in
            let hi = hexDigits[Int(b >> 4)]
            let lo = hexDigits[Int(b & 0x0F)]
            return String([hi, lo])
        }.joined()
    }

    public var description: String { hex }
}

private let hexDigits: [Character] = Array("0123456789abcdef")

/// Validated WebCodecs AV1 codec string: `^av01\.[0-2]\.[0-9]{2}[MH]\.(08|10|12)$`.
public struct Codec: Equatable, Hashable, Sendable, CustomStringConvertible {
    public let rawValue: String

    public init(_ value: String) throws(ProtocolError) {
        guard isValidAV1Codec(value) else {
            throw .invalidPattern("open.codec")
        }
        self.rawValue = value
    }

    public var description: String { rawValue }
}

private func isValidAV1Codec(_ s: String) -> Bool {
    let b = Array(s.utf8)
    guard b.count == 13 else { return false }
    guard b[0] == 0x61, b[1] == 0x76, b[2] == 0x30, b[3] == 0x31, b[4] == 0x2E else {
        return false
    }
    guard (0x30...0x32).contains(b[5]) else { return false }
    guard b[6] == 0x2E else { return false }
    guard (0x30...0x39).contains(b[7]), (0x30...0x39).contains(b[8]) else { return false }
    guard b[9] == 0x4D || b[9] == 0x48 else { return false }
    guard b[10] == 0x2E else { return false }
    return (b[11] == 0x30 && b[12] == 0x38)
        || (b[11] == 0x31 && b[12] == 0x30)
        || (b[11] == 0x31 && b[12] == 0x32)
}

/// Validated printable-ASCII `http://` or `https://` URL with non-empty host (`1...8192` bytes).
public struct SkiffURL: Equatable, Hashable, Sendable, CustomStringConvertible {
    public static let maxBytes = 8192

    public let raw: String

    public init(_ raw: String) throws(ProtocolError) {
        let bytes = Array(raw.utf8)
        guard !bytes.isEmpty && bytes.count <= Self.maxBytes else {
            throw .invalidLength("url.raw")
        }
        var i = 0
        while i < bytes.count {
            let b = bytes[i]
            guard (0x21...0x7E).contains(b) else { throw .urlInvalid }
            if b == 0x25 {
                guard i + 2 < bytes.count,
                    isASCIIHexDigit(bytes[i + 1]),
                    isASCIIHexDigit(bytes[i + 2])
                else { throw .urlInvalid }
                i += 3
            } else {
                i += 1
            }
        }
        guard let components = URLComponents(string: raw, encodingInvalidCharacters: false),
            components.scheme != nil
        else { throw .urlInvalid }
        guard raw.hasPrefix("http://") || raw.hasPrefix("https://") else {
            throw .urlScheme
        }
        guard let pctHost = components.percentEncodedHost, !pctHost.isEmpty else {
            throw .urlWithoutHost
        }
        guard let host = components.host, !host.isEmpty else {
            throw .urlInvalid
        }
        if pctHost.hasPrefix("[") {
            guard pctHost.hasSuffix("]") else { throw .urlInvalid }
            let inner = pctHost.dropFirst().dropLast()
            let ipPart: Substring
            if let zone = inner.range(of: "%25") {
                guard zone.upperBound < inner.endIndex else { throw .urlInvalid }
                ipPart = inner[..<zone.lowerBound]
            } else {
                ipPart = inner
            }
            var addr = in6_addr()
            guard String(ipPart).withCString({ inet_pton(AF_INET6, $0, &addr) == 1 }) else {
                throw .urlInvalid
            }
        }
        if let portRange = components.rangeOfPort, UInt16(raw[portRange]) == nil {
            throw .urlInvalid
        }
        self.raw = raw
    }

    public var foundationURL: URL? { URL(string: raw) }
    public var description: String { raw }
}

private func isASCIIHexDigit(_ b: UInt8) -> Bool {
    (0x30...0x39).contains(b) || (0x41...0x46).contains(b) || (0x61...0x66).contains(b)
}

/// Diagnostic failure detail (`1...1024` Unicode scalar values).
public struct Failure: Equatable, Hashable, Sendable, CustomStringConvertible {
    public static let maxLength = 1024

    public let detail: String

    public init(_ detail: String) throws(ProtocolError) {
        let count = detail.unicodeScalars.count
        guard count >= 1 && count <= Self.maxLength else {
            throw .invalidLength("detail")
        }
        self.detail = detail
    }

    public var description: String { detail }
}

/// Non-empty JSON stats payload for `Answer.statsJson`.
public struct StatsJson: Equatable, Hashable, Sendable, CustomStringConvertible {
    public let rawValue: String

    public init(_ json: String) throws(ProtocolError) {
        guard !json.isEmpty else {
            throw .invalidLength("answer.stats_json")
        }
        self.rawValue = json
    }

    public var description: String { rawValue }
}

/// Non-empty PNG screenshot bytes for `Answer.png`.
public struct Png: Equatable, Hashable, Sendable {
    public let data: Data

    public init(_ data: Data) throws(ProtocolError) {
        guard !data.isEmpty else {
            throw .invalidLength("answer.png")
        }
        self.data = data
    }

    public init(bytes: [UInt8]) throws(ProtocolError) {
        try self.init(Data(bytes))
    }
}

/// Canonical bare lowercase `type/subtype` MIME type (`<= 255` Unicode scalars, no parameters).
public struct MimeType: Equatable, Hashable, Sendable, CustomStringConvertible {
    public static let maxLength = 255

    public let rawValue: String

    public var isText: Bool { rawValue.hasPrefix("text/") }

    public init(_ mime: String) throws(ProtocolError) {
        if mime.unicodeScalars.count > Self.maxLength {
            throw .invalidLength("representation.mime")
        }
        guard isValidMime(mime) else {
            throw .invalidPattern("representation.mime")
        }
        self.rawValue = mime
    }

    public var description: String { rawValue }
}

private func isMimeFirst(_ b: UInt8) -> Bool {
    (0x61...0x7A).contains(b) || (0x30...0x39).contains(b)
}

private func isMimeRest(_ b: UInt8) -> Bool {
    if isMimeFirst(b) { return true }
    switch b {
    case 0x21, 0x23, 0x24, 0x26, 0x5E, 0x5F, 0x2E, 0x2B, 0x2D:
        return true
    default:
        return false
    }
}

private func isValidMime(_ s: String) -> Bool {
    let bytes = Array(s.utf8)
    guard let slash = bytes.firstIndex(of: 0x2F) else { return false }
    let typePart = bytes[..<slash]
    let subPart = bytes[(slash + 1)...]
    if subPart.contains(0x2F) { return false }
    func isValidPart(_ part: ArraySlice<UInt8>) -> Bool {
        guard let first = part.first, isMimeFirst(first) else { return false }
        return part.dropFirst().allSatisfy(isMimeRest)
    }
    return isValidPart(typePart) && isValidPart(subPart)
}

/// Opus audio channel layout.
public enum AudioChannels: Equatable, Hashable, Sendable, CaseIterable {
    case mono
    case stereo
}

/// The 6 standard 48 kHz Opus frame durations (RFC 6716).
public enum AudioSamples: UInt32, Equatable, Hashable, Sendable, CaseIterable, Comparable {
    case ms2_5 = 120
    case ms5 = 240
    case ms10 = 480
    case ms20 = 960
    case ms40 = 1920
    case ms60 = 2880

    public var count: UInt32 { rawValue }

    public init(samples: UInt32) throws(ProtocolError) {
        guard let matched = AudioSamples(rawValue: samples) else {
            throw .audioSamples(samples)
        }
        self = matched
    }

    public static func < (lhs: AudioSamples, rhs: AudioSamples) -> Bool {
        lhs.rawValue < rhs.rawValue
    }
}

/// Viewer stream toggle for desktop audio playback (`Up.audio`) and microphone (`Up.mic`).
public enum StreamWish: Equatable, Hashable, Sendable, CaseIterable {
    case off
    case on
}

/// Stylus tool type reported on digitizer proximity enter.
public enum TabletTool: Equatable, Hashable, Sendable, CaseIterable {
    case pen
    case eraser
}

/// Stylus barrel switch / squeeze button.
public enum TabletButton: Int, Equatable, Hashable, Sendable, CaseIterable, Comparable {
    /// Primary barrel switch / Apple Pencil Pro Squeeze (`BTN_STYLUS`).
    case stylus = 1
    /// Secondary barrel switch (`BTN_STYLUS2`).
    case stylus2 = 2
    /// Tertiary barrel switch (`BTN_STYLUS3`).
    case stylus3 = 3

    public static func < (lhs: TabletButton, rhs: TabletButton) -> Bool {
        lhs.rawValue < rhs.rawValue
    }
}

/// Raw stylus hardware gesture (`Up.tablet(.gesture(...))`).
public enum TabletGesture: Equatable, Hashable, Sendable, CaseIterable {
    case doubleTap
}
