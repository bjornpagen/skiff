import Darwin
import Foundation
import Skiff
import SkiffWire
import Testing

@testable import SkiffSockets

private final class Folder {
    let path: String

    init() throws {
        // Keep test Unix socket paths well below Darwin's 103-byte sockaddr_un.sun_path limit.
        let url = URL(fileURLWithPath: "/tmp", isDirectory: true)
            .appendingPathComponent("skiff-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
        path = url.path
    }

    deinit {
        try? FileManager.default.removeItem(atPath: path)
    }

    var listing: [String] {
        get throws { try FileManager.default.contentsOfDirectory(atPath: path) }
    }
}

private final class Listening {
    struct Failed: Error { let what: String }
    private let descriptor: Int32

    init(at path: String, queue: Int32 = SOMAXCONN) throws {
        let name = Array(path.utf8)
        let address = [UInt8(2 + name.count + 1), UInt8(AF_UNIX)] + name + [0]
        descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        let bound = address.withUnsafeBytes {
            bind(descriptor, $0.bindMemory(to: sockaddr.self).baseAddress, socklen_t(address.count))
        }
        guard bound == 0, listen(descriptor, queue) == 0 else {
            throw Failed(what: "\(path): \(String(cString: strerror(errno)))")
        }
    }

    deinit { close(descriptor) }

    func accept() throws -> UnixStream {
        let accepted = Darwin.accept(descriptor, nil, nil)
        guard accepted >= 0 else { throw Failed(what: String(cString: strerror(errno))) }
        return try UnixStream(owning: accepted)
    }
}

private func read(_ count: Int, of stream: UnixStream) async -> Data {
    var all = Data()
    while all.count < count {
        switch await stream.read() {
        case .data(let chunk): all.append(chunk)
        case .ended: return all
        }
    }
    return all
}

@Suite struct TheSockets {
    private func connection(in folder: Folder) throws -> (near: UnixStream, far: UnixStream) {
        let path = "\(folder.path)/socket"
        let listening = try Listening(at: path)
        let near = try UnixStream(connectedTo: path)
        return (near, try listening.accept())
    }

    @Test func rawBytesArriveBothWaysAndCloseDrainsCleanly() async throws {
        var rng = Xorshift(0x3C6E_F372_FE94_F82B)
        for _ in 0..<10 {
            let folder = try Folder()
            let (near, far) = try connection(in: folder)
            let up = rng.data(rng.range(100, 60_000))
            let down = rng.data(rng.range(100, 60_000))
            async let wroteUp: Void = near.write(up)
            async let wroteDown: Void = far.write(down)
            async let cameUp = read(up.count, of: far)
            async let cameDown = read(down.count, of: near)
            #expect(await cameUp == up)
            #expect(await cameDown == down)
            try await wroteUp
            try await wroteDown
            await near.close()
            guard case .ended = await far.read() else {
                Issue.record("expected EOF after close")
                continue
            }
        }
    }

    @Test func framedReadMessageReusesBufferAcrossBurstsAndLargeFrames() async throws {
        var rng = Xorshift(0x9B05_688C_2B3E_6C1F)
        let folder = try Folder()
        let (near, far) = try connection(in: folder)

        // Mix of tiny control frames and >160 KiB video-sized frames to exercise buffer growth + draining.
        let payloads: [Data] = [
            Data([1]),
            rng.data(300),
            rng.data(180_000),
            Data(),
            rng.data(4096),
            rng.data(140_000),
        ]
        var wire = Data()
        for payload in payloads {
            try writeFramedBytes(payload, into: &wire)
        }

        async let sendTask: Void = {
            try await near.write(wire)
            await near.close()
        }()

        var received: [Data] = []
        while true {
            switch await far.readMessage() {
            case .message(let payload): received.append(payload)
            case .ended: break
            case .malformed(let err):
                Issue.record("unexpected malformed: \(err)")
                break
            }
            if received.count == payloads.count { break }
        }
        guard case .ended = await far.readMessage() else {
            Issue.record("expected clean EOF after final message")
            return
        }
        try await sendTask
        #expect(received == payloads)
    }

    @Test func completedFrameDoesNotWaitForTheSocketToGoQuiet() async throws {
        var sockets: [Int32] = [-1, -1]
        try #require(socketpair(AF_UNIX, SOCK_STREAM, 0, &sockets) == 0)
        defer { close(sockets[1]) }
        let reader = try UnixStream(owning: sockets[0])
        var capacity: Int32 = 512 * 1024
        for (fd, option) in [(sockets[0], SO_RCVBUF), (sockets[1], SO_SNDBUF)] {
            let status = setsockopt(fd, SOL_SOCKET, option, &capacity, socklen_t(MemoryLayout<Int32>.size))
            try #require(status == 0)
        }
        let first = Data([1])
        let second = Data(repeating: 7, count: 300_000)
        var wire = Data()
        try writeFramedBytes(first, into: &wire)
        try writeFramedBytes(second, into: &wire)
        let sent = wire.withUnsafeBytes { send(sockets[1], $0.baseAddress, $0.count, MSG_DONTWAIT) }
        try #require(sent == wire.count)

        #expect(await reader.readMessage() == .message(first))
        // The later picture exceeds even the maximum read chunk. Returning the first
        // message promptly must leave the rest subject to kernel backpressure.
        var byte: UInt8 = 0
        let unread = recv(sockets[0], &byte, 1, MSG_PEEK | MSG_DONTWAIT)
        #expect(unread == 1)
        #expect(await reader.readMessage() == .message(second))
    }

    @Test func framedReadMessageReportsTruncatedAndOverlongErrors() async throws {
        // Truncated frame at EOF.
        do {
            let folder = try Folder()
            let (near, far) = try connection(in: folder)
            try await near.write(Data([0x10, 0x01, 0x02]))
            await near.close()
            #expect(await far.readMessage() == .malformed(.truncated))
        }
        // Overlong varint rejected immediately without EOF.
        do {
            let folder = try Folder()
            let (near, far) = try connection(in: folder)
            try await near.write(Data([UInt8](repeating: 0x80, count: 10)))
            #expect(await far.readMessage() == .malformed(.overlongVarint))
            await near.close()
        }
    }

    @Test func socketTransportIDsStrictlyIncreaseAndAsyncConnectAndSunPathBound() async throws {
        let folder = try Folder()
        let controlPath = "\(folder.path)/desk.skiff"
        let lanePath = "\(folder.path)/desk.skiff-lane"
        let listeningControl = try Listening(at: controlPath)
        let listeningLane = try Listening(at: lanePath)
        let t1 = try SocketTransport(control: controlPath, lane: lanePath)
        let t2 = try await SocketTransport.open(control: controlPath, lane: lanePath)
        #expect(t2.id > t1.id)
        let lane = try await t2.openLane()
        await lane.close()
        await t1.control.close()
        await t2.control.close()
        _ = (listeningControl, listeningLane)

        // Paths exceeding sockaddr_un.sun_path (103 bytes + NUL) are rejected cleanly.
        let tooLong = "/" + String(repeating: "a", count: UnixStream.maxSunPathBytes)
        #expect(tooLong.utf8.count == UnixStream.maxSunPathBytes + 1)
        #expect(throws: StreamFault.self) {
            _ = try UnixStream(connectedTo: tooLong)
        }
    }
}

@Suite struct TheMounts {
    @Test func mountsDistinguishesNoneOneAndMultiple() {
        #expect(Mounts(in: []) == .none)
        #expect(Mounts(in: ["a.skiff", "b.skiff-lane", ".skiff", ".skiff-lane"]) == .none)
        #expect(
            Mounts(in: ["desk.skiff", "desk.skiff-lane", "other.tmp"]) == .one(Mount(name: "desk")))
        #expect(
            Mounts(in: ["a.skiff", "a.skiff-lane", "b.skiff", "b.skiff-lane"]) == .multiple)
    }
}

@Test func mountRequestUsesOnlyTheProvidersPrivateFile() throws {
    let dir = try Folder()
    let path = dir.path + "/desktop.request"
    #expect(chmod(dir.path, 0o700) == 0)
    #expect(!MountRequest.send(in: dir.path))
    #expect(try dir.listing.isEmpty)
    let fd = open(path, O_CREAT | O_EXCL | O_RDWR, 0o600)
    defer { close(fd) }
    try #require(fd >= 0)
    #expect(MountRequest.send(in: dir.path))
    #expect(MountRequest.send(in: dir.path))
    #expect(lseek(fd, 0, SEEK_END) == 1)
    #expect(unlink(path) == 0)
    #expect(symlink("/dev/null", path) == 0)
    #expect(!MountRequest.send(in: dir.path))
}
