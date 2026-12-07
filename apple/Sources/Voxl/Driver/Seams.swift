// What a session runs over, each a seam the host app fills: the two byte streams it hands in,
// the two decoders, and the viewer the session shows things to. Nothing here is a network, a
// codec or a window: `Driver` runs a `Session` over whatever these are.

/// What a read of a stream came to.
public enum Arrived: Equatable, Sendable {
    /// The bytes that arrived, in the stream's order.
    case bytes([UInt8])
    /// The stream ended, and how: nothing is read of it again.
    case ended(String)
}

/// A stream could not be opened or written, and why.
public struct StreamFault: Error, Equatable, Sendable {
    public var why: String

    public init(_ why: String) {
        self.why = why
    }
}

/// A stream of bytes each way, as the host app hands it in.
public protocol ByteStream: Sendable {
    /// What arrives next. One read is asked at a time.
    func read() async -> Arrived
    /// Writes all of `bytes`, in order after what was written before.
    func write(_ bytes: [UInt8]) async throws(StreamFault)
    /// Done with: a read that waits ends (`Arrived.ended`), and none is asked again.
    func close() async
}

/// A session's two byte streams, as the host app hands them in: the control stream, which is
/// there from the first, and the lane, which is opened when the session asks, and again
/// whenever its transport closed it.
public protocol Transport: Sendable {
    var control: any ByteStream { get }
    /// A lane's stream. If the task that asks is cancelled, it returns: with a fault, or with
    /// a stream, which is then closed.
    func openLane() async throws(StreamFault) -> any ByteStream
}

/// A decoder cannot decode, and why.
public struct DecoderFault: Error, Equatable, Sendable {
    public var why: String

    public init(_ why: String) {
        self.why = why
    }
}

/// What came of handing the decoder an update.
public enum Decoded: Equatable, Sendable {
    /// Its picture is out and handed on.
    case shown
    /// The decoder no longer holds what the update is coded against (a system may take a
    /// decoder's session from an app nobody sees), so no picture came of it: the stream is
    /// to come again from a keyframe, with the decoder begun again. A keyframe is coded
    /// against nothing, so this is never said of one.
    case lost
}

/// The session's video decoder, and where its pictures go: what is done with a picture is
/// the decoder's.
public protocol VideoDecoder: Sendable {
    /// A stream of `codec`, the one the session's hello named, starts: the decoder holds
    /// nothing of any stream before it. It is asked with the stream's first update in hand,
    /// which `decode` is handed next: a codec this decoder cannot decode ends the session.
    func begin(codec: String) async throws(DecoderFault)
    /// Decodes one update and hands its picture on, returning once that is done: the daemon
    /// is then told the update was taken, and the next is read. Updates come one at a time,
    /// in the stream's order, the first after each `begin` a keyframe.
    func decode(_ update: VideoUpdate) async throws(DecoderFault) -> Decoded
}

/// The session's audio decoder, and where the desktop's sound goes. A packet it cannot
/// decode is its own to get over (the page's decoder is closed, and the next packet makes
/// another): the session does not end for sound.
///
/// The package has none. The crate links Opus on Linux only, so nothing in the repository
/// makes a packet where the package's tests run, and a decoder here would be held to
/// nothing.
public protocol AudioDecoder: Sendable {
    /// One packet of the desktop's sound (`DesktopAudio`), in the stream's order.
    func play(_ packet: OpusPacket) async
}

/// What a session shows its viewer besides the picture and the sound. Each is awaited before
/// the session goes on, so they arrive in the daemon's order.
public protocol Viewer: Sendable {
    /// The session's hello: its codec, where its files are, its scale.
    func hello(_ hello: Hello) async
    /// The desktop's cursor changed.
    func cursor(_ cursor: Cursor) async
    /// The desktop's clipboard changed.
    func clipboard(_ clipboard: Clipboard) async
    /// Whether the desktop's microphone is this viewer's.
    func microphone(on: Bool) async
    /// Something on the desktop opens a link or a file.
    func open(_ opened: Opened) async
}

/// What a viewer does to a session while it runs. The session's close is the end of the
/// sequence these come in.
public enum Input: Equatable, Sendable {
    /// Says something to the daemon: input, a clipboard, the microphone.
    case say(Say)
    /// Wants the picture, or does not (nobody can see it).
    case wantsVideo(Bool)
    /// Wants the desktop's sound, or does not.
    case wantsSound(Bool)
    /// The viewer's window is this size now.
    case window(WindowSize)
    /// The viewer no longer trusts what it holds of the stream (its screen was hidden): the
    /// stream is to come again from a keyframe.
    case startOver

    var event: Event {
        switch self {
        case .say(let say): .say(say)
        case .wantsVideo(let on): .wantsVideo(on)
        case .wantsSound(let on): .wantsSound(on)
        case .window(let window): .window(window)
        case .startOver: .startOver
        }
    }
}
