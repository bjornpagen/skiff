import Darwin
import Dispatch
import Foundation
import Skiff
import SkiffWire

/// Unix domain socket `FramedByteStream` backed by ONE reused growable read buffer
/// drained until `EAGAIN` directly into `SkiffWire.Framer`.
///
/// Zero per-read heap allocations on steady-state reads.
public final class UnixStream: FramedByteStream, @unchecked Sendable {
    private static let maxReadBufferBytes = 256 * 1024
    /// Maximum UTF-8 byte length of a Unix socket path on Darwin (`sizeof(sun_path) - 1 == 103`).
    public static let maxSunPathBytes = MemoryLayout.size(ofValue: sockaddr_un().sun_path) - 1
    private static let connectQueue = DispatchQueue(
        label: "skiff.socket.connect", qos: .userInitiated, attributes: .concurrent)

    private let descriptor: Int32
    private let reads = DispatchQueue(label: "skiff.socket.reads")
    private let writes = DispatchQueue(label: "skiff.socket.writes")

    // Owned exclusively by `reads` serial queue.
    private var readBuffer: [UInt8]
    private var framer = Framer()
    private var eofReason: String?

    /// Connects a Unix domain socket off the caller's thread (never blocks `@MainActor` or
    /// Swift's cooperative thread pool).
    public static func connect(to path: String) async throws(StreamFault) -> UnixStream {
        let connected: Result<UnixStream, StreamFault> = await withCheckedContinuation { done in
            connectQueue.async {
                done.resume(
                    returning: Result { () throws(StreamFault) in
                        try UnixStream(connectedTo: path)
                    })
            }
        }
        return try connected.get()
    }

    public convenience init(connectedTo path: String) throws(StreamFault) {
        let name = Array(path.utf8)
        guard name.count <= Self.maxSunPathBytes else {
            throw StreamFault(
                "the path exceeds the \(Self.maxSunPathBytes)-byte Unix socket limit")
        }
        var address = sockaddr_un()
        guard let sunPathOffset = MemoryLayout<sockaddr_un>.offset(of: \.sun_path) else {
            throw StreamFault("unable to determine sockaddr_un.sun_path offset")
        }
        address.sun_len = UInt8(sunPathOffset + name.count + 1)
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { buf in
            for (index, byte) in name.enumerated() {
                buf[index] = byte
            }
            buf[name.count] = 0
        }
        let sockLen = socklen_t(address.sun_len)
        try self.init(owning: Int32(try checked(Int(socket(AF_UNIX, SOCK_STREAM, 0)))))
        _ = try checked {
            withUnsafePointer(to: &address) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                    Int(Darwin.connect(descriptor, sa, sockLen))
                }
            }
        }
    }

    init(owning descriptor: Int32) throws(StreamFault) {
        let initialCapacity: Int
        do throws(StreamFault) {
            var on: Int32 = 1
            _ = try checked(
                Int(setsockopt(
                    descriptor, SOL_SOCKET, SO_NOSIGPIPE, &on,
                    socklen_t(MemoryLayout<Int32>.size))))
            var size: Int32 = 0
            var length = socklen_t(MemoryLayout<Int32>.size)
            _ = try checked(Int(getsockopt(descriptor, SOL_SOCKET, SO_RCVBUF, &size, &length)))
            initialCapacity = min(Self.maxReadBufferBytes, max(64 * 1024, Int(size)))
        } catch {
            Darwin.close(descriptor)
            throw error
        }
        self.descriptor = descriptor
        self.readBuffer = [UInt8](repeating: 0, count: initialCapacity)
    }

    deinit {
        Darwin.close(descriptor)
    }

    /// Reads raw bytes using the reused buffer, returning only the bytes actually received.
    public func read() async -> Arrived {
        await withCheckedContinuation { done in
            reads.async { done.resume(returning: self.receiveRaw()) }
        }
    }

    /// Reads the next complete varint-framed payload by draining socket bytes directly into
    /// `SkiffWire.Framer` using the reused growable read buffer until `EAGAIN`.
    public func readMessage() async -> FramedArrived {
        await withCheckedContinuation { done in
            reads.async { done.resume(returning: self.receiveMessage()) }
        }
    }

    public func write(_ data: Data) async throws(StreamFault) {
        let wrote: Result<Void, StreamFault> = await withCheckedContinuation { done in
            writes.async {
                done.resume(returning: Result { () throws(StreamFault) in try self.send(data) })
            }
        }
        try wrote.get()
    }

    public func close() async {
        _ = shutdown(descriptor, SHUT_RDWR)
    }

    // MARK: Private (`reads` queue only)

    private func receiveRaw() -> Arrived {
        let capacity = readBuffer.count
        do throws(StreamFault) {
            let count = try checked {
                readBuffer.withUnsafeMutableBytes { buf in
                    recv(descriptor, buf.baseAddress, capacity, 0)
                }
            }
            if count == 0 { return .ended("the connection closed") }
            return .data(Data(readBuffer[0..<count]))
        } catch {
            return .ended(error.why)
        }
    }

    private func receiveMessage() -> FramedArrived {
        while true {
            do throws(ProtocolError) {
                if let frame = try framer.nextFrame() {
                    return .message(frame)
                }
            } catch {
                return .malformed(error)
            }

            if let reason = eofReason {
                do throws(ProtocolError) {
                    try framer.finish()
                    return .ended(reason)
                } catch {
                    return .malformed(error)
                }
            }

            // Wait for at least one chunk, then drain non-blockingly until EAGAIN.
            var flags: Int32 = 0
            while true {
                let capacity = readBuffer.count
                let n: Int = readBuffer.withUnsafeMutableBytes { buf in
                    while true {
                        let r = recv(descriptor, buf.baseAddress, capacity, flags)
                        if r >= 0 { return r }
                        if errno == EINTR { continue }
                        return -1
                    }
                }
                if n > 0 {
                    framer.push(readBuffer[0..<n])
                    if n == capacity && capacity < Self.maxReadBufferBytes {
                        readBuffer.append(
                            contentsOf: repeatElement(
                                0, count: min(capacity, Self.maxReadBufferBytes - capacity)))
                    }
                    flags = MSG_DONTWAIT
                    continue
                }
                if n == 0 {
                    eofReason = "the connection closed"
                    break
                }
                let err = errno
                if flags == MSG_DONTWAIT && (err == EAGAIN || err == EWOULDBLOCK) {
                    break
                }
                eofReason = String(cString: strerror(err))
                break
            }
        }
    }

    // MARK: Private (`writes` queue only)

    private func send(_ data: Data) throws(StreamFault) {
        guard !data.isEmpty else { return }
        let fault: StreamFault? = data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return nil }
            var sent = 0
            while sent < raw.count {
                let remaining = raw.count - sent
                do throws(StreamFault) {
                    sent += try checked {
                        Darwin.send(descriptor, base.advanced(by: sent), remaining, 0)
                    }
                } catch {
                    return error
                }
            }
            return nil
        }
        if let fault { throw fault }
    }
}

private func checked(_ call: () -> Int) throws(StreamFault) -> Int {
    while true {
        let count = call()
        if count >= 0 { return count }
        if errno != EINTR { throw StreamFault(String(cString: strerror(errno))) }
    }
}

private func checked(_ result: Int) throws(StreamFault) -> Int {
    try checked { result }
}
