// A mount's files service, over its socket: one connection a request (`FilesRequest`), as
// the service takes them.
import Voxl

public struct FilesSocket: Sendable {
    public let path: String

    /// A request answered: the answer's line, and the connection, which brings a download's
    /// bytes after it, beginning with `after`, until it ends.
    public struct Answered: Sendable {
        public let line: [UInt8]
        public let after: [UInt8]
        public let stream: any ByteStream
    }

    /// Asks `request` on a connection of its own, with `body` after it (an upload's bytes):
    /// the answer's line, once it has come.
    public func ask(_ request: FilesRequest, body: [UInt8] = []) async throws(FilesFault) -> Answered {
        let stream: UnixStream
        do throws(StreamFault) {
            stream = try UnixStream(connectedTo: path)
            try await stream.write(request.line + body)
        } catch {
            throw .stream(error.why)
        }
        var cut = AnswerLine()
        while true {
            switch await stream.read() {
            case .bytes(let bytes):
                if let (line, after) = cut.take(bytes) {
                    return Answered(line: line, after: after, stream: stream)
                }
            case .ended(let how):
                throw .stream("the desktop's files service ended before it answered (\(how))")
            }
        }
    }

    /// The entries of the folder `path` under `root`.
    public func list(root: String, path: String) async throws(FilesFault) -> FilesListing {
        let answered = try await ask(.list(root: root, path: path))
        await answered.stream.close()
        return try FilesListing(answer: answered.line)
    }

    /// `bytes` saved as `name` in `folder` under `root`.
    public func put(root: String, folder: String, name: String, bytes: [UInt8]) async throws(FilesFault)
        -> FilesSaved
    {
        let request = FilesRequest.put(root: root, folder: folder, name: name, bytes: UInt64(bytes.count))
        let answered = try await ask(request, body: bytes)
        await answered.stream.close()
        return try FilesSaved(answer: answered.line)
    }

    /// The file `path` under `root`, or the folder zipped, whole: what it is and its bytes.
    /// A file whose bytes end short of the size its line said is a fault.
    public func get(root: String, path: String) async throws(FilesFault) -> (FilesDownload, [UInt8]) {
        let answered = try await ask(.get(root: root, path: path))
        let download: FilesDownload
        do throws(FilesFault) { download = try FilesDownload(answer: answered.line) } catch {
            await answered.stream.close()
            throw error
        }
        var bytes = answered.after
        while case .bytes(let more) = await answered.stream.read() { bytes += more }
        await answered.stream.close()
        switch download.size {
        case .bytes(let size) where UInt64(bytes.count) != size:
            throw .stream("the download ended after \(bytes.count) of its \(size) bytes")
        case .bytes, .unsaid: return (download, bytes)
        }
    }
}
