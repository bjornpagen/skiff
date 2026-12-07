// A transport with no network in it: the far end of a session's two streams is code in
// this app, which feeds them what a daemon would send and hears what the viewer says.
import Voxl

/// What is on its way to the viewer on one stream: the far end feeds it, and the viewer's
/// reads take it, in order. Closed, its reads end.
actor Played {
    private enum State {
        /// Nobody reads: what was fed and not yet read.
        case holding([Arrived])
        /// A read waits, and nothing is fed.
        case read(CheckedContinuation<Arrived, Never>)
        case closed
    }

    private var state = State.holding([])

    func feed(_ bytes: [UInt8]) {
        switch state {
        case .holding(let fed): state = .holding(fed + [.bytes(bytes)])
        case .read(let reader):
            state = .holding([])
            reader.resume(returning: .bytes(bytes))
        case .closed: break
        }
    }

    func read() async -> Arrived {
        switch state {
        case .holding(let fed):
            guard let first = fed.first else {
                return await withCheckedContinuation { state = .read($0) }
            }
            state = .holding(Array(fed.dropFirst()))
            return first
        case .read: preconditionFailure("a stream is read once at a time")
        case .closed: return .ended("closed")
        }
    }

    func close() {
        if case .read(let reader) = state { reader.resume(returning: .ended("closed")) }
        state = .closed
    }
}

/// One of a replayed session's streams, as the viewer has it: its reads take what the far
/// end fed, and its writes are heard by the far end.
struct ReplayedStream: ByteStream {
    let played: Played
    let heard: @Sendable ([UInt8]) async -> Void

    func read() async -> Arrived {
        await played.read()
    }

    func write(_ bytes: [UInt8]) async throws(StreamFault) {
        await heard(bytes)
    }

    func close() async {
        await played.close()
    }
}

/// A replayed session's transport: its control stream, and a lane each time one is asked
/// for, as a session asks again when its stream starts over.
struct ReplayTransport: Transport {
    let control: any ByteStream
    let lane: @Sendable () async -> ReplayedStream

    func openLane() async throws(StreamFault) -> any ByteStream {
        await lane()
    }
}

/// The messages a replay's far end sends as a daemon does.
enum Daemon {
    /// A replayed session's capability: any 32 bytes are one, and nothing checks these.
    static func capability() -> Down {
        do {
            return .capability(try Capability(bytes: [UInt8](repeating: 7, count: Capability.length)))
        } catch {
            preconditionFailure("32 bytes are a capability: \(error)")
        }
    }

    /// A hello: the stream's codec, files nowhere, and the desktop's scale.
    static func hello(codec: String, scale: Double) -> Down {
        .text(#"{"t":"hello","codec":"\#(codec)","files":{"root":"/","dir":""},"resize":{"scale":\#(scale)}}"#)
    }

    /// The word that the session ends, and why.
    static func close(why: String) -> Down {
        .text(#"{"t":"close","why":"\#(why)"}"#)
    }
}
