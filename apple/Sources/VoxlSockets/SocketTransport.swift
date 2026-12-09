import Synchronization
import Voxl

/// Session transport over a `<name>.voxl` control socket and `<name>.voxl-lane` lane socket.
public struct SocketTransport: Transport, Identifiable, Sendable {
    private static let nextID = Atomic<UInt64>(1)

    public let id: UInt64
    private let stream: UnixStream
    private let lane: String

    public var control: any ByteStream { stream }

    public init(control: String, lane: String) throws(StreamFault) {
        stream = try UnixStream(connectedTo: control)
        self.lane = lane
        id = Self.nextID.wrappingAdd(1, ordering: .relaxed).oldValue
    }

    public func openLane() async throws(StreamFault) -> any ByteStream {
        try UnixStream(connectedTo: lane)
    }
}
