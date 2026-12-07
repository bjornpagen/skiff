// A session's transport over two Unix sockets: one that takes the control stream, one
// connection a session, and one that takes a lane with each connection.
import Voxl

public struct SocketTransport: Transport {
    public let control: any ByteStream
    private let lane: String

    /// Connects the control stream, at once or not at all (`UnixStream`): a fault is that
    /// nothing listens at `control`, or whatever else the system says of it. `lane` is
    /// the path each lane is a connection to.
    public init(control: String, lane: String) throws(StreamFault) {
        self.control = try UnixStream(connectedTo: control)
        self.lane = lane
    }

    /// A connection to the lane's socket. It waits for nothing, and so returns whether or
    /// not the task that asks was cancelled.
    public func openLane() async throws(StreamFault) -> any ByteStream {
        try UnixStream(connectedTo: lane)
    }
}
