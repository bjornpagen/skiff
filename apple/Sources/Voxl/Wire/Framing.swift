// What the lane and the control stream have in common: how bytes are refused, how a message
// is cut out of a stream, and how its fields are read. src/wire.rs is the daemon's side of
// every line here; numbers are big-endian.

/// The numbers the two streams are framed by (src/wire.rs).
public enum Wire {
    /// The longest message, a frame or a control message (`MAX_MESSAGE`).
    public static let maxMessage = 64 << 20
    /// The length written before each frame and each control message: a `u32` (`PREFIX`).
    public static let prefix = 4
    /// The longest message the viewer says to the daemon: one that fits a control message
    /// with its tag (`PAGE_MESSAGE_MOST` in src/relay/session.rs).
    public static let sayMost = maxMessage - 1
}

/// Why bytes are not a message (`Malformed` in src/wire.rs).
public enum Malformed: Error, Equatable, Sendable {
    /// It ends before a field it must hold.
    case truncated
    /// Bytes follow its end.
    case trailing
    /// No message has this tag (here).
    case tag(UInt8)
    /// No track has this byte.
    case track(UInt8)
    /// A video header's flags with a bit no reader knows.
    case flags(UInt8)
    /// A video header with no picture after it.
    case noPicture
    /// Text that is not UTF-8.
    case utf8
    /// A framed length over `Wire.maxMessage`.
    case long(Int)
}

extension Malformed: CustomStringConvertible {
    public var description: String {
        switch self {
        case .truncated: "the message ends early"
        case .trailing: "bytes follow the message"
        case .tag(let tag): "no message has tag \(tag)"
        case .track(let track): "no track has byte \(track)"
        case .flags(let flags): "a video header with flags \(flags)"
        case .noPicture: "a video header with no picture after it"
        case .utf8: "text that is not UTF-8"
        case .long(let length): "a message of \(length) bytes, over the longest"
        }
    }
}

/// Cuts a stream into its messages (the lane's frames, or the control stream's messages): a
/// 4-byte length before each, at most `Wire.maxMessage`.
///
/// It holds only bytes that arrived: a length is checked against the maximum as soon as it
/// is whole, and room grows only as bytes come, never by a length read.
public struct Framer: Sendable {
    private var buffer: [UInt8] = []
    /// Bytes at the front already handed out.
    private var used = 0

    public init() {}

    /// Bytes as they came from the stream.
    public mutating func push(_ bytes: some Sequence<UInt8>) {
        compact()
        buffer.append(contentsOf: bytes)
    }

    /// The next whole message without its length, if one is in; an error is final (the
    /// stream is not framed).
    public mutating func next() throws(Malformed) -> [UInt8]? {
        let unread = buffer[used...]
        guard unread.count >= Wire.prefix else { return nil }
        let length = unread.prefix(Wire.prefix).reduce(0) { $0 << 8 | Int($1) }
        guard length <= Wire.maxMessage else { throw .long(length) }
        let message = unread.dropFirst(Wire.prefix).prefix(length)
        guard message.count == length else { return nil }
        used = message.endIndex
        return Array(message)
    }

    private mutating func compact() {
        buffer.removeFirst(used)
        used = 0
    }
}

/// A message with its length before it, as a lane or the control stream carries it.
func framed(_ message: [UInt8]) -> [UInt8] {
    precondition(message.count <= Wire.maxMessage, "a message of \(message.count) bytes")
    return bigEndian(UInt32(message.count)) + message
}

func bigEndian(_ value: UInt32) -> [UInt8] {
    [UInt8(value >> 24), UInt8(value >> 16 & 0xff), UInt8(value >> 8 & 0xff), UInt8(value & 0xff)]
}

func bigEndian(_ value: UInt16) -> [UInt8] {
    [UInt8(value >> 8), UInt8(value & 0xff)]
}

/// Reads fields from the front of a message.
struct Reader {
    private(set) var rest: ArraySlice<UInt8>

    init(_ bytes: some Sequence<UInt8>) {
        rest = ArraySlice(bytes)
    }

    /// The next `count` bytes.
    mutating func take(_ count: Int) throws(Malformed) -> ArraySlice<UInt8> {
        guard rest.count >= count else { throw .truncated }
        let taken = rest.prefix(count)
        rest = rest.dropFirst(count)
        return taken
    }

    mutating func byte() throws(Malformed) -> UInt8 {
        let one = try take(1)
        return one[one.startIndex]
    }

    mutating func u16() throws(Malformed) -> UInt16 {
        try take(2).reduce(0) { $0 << 8 | UInt16($1) }
    }

    mutating func u32() throws(Malformed) -> UInt32 {
        try take(4).reduce(0) { $0 << 8 | UInt32($1) }
    }

    /// Everything not yet read.
    mutating func remainder() -> [UInt8] {
        defer { rest = [] }
        return Array(rest)
    }

    /// The message ends here.
    func end() throws(Malformed) {
        guard rest.isEmpty else { throw .trailing }
    }
}

/// The text `bytes` are, as UTF-8.
func text(_ bytes: [UInt8]) throws(Malformed) -> String {
    guard let text = String(validating: bytes, as: UTF8.self) else { throw .utf8 }
    return text
}
