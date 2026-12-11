import Foundation
import SkiffWire

/// Result of one raw read from a `ByteStream`.
public enum Arrived: Equatable, Sendable {
    case data(Data)
    case ended(String)
}

/// Result of reading one complete varint-framed payload from a `ByteStream`.
public enum FramedArrived: Equatable, Sendable {
    case message(Data)
    case ended(String)
    case malformed(ProtocolError)
}

/// Failure opening or writing a byte stream.
public struct StreamFault: Error, Equatable, Sendable {
    public var why: String

    public init(_ why: String) {
        self.why = why
    }
}

/// A bidirectional byte stream.
public protocol ByteStream: Sendable {
    /// Reads the next available bytes. One read is issued at a time.
    func read() async -> Arrived
    /// Writes all of `data` in order.
    func write(_ data: Data) async throws(StreamFault)
    /// Closes the stream so pending and future reads end.
    func close() async
}

/// Optional fast-path protocol for streams that frame directly out of a reused read buffer.
public protocol FramedByteStream: ByteStream {
    /// Reads the next complete varint-framed message payload using the stream's reused buffer.
    func readMessage() async -> FramedArrived
}

/// Control + lane socket factory for a session.
public protocol Transport: Sendable {
    var control: any ByteStream { get }
    func openLane() async throws(StreamFault) -> any ByteStream
}

/// Video decoder failure.
public struct DecoderFault: Error, Equatable, Sendable {
    public var why: String

    public init(_ why: String) {
        self.why = why
    }
}

/// Outcome of decoding one AV1 frame.
public enum Decoded: Equatable, Sendable {
    case shown
    case lost
}

/// Video decoder seam: configured once from `Open.codec`, then decodes `Frame`s one at a time.
public protocol VideoDecoder: Sendable {
    func configure(codec: Codec) async throws(DecoderFault)
    func decode(_ frame: Frame) async throws(DecoderFault) -> Decoded
}

/// Audio output seam for incoming 48 kHz Opus packets.
public protocol AudioOutput: Sendable {
    func play(_ packet: AudioPacket) async
}

/// Viewer callback seam for non-video control events, awaited in stream order.
public protocol Viewer: Sendable {
    func opened(_ open: Open) async
    func cursor(_ cursor: Cursor) async
    func selection(_ selection: Selection) async
    func openTarget(_ target: OpenTarget) async
    func audioStatus(_ status: AudioStatus) async
    func micStatus(_ status: AudioStatus) async
}

/// Commands fed by the viewer UI into a running `Driver`.
public enum SessionInput: Equatable, Sendable {
    case say(Up)
    case display(DisplayWish)
    case wantsVideo(Bool)
    case wantsAudio(Bool)
}
