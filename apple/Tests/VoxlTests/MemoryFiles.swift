// The desktop's files held in memory: a second implementation of `DesktopFiles`, beside the
// files service's socket, that the tests reach the seam through. Nothing outside it knows
// which one it is given.
@testable import Voxl

actor MemoryFiles: DesktopFiles {
    /// Each file, by its root and its path under it.
    private var files: [Place: Held] = [:]

    private struct Place: Hashable {
        let root: String
        let path: String
    }

    private struct Held {
        let bytes: [UInt8]
        /// When it was written: the writes are counted in order, and the count is all the
        /// time there is here.
        let written: Double
    }

    /// A path under the root: a name in a folder, the root's own names alone.
    private static func join(_ folder: String, _ name: String) -> String {
        folder.isEmpty ? name : "\(folder)/\(name)"
    }

    func list(root: String, path: String) async throws(FilesFault) -> FilesListing {
        let prefix = path.isEmpty ? "" : "\(path)/"
        var entries: [String: FilesEntry] = [:]
        for (place, held) in files where place.root == root && place.path.hasPrefix(prefix) {
            let below = place.path.dropFirst(prefix.count).split(separator: "/", maxSplits: 1)
            let name = String(below[0])
            entries[name] =
                below.count == 1
                ? FilesEntry(name: name, kind: .file(size: UInt64(held.bytes.count)), modified: held.written)
                : FilesEntry(name: name, kind: .folder, modified: held.written)
        }
        return FilesListing(path: path, entries: entries.values.sorted { $0.name < $1.name })
    }

    func read(root: String, path: String) async throws(FilesFault) -> FilesReading {
        guard let held = files[Place(root: root, path: path)] else {
            let folder = files.keys.contains { $0.root == root && $0.path.hasPrefix("\(path)/") }
            throw .refused(folder ? "a folder is not read here" : "not found")
        }
        let name = String(path.split(separator: "/").last ?? "")
        let pieces = Pieces([held.bytes])
        return FilesReading(
            FilesDownload(name: name, type: "application/octet-stream", size: .bytes(UInt64(held.bytes.count)))
        ) { await pieces.next() }
    }

    func write(root: String, folder: String, name: String, bytes: [UInt8]) async throws(FilesFault)
        -> FilesSaved
    {
        var path = MemoryFiles.join(folder, name)
        var taken = 0
        while files[Place(root: root, path: path)] != nil {
            taken += 1
            path = MemoryFiles.join(folder, "\(name) (\(taken))")
        }
        files[Place(root: root, path: path)] = Held(bytes: bytes, written: Double(files.count))
        return FilesSaved(path: path, size: UInt64(bytes.count))
    }
}

/// Chunks of bytes, given one at a time in order, then none.
actor Pieces {
    private var left: [[UInt8]]

    init(_ pieces: [[UInt8]]) {
        left = pieces
    }

    func next() -> [UInt8]? {
        left.isEmpty ? nil : left.removeFirst()
    }
}
