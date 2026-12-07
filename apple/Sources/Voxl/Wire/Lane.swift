// The lane: one stream that carries the picture and the sound, one way. The viewer sends
// the session's capability and what it holds of the stream, and nothing else ever; then
// the daemon sends frames (src/wire.rs).

/// A lane message's name: the session's count of the messages its lanes were sent, video
/// and audio alike, which the viewer says back when it took the message (`Up.took`).
/// Names are matched, never ordered (`Sequence` in src/wire.rs).
public struct FrameSequence: Hashable, Sendable {
    public var value: UInt32

    public init(_ value: UInt32) {
        self.value = value
    }

    /// The name of the message after this one: it wraps.
    public var next: FrameSequence {
        FrameSequence(value &+ 1)
    }
}

/// A coded picture's number: the capture it was coded from, as the daemon counts them
/// (`Version` in src/wire.rs). It names a picture, not a lane message.
public struct Version: Hashable, Sendable {
    public var value: UInt32

    public init(_ value: UInt32) {
        self.value = value
    }
}

/// What a viewer holds of the stream: the picture of a frame its lanes carried, if every
/// frame of the stream up to it reached the viewer, in order, and was handed to the
/// decoder. A lane says it as it attaches, after the capability (`Holds` in src/wire.rs).
public enum Holds: Hashable, Sendable {
    /// Nothing it can go on from: it starts on a keyframe.
    case nothing
    /// The stream's frames from a keyframe through the one named here.
    case through(Version)

    /// The first byte of what a lane says its viewer holds: which it is.
    private enum Tag: UInt8 {
        case nothing = 0
        case through = 1
    }

    /// As a lane's first bytes carry it, after the capability: its tag, and the version it
    /// holds through, if any. It goes after no length: its tag says how long it is.
    public var encoded: [UInt8] {
        switch self {
        case .nothing: [Tag.nothing.rawValue]
        case .through(let version): [Tag.through.rawValue] + bigEndian(version.value)
        }
    }

    /// How many bytes follow the tag `tag`, which a reader of a lane reads before it reads
    /// them.
    public static func after(tag: UInt8) throws(Malformed) -> Int {
        guard let tag = Tag(rawValue: tag) else { throw .tag(tag) }
        switch tag {
        case .nothing: return 0
        case .through: return 4
        }
    }

    /// Reads it whole: its tag and exactly what follows it.
    public init(decoding bytes: some Sequence<UInt8>) throws(Malformed) {
        var reader = Reader(bytes)
        let byte = try reader.byte()
        guard let tag = Tag(rawValue: byte) else { throw .tag(byte) }
        switch tag {
        case .nothing: self = .nothing
        case .through: self = .through(Version(try reader.u32()))
        }
        try reader.end()
    }
}

/// A lane's first bytes, and the only ones a viewer ever sends on it: the session's
/// capability, then what the viewer holds of the stream.
public struct LaneOpening: Equatable, Sendable {
    public var capability: Capability
    public var holds: Holds

    public init(capability: Capability, holds: Holds) {
        self.capability = capability
        self.holds = holds
    }

    /// As the lane carries it. The bytes hold a copy of the capability: whoever writes them
    /// drops them once written.
    public var encoded: [UInt8] {
        capability.bytes + holds.encoded
    }

    /// Reads it whole, as the daemon reads a lane's first bytes: the capability, the tag,
    /// and exactly what the tag says follows it.
    public init(decoding bytes: some Sequence<UInt8>) throws(Malformed) {
        var reader = Reader(bytes)
        capability = try Capability(bytes: try reader.take(Capability.length))
        holds = try Holds(decoding: reader.remainder())
    }
}

/// What a frame is. Its byte is the page's type byte of the same message (`bin.video` and
/// `bin.audio` in web/src/wire.json).
public enum Track: UInt8, CaseIterable, Sendable {
    /// One video update: its header and its AV1 temporal unit.
    case video = 1
    /// One Opus packet.
    case audio = 2
}

/// A frame on the lane, daemon to viewer, after its length: its name, then the page's
/// message as it is, its track's byte and then its bytes. The lane is a stream: every
/// frame arrives whole, in the order sent.
public struct Frame: Equatable, Sendable {
    public var sequence: FrameSequence
    public var message: Message

    /// What a frame carries: what its track's byte says, read.
    public enum Message: Equatable, Sendable {
        case video(VideoUpdate)
        case audio(OpusPacket)
    }

    public init(sequence: FrameSequence, message: Message) {
        self.sequence = sequence
        self.message = message
    }

    /// As the lane carries it, without its length.
    public var encoded: [UInt8] {
        switch message {
        case .video(let update):
            bigEndian(sequence.value) + [Track.video.rawValue] + update.encoded
        case .audio(let packet):
            bigEndian(sequence.value) + [Track.audio.rawValue] + packet.bytes
        }
    }

    /// Reads one frame, as `Framer.next` gives it (without its length). An update is its
    /// header and a picture: one cut short of either, or with flags no reader knows, is no
    /// frame.
    public init(decoding bytes: some Sequence<UInt8>) throws(Malformed) {
        var reader = Reader(bytes)
        sequence = FrameSequence(try reader.u32())
        let byte = try reader.byte()
        guard let track = Track(rawValue: byte) else { throw .track(byte) }
        switch track {
        case .video: message = .video(try VideoUpdate(decoding: reader.remainder()))
        case .audio: message = .audio(OpusPacket(reader.remainder()))
        }
    }
}

/// One Opus packet of the desktop's sound, as the daemon coded it: 48 kHz, two channels,
/// a frame of 480 samples (`desktopAudio` in web/src/wire.json).
public struct OpusPacket: Equatable, Sendable {
    public var bytes: [UInt8]

    public init(_ bytes: [UInt8]) {
        self.bytes = bytes
    }
}

/// What a video frame is coded as (`Coding` in src/wire.rs): its header's flags byte, the
/// keyframe's bit and no other.
public enum Coding: UInt8, CaseIterable, Sendable {
    /// From the frames before it.
    case delta = 0
    /// From nothing: a viewer starts on it.
    case key = 1
}

/// The daemon's time for a video frame, as the frame carries it: from when what it shows
/// could first be captured to its send, in tenths of a millisecond (`Pipe` in src/wire.rs).
public struct PipeTime: Hashable, Sendable {
    public var tenthsOfAMillisecond: UInt32

    public init(tenthsOfAMillisecond: UInt32) {
        self.tenthsOfAMillisecond = tenthsOfAMillisecond
    }
}

/// A video update, read: what its header says (`Header` in src/wire.rs: flags, the version,
/// pipe), and the picture after it, one AV1 temporal unit, never empty.
public struct VideoUpdate: Equatable, Sendable {
    public let coding: Coding
    /// The capture the picture was coded from.
    public let version: Version
    public let pipe: PipeTime
    /// One AV1 temporal unit, as raw OBUs: at least a byte.
    public let picture: [UInt8]

    /// The AV1 temporal unit starts this far into an update.
    public static let headerLength = 9

    /// Why a picture is none an update carries.
    public struct NoPicture: Error, Equatable, Sendable {}

    public init(coding: Coding, version: Version, pipe: PipeTime, picture: [UInt8]) throws(NoPicture) {
        guard !picture.isEmpty else { throw NoPicture() }
        self.coding = coding
        self.version = version
        self.pipe = pipe
        self.picture = picture
    }

    /// What a viewer holds of the stream once this update is handed to its decoder: the
    /// stream through this picture (`Holds::Through` of the header's version, as the relay
    /// keeps it for the lane it opens next).
    public var holds: Holds {
        .through(version)
    }

    /// Flags, then the version, then pipe, then the picture.
    public var encoded: [UInt8] {
        [coding.rawValue] + bigEndian(version.value) + bigEndian(pipe.tenthsOfAMillisecond) + picture
    }

    /// What a video frame's bytes are. Bytes too few for a header, a flags byte with any
    /// bit set but the keyframe's, and a header with no picture after it, are refused, in
    /// that order, as `Header::read` in src/wire.rs refuses them.
    public init(decoding bytes: some Sequence<UInt8>) throws(Malformed) {
        var reader = Reader(bytes)
        var header = Reader(try reader.take(VideoUpdate.headerLength))
        let flags = try header.byte()
        guard let coding = Coding(rawValue: flags) else { throw .flags(flags) }
        self.coding = coding
        version = Version(try header.u32())
        pipe = PipeTime(tenthsOfAMillisecond: try header.u32())
        picture = reader.remainder()
        guard !picture.isEmpty else { throw .noPicture }
    }
}
