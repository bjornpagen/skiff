// One connection of a Unix socket, as a session's stream (`ByteStream`).
//
// The connection is the system's and so is everything about it that changes: what has
// arrived, what waits to be sent, whether it is closed. A read is the system's `recv` and a
// write its `send`, each waiting where the system makes it wait, on a queue of the stream's
// own so that no task's thread waits with it; closing is the system's `shutdown`, which ends
// a `recv` or a `send` that waits. The stream holds nothing but the connection.
//
// It has run on a Mac, in the package's tests, against sockets the tests listen at. On an
// iPhone or iPad it has never run.
import Darwin
import Dispatch
import Voxl

public final class UnixStream: ByteStream {
    private let descriptor: Int32
    /// The most one read brings: what the connection's receive buffer holds, as the system
    /// says of it, which is the most that can be waiting.
    private let most: Int
    private let reads = DispatchQueue(label: "voxl.socket.reads")
    private let writes = DispatchQueue(label: "voxl.socket.writes")

    /// A connection to whatever listens at `path`. It is made at once or not at all: a
    /// connection to a Unix socket waits for nobody, and where nothing listens, or what
    /// listens has all the connections waiting that it lets wait, the system refuses it.
    public convenience init(connectedTo path: String) throws(StreamFault) {
        let name = Array(path.utf8)
        // A Unix socket's address: its length in one byte, its family, its path, and a
        // zero. A path the one byte cannot count is no socket's.
        guard let length = UInt8(exactly: 2 + name.count + 1) else {
            throw StreamFault("\(path): longer than the path of a socket can be")
        }
        let address = [length, UInt8(AF_UNIX)] + name + [0]
        do throws(StreamFault) {
            try self.init(owning: Int32(try said(Int(socket(AF_UNIX, SOCK_STREAM, 0)))))
            _ = try said {
                address.withUnsafeBytes {
                    Int(connect(
                        descriptor, $0.bindMemory(to: sockaddr.self).baseAddress,
                        socklen_t(address.count)))
                }
            }
        } catch {
            throw StreamFault("\(path): \(error.why)")
        }
    }

    /// The stream of a socket, connected or about to be, which is the stream's from here:
    /// it is closed when the stream goes, and here if the stream cannot be made of it.
    init(owning descriptor: Int32) throws(StreamFault) {
        do throws(StreamFault) {
            // A write to a connection the far side let go is a fault, not a signal that
            // ends the app.
            var on: Int32 = 1
            _ = try said(
                Int(setsockopt(
                    descriptor, SOL_SOCKET, SO_NOSIGPIPE, &on,
                    socklen_t(MemoryLayout<Int32>.size))))
            var size: Int32 = 0
            var length = socklen_t(MemoryLayout<Int32>.size)
            _ = try said(Int(getsockopt(descriptor, SOL_SOCKET, SO_RCVBUF, &size, &length)))
            most = Int(size)
        } catch {
            Darwin.close(descriptor)
            throw error
        }
        self.descriptor = descriptor
    }

    deinit {
        Darwin.close(descriptor)
    }

    public func read() async -> Arrived {
        await withCheckedContinuation { done in
            reads.async { done.resume(returning: self.receive()) }
        }
    }

    public func write(_ bytes: [UInt8]) async throws(StreamFault) {
        let wrote: Result<Void, StreamFault> = await withCheckedContinuation { done in
            writes.async {
                done.resume(returning: Result { () throws(StreamFault) in try self.send(bytes) })
            }
        }
        try wrote.get()
    }

    /// Closes the connection both ways. A read or a write that waits ends, and each one
    /// after it ends at once; the far side reads the connection's end, after all that was
    /// written before it.
    public func close() async {
        // The one thing this can say is that the connection is closed already.
        _ = shutdown(descriptor, SHUT_RDWR)
    }

    private func receive() -> Arrived {
        var bytes = [UInt8](repeating: 0, count: most)
        do throws(StreamFault) {
            let count = try said { recv(descriptor, &bytes, most, 0) }
            if count == 0 { return .ended("the connection closed") }
            bytes.removeSubrange(count...)
            return .bytes(bytes)
        } catch {
            return .ended(error.why)
        }
    }

    private func send(_ bytes: [UInt8]) throws(StreamFault) {
        var sent = 0
        while sent < bytes.count {
            sent += try said {
                bytes[sent...].withUnsafeBytes { Darwin.send(descriptor, $0.baseAddress, $0.count, 0) }
            }
        }
    }
}

/// What a call of the system's says: a count, or a fault with the system's words for what
/// went wrong. A call that a signal interrupted is made again.
private func said(_ call: () -> Int) throws(StreamFault) -> Int {
    while true {
        let count = call()
        if count >= 0 { return count }
        if errno != EINTR { throw StreamFault(String(cString: strerror(errno))) }
    }
}

private func said(_ result: Int) throws(StreamFault) -> Int {
    try said { result }
}
