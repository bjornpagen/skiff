// The desktop's files (`DesktopFiles`) over a mount's files socket: the files service's
// wire (`FilesRequest`), one connection a request, as the service takes them.
import Voxl

struct FilesSocket: DesktopFiles {
    let path: String

    /// A request answered: the answer's line, and the connection, which brings a download's
    /// bytes after it, beginning with `after`, until it ends.
    private struct Answered {
        let line: [UInt8]
        let after: [UInt8]
        let stream: any ByteStream
    }

    /// Asks `request` on a connection of its own, with `body` after it (an upload's bytes):
    /// the answer's line, once it has come.
    private func ask(_ request: FilesRequest, body: [UInt8] = []) async throws(FilesFault) -> Answered {
        let stream: UnixStream
        do throws(StreamFault) {
            stream = try UnixStream(connectedTo: path)
            try await stream.write(request.line + body)
        } catch {
            throw .broken(error.why)
        }
        var cut = AnswerLine()
        while true {
            switch await stream.read() {
            case .bytes(let bytes):
                if let (line, after) = cut.take(bytes) {
                    return Answered(line: line, after: after, stream: stream)
                }
            case .ended(let how):
                throw .broken("the desktop's files service ended before it answered (\(how))")
            }
        }
    }

    func list(root: String, path: String) async throws(FilesFault) -> FilesListing {
        let answered = try await ask(.list(root: root, path: path))
        await answered.stream.close()
        return try FilesAnswer.listing(answered.line)
    }

    func read(root: String, path: String) async throws(FilesFault) -> FilesReading {
        let answered = try await ask(.get(root: root, path: path))
        let download: FilesDownload
        do throws(FilesFault) { download = try FilesAnswer.download(answered.line) } catch {
            await answered.stream.close()
            throw error
        }
        let rest = Rest(after: answered.after, of: answered.stream)
        return FilesReading(download) { await rest.next() }
    }

    func write(root: String, folder: String, name: String, bytes: [UInt8]) async throws(FilesFault)
        -> FilesSaved
    {
        let request = FilesRequest.put(root: root, folder: folder, name: name, bytes: UInt64(bytes.count))
        let answered = try await ask(request, body: bytes)
        await answered.stream.close()
        return try FilesAnswer.saved(answered.line)
    }
}

/// A download's bytes after its line: those that came with the line, then the connection's
/// until it ends, when it is closed.
private actor Rest {
    private var held: [UInt8]
    private let stream: any ByteStream

    init(after: [UInt8], of stream: any ByteStream) {
        held = after
        self.stream = stream
    }

    func next() async -> [UInt8]? {
        guard held.isEmpty else {
            defer { held = [] }
            return held
        }
        switch await stream.read() {
        case .bytes(let bytes): return bytes
        case .ended:
            await stream.close()
            return nil
        }
    }
}
