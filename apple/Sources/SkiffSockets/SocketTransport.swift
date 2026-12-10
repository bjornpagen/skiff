import Skiff
import Synchronization

/// Session transport over a `<name>.skiff` control socket and `<name>.skiff-lane` lane socket.
public struct SocketTransport: Transport, Identifiable, Sendable {
    private static let nextID = Atomic<UInt64>(1)

    public let id: UInt64
    private let stream: UnixStream
    private let lane: String

    public var control: any ByteStream { stream }

    public init(control: String, lane: String) throws(StreamFault) {
        self.init(controlStream: try UnixStream(connectedTo: control), lane: lane)
    }

    private init(controlStream: UnixStream, lane: String) {
        self.stream = controlStream
        self.lane = lane
        self.id = Self.nextID.wrappingAdd(1, ordering: .relaxed).oldValue
    }

    /// Connects the control socket off the caller's thread (never blocks `@MainActor`).
    public static func open(control: String, lane: String) async throws(StreamFault)
        -> SocketTransport
    {
        let stream = try await UnixStream.connect(to: control)
        return SocketTransport(controlStream: stream, lane: lane)
    }

    public func openLane() async throws(StreamFault) -> any ByteStream {
        try await UnixStream.connect(to: lane)
    }
}
