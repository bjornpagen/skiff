// The transport over Unix sockets, against Unix sockets: each test listens in a folder of
// its own, and its far side of a connection is the same stream the app's side is. Nothing
// waits for time: what a test waits for is a read, a write or a connection's end.
import Darwin
import Foundation
import Testing
import Voxl

@testable import VoxlSockets

/// A folder of the test's own, gone with it.
private final class Folder {
    let path: String

    init() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(
            "voxl-\(UUID().uuidString)")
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

/// A Unix socket that listens at a path, as whatever mounts a desktop does. It lets `queue`
/// connections wait to be accepted, as the system counts them.
private final class Listening {
    struct Failed: Error {
        let what: String
    }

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

    deinit {
        close(descriptor)
    }

    /// The far side of a connection that was made: it waits for none.
    func accept() throws -> UnixStream {
        let accepted = Darwin.accept(descriptor, nil, nil)
        guard accepted >= 0 else { throw Failed(what: String(cString: strerror(errno))) }
        return try UnixStream(owning: accepted)
    }
}

/// What a stream brings until `count` bytes came, or less if it ended first.
private func read(_ count: Int, of stream: UnixStream) async -> [UInt8] {
    var all: [UInt8] = []
    while all.count < count {
        switch await stream.read() {
        case .bytes(let bytes): all += bytes
        case .ended: return all
        }
    }
    return all
}

/// Everything a stream brings before it ends.
private func readAll(of stream: UnixStream) async -> [UInt8] {
    await read(.max, of: stream)
}

/// Writes `bytes` in pieces of the generator's choosing.
private func write(
    _ bytes: [UInt8], to stream: UnixStream, cutBy rng: Xorshift
) async throws(StreamFault) {
    var rng = rng
    var written = 0
    while written < bytes.count {
        let piece = rng.range(0, bytes.count - written + 1)
        try await stream.write(Array(bytes[written..<written + piece]))
        written += piece
    }
}

@Suite struct TheSockets {
    /// The two ends of one connection: the one that connected, and the one that listened.
    private func connection(in folder: Folder) throws -> (near: UnixStream, far: UnixStream) {
        let path = "\(folder.path)/socket"
        let listening = try Listening(at: path)
        let near = try UnixStream(connectedTo: path)
        return (near, try listening.accept())
    }

    @Test func bytesArriveAsTheyWereWrittenBothWaysAtOnce() async throws {
        var rng = Xorshift(0x3C6E_F372_FE94_F82B)
        for _ in 0..<20 {
            let folder = try Folder()
            let (near, far) = try connection(in: folder)
            // More than a connection holds at once, so that a write waits for the read.
            let up = rng.bytes(rng.range(0, 60_000))
            let down = rng.bytes(rng.range(0, 60_000))
            let (cuts, cutsDown) = (Xorshift(rng.next() | 1), Xorshift(rng.next() | 1))
            async let wroteUp: Void = write(up, to: near, cutBy: cuts)
            async let wroteDown: Void = write(down, to: far, cutBy: cutsDown)
            async let cameUp = read(up.count, of: far)
            async let cameDown = read(down.count, of: near)
            #expect(await cameUp == up)
            #expect(await cameDown == down)
            try await wroteUp
            try await wroteDown
        }
    }

    @Test func theFarSideReadsAllThatWasWrittenBeforeACloseAndThenTheEnd() async throws {
        var rng = Xorshift(0xA54F_F53A_5F1D_36F1)
        for round in 0..<20 {
            let folder = try Folder()
            let (near, far) = try connection(in: folder)
            // Either end closes: the one that connected, or the one that listened.
            let (closing, reading) = round % 2 == 0 ? (near, far) : (far, near)
            let bytes = rng.bytes(rng.range(0, 60_000))
            let cuts = Xorshift(rng.next() | 1)
            async let came = readAll(of: reading)
            try await write(bytes, to: closing, cutBy: cuts)
            await closing.close()
            #expect(await came == bytes)
            // Each side reads the end from then on, and the one that closed writes no more.
            for stream in [closing, reading] {
                guard case .ended = await stream.read() else {
                    Issue.record("a closed connection was read")
                    continue
                }
            }
            await #expect(throws: StreamFault.self) { try await closing.write([0]) }
        }
    }

    @Test func aWriteToAConnectionTheFarSideLetGoIsAFault() async throws {
        var rng = Xorshift(0x9B05_688C_2B3E_6C1F)
        for round in 0..<20 {
            let folder = try Folder()
            // The far side is gone with its stream, which nothing holds past this.
            let left = try {
                let ends = try connection(in: folder)
                return round % 2 == 0 ? ends.near : ends.far
            }()
            // Were it a signal, as the system makes it unless asked, this would end the
            // tests.
            await #expect(throws: StreamFault.self) {
                try await left.write(rng.bytes(rng.range(1, 60_000)))
            }
        }
    }

    @Test func closingEndsAReadWhetherItWaitsOrIsAskedAfter() async throws {
        for round in 0..<40 {
            let folder = try Folder()
            let (near, far) = try connection(in: folder)
            let stream = round % 2 == 0 ? near : far
            // The read is asked before the close or after it, as the tasks fall: it ends
            // either way, and nothing was written for it to bring.
            async let came = stream.read()
            await stream.close()
            guard case .ended = await came else {
                Issue.record("a read of a closed stream brought bytes")
                continue
            }
        }
    }

    @Test func whereNothingListensAConnectionIsRefusedAtOnce() async throws {
        var rng = Xorshift(0x510E_527F_ADE6_82D1)
        let folder = try Folder()
        // A socket nothing listens at any more, as one is left by what stopped.
        let stale = "\(folder.path)/stale"
        _ = try Listening(at: stale)
        #expect(try folder.listing == ["stale"])
        let file = "\(folder.path)/file"
        try Data(rng.bytes(rng.range(0, 64))).write(to: URL(fileURLWithPath: file))
        var paths = [stale, file, "\(folder.path)/absent", "\(folder.path)/absent/socket"]
        // Paths of every length, past what a socket's address can say.
        for _ in 0..<20 {
            paths.append("\(folder.path)/" + String(repeating: "n", count: rng.range(1, 400)))
        }
        for path in paths {
            #expect(throws: StreamFault.self) { try UnixStream(connectedTo: path) }
            #expect(throws: StreamFault.self) { try SocketTransport(control: path, lane: path) }
        }
    }

    @Test func aLaneIsOpenedOrRefusedThoughNobodyAcceptsAndItsTaskWasCancelled() async throws {
        var rng = Xorshift(0x1F3D_5B79_9B05_688C)
        for _ in 0..<10 {
            let folder = try Folder()
            let (control, lane) = ("\(folder.path)/control", "\(folder.path)/lane")
            let listening = (try Listening(at: control), try Listening(at: lane, queue: Int32(rng.range(1, 6))))
            let transport = try SocketTransport(control: control, lane: lane)
            // Lanes are opened until one is refused, which is when as many wait as the
            // listener lets wait. Were an open to wait for the listener, this would not
            // end.
            let task = Task { () -> (opened: Int, refused: StreamFault) in
                withUnsafeCurrentTask { $0?.cancel() }
                var lanes: [any ByteStream] = []
                while true {
                    do throws(StreamFault) {
                        lanes.append(try await transport.openLane())
                    } catch {
                        for lane in lanes { await lane.close() }
                        return (lanes.count, error)
                    }
                }
            }
            let (opened, _) = await task.value
            #expect(opened > 0)
            _ = listening
        }
    }

    @Test func aMountThatAFolderListsOpensToWhatListensAtItsTwoSockets() async throws {
        var rng = Xorshift(0x6A09_E667_F3BC_C908)
        for _ in 0..<10 {
            let folder = try Folder()
            let name = String((0..<rng.range(1, 12)).map { _ in rng.pick(Array("019az.-_ ")) })
            let control = try Listening(at: "\(folder.path)/\(name).voxl")
            let lane = try Listening(at: "\(folder.path)/\(name).voxl-lane")
            guard case .one(let mount) = Mounts(in: try folder.listing) else {
                Issue.record("\(try folder.listing) is not one mount")
                continue
            }
            #expect(mount.name == name)
            let transport = try mount.open(in: folder.path)
            let said = (rng.bytes(rng.range(1, 64)), rng.bytes(rng.range(1, 64)))
            try await transport.control.write(said.0)
            #expect(await read(said.0.count, of: try control.accept()) == said.0)
            let opened = try await transport.openLane()
            try await opened.write(said.1)
            #expect(await read(said.1.count, of: try lane.accept()) == said.1)
        }
    }

    /// The files service, over a mount's files socket, against a stand-in that reads each
    /// request on a connection of its own and answers it: a request arrives as its line and
    /// its upload's bytes, and its answer reads as the service said it, a download's bytes
    /// whole; a refusal is the service's refusal, and a download cut short is a fault.
    @Test func eachFilesRequestIsAConnectionOfItsOwn() async throws {
        var rng = Xorshift(0x9B05_688C_2B3E_6C1F)
        let folder = try Folder()
        let name = "desk"
        _ = try Listening(at: "\(folder.path)/\(name).voxl")
        _ = try Listening(at: "\(folder.path)/\(name).voxl-lane")
        let service = try Listening(at: "\(folder.path)/\(name).voxl-files")
        guard case .one(let mount) = Mounts(in: try folder.listing), let files = mount.files(in: folder.path)
        else {
            Issue.record("\(try folder.listing) is not one mount serving files")
            return
        }
        /// The stand-in: the next connection's request, `wanted` bytes after its line, and
        /// `answer` written back before it closes.
        func serve(_ answer: [UInt8], after wanted: Int) async throws -> [UInt8] {
            let far = try service.accept()
            var cut = AnswerLine()
            var line: [UInt8] = []
            var body: [UInt8] = []
            while true {
                guard case .bytes(let bytes) = await far.read() else { break }
                if let (first, after) = cut.take(bytes) {
                    line = first + [UInt8(ascii: "\n")]
                    body = after
                    break
                }
            }
            body += await read(wanted - body.count, of: far)
            try await far.write(answer)
            await far.close()
            return line + body
        }
        for _ in 0..<20 {
            let root = "/home/v/\(rng.pick(["a", "b c", "é\"q\""]))"
            let bytes = rng.bytes(rng.range(1, 70_000))
            // An upload.
            let saved = Array(#"{"path":"up/n","size":\#(bytes.count)}"#.utf8) + [10]
            async let put = files.put(root: root, folder: "up", name: "n", bytes: bytes)
            let request = FilesRequest.put(root: root, folder: "up", name: "n", bytes: UInt64(bytes.count))
            #expect(try await serve(saved, after: bytes.count) == request.line + bytes)
            #expect(try await put == FilesSaved(path: "up/n", size: UInt64(bytes.count)))
            // A download, whole, and cut short.
            let line = Array(#"{"name":"n","type":"text/html","size":\#(bytes.count)}"#.utf8) + [10]
            async let got = files.get(root: root, path: "up/n")
            #expect(try await serve(line + bytes, after: 0) == FilesRequest.get(root: root, path: "up/n").line)
            let (download, body) = try await got
            #expect(download == FilesDownload(name: "n", type: "text/html", size: .bytes(UInt64(bytes.count))))
            #expect(body == bytes)
            async let short = files.get(root: root, path: "up/n")
            _ = try await serve(line + bytes.dropLast(1), after: 0)
            do {
                _ = try await short
                Issue.record("a download cut short was taken whole")
            } catch {}
            // A refusal.
            async let refused = files.list(root: root, path: "..")
            _ = try await serve(Array(#"{"error":"invalid path","status":400}"#.utf8) + [10], after: 0)
            do {
                _ = try await refused
                Issue.record("a refusal was taken for a listing")
            } catch let fault as FilesFault {
                #expect(fault == .refused(status: 400, why: "invalid path"))
            }
        }
    }
}

@Suite struct TheMounts {
    /// The mounts, whichever arm says them.
    private func all(_ mounts: Mounts) -> Set<Mount> {
        switch mounts {
        case .none: []
        case .one(let mount): [mount]
        case .several(let mounts): mounts
        }
    }

    /// A folder's listing: names from few enough that they meet, each with any of a mount's
    /// sockets or none, among files that are no mount's.
    private func listing(_ rng: inout Xorshift) -> [String] {
        let names = ["", "1", "2", "10", "a", "a.voxl", "a.voxl-lane", "b-lane", "c d", "e.voxl-files"]
        let endings = [
            ".voxl", ".voxl-lane", ".voxl-files", "", ".vox", ".voxl-lanes", ".VOXL", ".voxl.part",
            ".voxl-file",
        ]
        return (0..<rng.range(0, 40)).map { _ in rng.pick(names) + rng.pick(endings) }
    }

    /// The services whose sockets `files` has for the name `name`, by the roster.
    private func served(_ name: String, in files: [String]) -> Set<Service> {
        Set(Service.allCases.filter { files.contains("\(name).\($0.rawValue)") })
    }

    @Test func aMountIsANameWithItsSessionsSocketsAndServesWhatElseItHas() {
        var rng = Xorshift(0xBB67_AE85_84CA_A73B)
        var filesServed = 0
        for _ in 0..<2000 {
            let files = listing(&rng)
            let mounts = Mounts(in: files)
            // Every name a file could be a socket of: a mount is exactly each of them that
            // has the session's sockets, with every service it has a socket of.
            let names = Set(files.flatMap { file in (0...file.count).map { String(file.prefix($0)) } })
            let both = names.filter { !$0.isEmpty && served($0, in: files).isSuperset(of: Service.session) }
            let wanted = Set(both.map { Mount(name: $0, services: served($0, in: files)) })
            #expect(all(mounts) == wanted)
            filesServed += wanted.filter { $0.services.contains(.files) }.count
            // The arm is how many there are.
            switch mounts {
            case .none: #expect(both.isEmpty)
            case .one: #expect(both.count == 1)
            case .several: #expect(both.count > 1)
            }
            // A listing says the same in any order, and with a name said twice.
            var shuffled = files + files.filter { _ in rng.below(2) == 0 }
            for index in shuffled.indices { shuffled.swapAt(index, rng.range(index, shuffled.count)) }
            #expect(Mounts(in: shuffled) == mounts)
        }
        #expect(filesServed > 100, "\(filesServed)")
    }

    /// A mount whose session's socket goes is gone, and no other is; one whose files socket
    /// goes is the same mount, serving no files.
    @Test func aMountWhoseSocketGoesServesWhatIsLeft() {
        var rng = Xorshift(0xCBBB_9D5D_C105_9ED8)
        var gone = 0
        for _ in 0..<2000 {
            let files = listing(&rng)
            let mounts = all(Mounts(in: files))
            for mount in mounts {
                for service in mount.services {
                    let without = files.filter { $0 != "\(mount.name).\(service.rawValue)" }
                    let left = Mount(name: mount.name, services: mount.services.subtracting([service]))
                    let others = mounts.subtracting([mount])
                    let wanted = Service.session.contains(service) ? others : others.union([left])
                    #expect(all(Mounts(in: without)) == wanted)
                    gone += 1
                }
            }
        }
        #expect(gone > 1000, "\(gone)")
    }
}

@Suite struct TheHandOff {
    /// A file the desktop opens is asked of the mount's files service under its own folder,
    /// saved whole in the folder given under its own name, replacing one saved there by that
    /// name, and opened by the Files app's URL of what was saved; what the service refuses,
    /// or ends short of, is said and nothing is saved of it; and a mount that serves no
    /// files socket is said to. Over generated names and contents.
    @Test func aFileIsFetchedWholeSavedUnderItsNameAndOpenedInTheFilesApp() async throws {
        var rng = Xorshift(0x1F83_D9AB_5BE0_CD19)
        let folder = try Folder()
        let documents = try Folder()
        let into = URL(filePath: documents.path, directoryHint: .isDirectory)
        _ = try Listening(at: "\(folder.path)/desk.voxl")
        _ = try Listening(at: "\(folder.path)/desk.voxl-lane")
        let service = try Listening(at: "\(folder.path)/desk.voxl-files")
        guard case .one(let mount) = Mounts(in: try folder.listing) else {
            Issue.record("\(try folder.listing) is not one mount")
            return
        }
        /// The stand-in: the next connection's request line, and `answer` written back.
        func serve(_ answer: [UInt8]) async throws -> [UInt8] {
            let far = try service.accept()
            var cut = AnswerLine()
            var line: [UInt8] = []
            while line.isEmpty, case .bytes(let bytes) = await far.read() {
                if let (first, _) = cut.take(bytes) { line = first + [UInt8(ascii: "\n")] }
            }
            try await far.write(answer)
            await far.close()
            return line
        }
        func receive(_ file: DesktopFile) async -> Result<URL, Unhanded> {
            do throws(Unhanded) {
                return .success(try await mount.receive(file, in: folder.path, into: into))
            } catch {
                return .failure(error)
            }
        }
        var refused = 0
        for _ in 0..<30 {
            let name = (0..<rng.range(1, 10)).map { _ in rng.pick(["a", "b c", "é", "%", "#", "?", ".x"]) }.joined()
            let file = try DesktopFile(path: "/home/v/\(rng.pick(["site", "a b"]))/\(name)", type: "text/html")
            let saved = into.appending(path: name, directoryHint: .notDirectory)
            let before = try? Data(contentsOf: saved)
            let bytes = rng.bytes(rng.range(1, 70_000))
            let line = Array(#"{"name":"n","type":"text/html","size":\#(bytes.count)}"#.utf8) + [10]
            async let received = receive(file)
            switch rng.below(3) {
            case 0:
                #expect(try await serve(line + bytes) == FilesRequest.get(root: file.folder, path: name).line)
                let url = try (await received).get()
                #expect(url.scheme == "shareddocuments")
                #expect(url.path(percentEncoded: false) == saved.path(percentEncoded: false))
                #expect(try Data(contentsOf: saved) == Data(bytes))
            case 1:
                _ = try await serve(Array(#"{"error":"not found","status":404}"#.utf8) + [10])
                #expect(await received == .failure(.unfetched(.refused(status: 404, why: "not found"))))
                let after = try? Data(contentsOf: saved)
                #expect(after == before)
                refused += 1
            default:
                _ = try await serve(line + bytes.dropLast(1))
                switch await received {
                case .failure(.unfetched(.stream)): break
                case let other: Issue.record("a download cut short was \(other)")
                }
                let after = try? Data(contentsOf: saved)
                #expect(after == before)
            }
        }
        #expect(refused > 3)
        let unserved = Mount(name: mount.name, services: Service.session)
        let file = try DesktopFile(path: "/a/b", type: "t")
        do throws(Unhanded) {
            _ = try await unserved.receive(file, in: folder.path, into: into)
            Issue.record("a mount serving no files handed a file on")
        } catch {
            #expect(error == .unserved)
        }
    }
}
