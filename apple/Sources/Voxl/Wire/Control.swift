// The control stream: what `voxl attach` joins to the daemon's control socket. Each message
// goes after its length; its first byte says which it is (src/wire.rs).

/// A control message from the daemon to the viewer (`Down` in src/wire.rs).
public enum Down: Equatable, Sendable {
    /// The session's capability: the first message, and only then.
    case capability(Capability)
    /// A lane has attached with it.
    case attached
    /// A text message for the page (its hello, a clipboard, ...), as the page reads it.
    case text(String)
    /// A binary message for the page (a cursor's image, ...).
    case binary([UInt8])

    /// The first byte of a message from the daemon: which it is.
    private enum Tag: UInt8 {
        case capability = 1
        case attached = 2
        case text = 3
        case binary = 4
    }

    /// As the control stream carries it, after its length.
    public var encoded: [UInt8] {
        switch self {
        case .capability(let capability): [Tag.capability.rawValue] + capability.bytes
        case .attached: [Tag.attached.rawValue]
        case .text(let text): [Tag.text.rawValue] + Array(text.utf8)
        case .binary(let bytes): [Tag.binary.rawValue] + bytes
        }
    }

    /// Reads one message, as `Framer.next` gives it (without its length).
    public init(decoding bytes: some Sequence<UInt8>) throws(Malformed) {
        var reader = Reader(bytes)
        let byte = try reader.byte()
        guard let tag = Tag(rawValue: byte) else { throw .tag(byte) }
        switch tag {
        case .capability:
            self = .capability(try Capability(bytes: reader.remainder()))
        case .attached:
            try reader.end()
            self = .attached
        case .text:
            self = .text(try Voxl.text(reader.remainder()))
        case .binary:
            self = .binary(reader.remainder())
        }
    }
}

/// A control message from the viewer to the daemon (`Up` in src/wire.rs).
public enum Up: Equatable, Sendable {
    /// A text message from the page (input, a clipboard, ...), as the page wrote it.
    case text(String)
    /// A binary message from the page (the microphone, a clipboard image).
    case binary([UInt8])
    /// The viewer took a lane message: the one named `sequence` is done with (an update
    /// decoded and its picture handed on, a packet handed to the audio decoder), and so is
    /// every message the lane carried before it.
    case took(FrameSequence)

    /// The first byte of a message from the viewer: which it is.
    private enum Tag: UInt8 {
        case text = 1
        case binary = 2
        case took = 3
    }

    /// As the control stream carries it, after its length.
    public var encoded: [UInt8] {
        switch self {
        case .text(let text): [Tag.text.rawValue] + Array(text.utf8)
        case .binary(let bytes): [Tag.binary.rawValue] + bytes
        case .took(let sequence): [Tag.took.rawValue] + bigEndian(sequence.value)
        }
    }

    /// Reads one message, as `Framer.next` gives it (without its length).
    public init(decoding bytes: some Sequence<UInt8>) throws(Malformed) {
        var reader = Reader(bytes)
        let byte = try reader.byte()
        guard let tag = Tag(rawValue: byte) else { throw .tag(byte) }
        switch tag {
        case .text:
            self = .text(try Voxl.text(reader.remainder()))
        case .binary:
            self = .binary(reader.remainder())
        case .took:
            self = .took(FrameSequence(try reader.u32()))
            try reader.end()
        }
    }
}

/// One side's messages on a stream that frames them: each is written after its length, and
/// read from the bytes a `Framer` cut out.
public protocol Framed {
    /// The message without its length.
    var encoded: [UInt8] { get }
}

extension Down: Framed {}
extension Up: Framed {}
extension Frame: Framed {}

extension Framed {
    /// The message as its stream carries it: its length, then itself.
    public var framed: [UInt8] {
        Voxl.framed(encoded)
    }
}
