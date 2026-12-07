// The desktop's files, from the device: the one seam the app reaches them through, and it
// says nothing of how they are reached. A folder is listed, a file is read (its bytes as
// they come, or whole), and a file is written. Each is asked under a root, a folder of the
// desktop's by its absolute path, and every other path in it is relative to that root.
// How a request is carried is an implementation's: today the files service's lines of
// JSON (FilesLines.swift), over a mount's socket (VoxlSockets' `FilesSocket`).

/// The desktop's files, however they are reached.
public protocol DesktopFiles: Sendable {
    /// The entries of the folder `path` under `root`.
    func list(root: String, path: String) async throws(FilesFault) -> FilesListing
    /// The file `path` under `root`, or the folder in one file of the desktop's making:
    /// what it is, and its bytes as they come.
    func read(root: String, path: String) async throws(FilesFault) -> FilesReading
    /// `bytes` saved as `name` in `folder` under `root`, the folder made as needed, or under
    /// a name of the desktop's choosing beside one taken: where they were saved.
    func write(root: String, folder: String, name: String, bytes: [UInt8]) async throws(FilesFault)
        -> FilesSaved
}

/// Why the desktop's files gave nothing for what was asked.
public enum FilesFault: Error, Equatable, Sendable {
    /// The desktop refused it, and why.
    case refused(String)
    /// The desktop answered what is no answer.
    case malformed
    /// The way to the desktop's files failed, and what was said of it.
    case broken(String)
    /// A file's bytes ended after `after` bytes, not the `of` its reading said.
    case cut(after: UInt64, of: UInt64)

    /// In plain words.
    public var why: String {
        switch self {
        case .refused(let why): why
        case .malformed: "the desktop's files service answered what is no answer"
        case .broken(let why): why
        case .cut(let after, let of): "the download ended after \(after) of its \(of) bytes"
        }
    }
}

/// One entry of a folder's listing.
public struct FilesEntry: Equatable, Sendable {
    public enum Kind: Equatable, Sendable {
        case folder
        /// A file, of this many bytes.
        case file(size: UInt64)
    }

    public let name: String
    public let kind: Kind
    /// When it was last changed, in milliseconds since 1970 began, before it negative.
    public let modified: Double

    public init(name: String, kind: Kind, modified: Double) {
        self.name = name
        self.kind = kind
        self.modified = modified
    }
}

/// A folder as the desktop lists it.
public struct FilesListing: Equatable, Sendable {
    /// Its path, relative to the root.
    public let path: String
    public let entries: [FilesEntry]

    public init(path: String, entries: [FilesEntry]) {
        self.path = path
        self.entries = entries
    }
}

/// What a read is, as the desktop says before its bytes.
public struct FilesDownload: Equatable, Sendable {
    /// The name it is saved as: a folder's is the name of the file it is read as.
    public let name: String
    /// Its media type, as the desktop names it.
    public let type: String
    /// Its size, which a file's reading says and a folder's, made as it is read, does not.
    public let size: Size

    public enum Size: Equatable, Sendable {
        case bytes(UInt64)
        case unsaid
    }

    public init(name: String, type: String, size: Size) {
        self.name = name
        self.type = type
        self.size = size
    }
}

/// Where a file written was saved.
public struct FilesSaved: Equatable, Sendable {
    /// Its path, relative to the root: its own name, if the one asked was taken.
    public let path: String
    public let size: UInt64

    public init(path: String, size: UInt64) {
        self.path = path
        self.size = size
    }
}

/// A file being read: what it is, and its bytes as they come.
public struct FilesReading: Sendable {
    public let download: FilesDownload
    public let bytes: FilesBytes

    /// How an implementation gives a reading's bytes: the next that came, or none once they
    /// have ended.
    public typealias Next = @Sendable () async throws(FilesFault) -> [UInt8]?

    /// The reading of `download`, its bytes what `next` gives, in order, until it gives none.
    public init(_ download: FilesDownload, next: @escaping Next) {
        self.download = download
        bytes = FilesBytes(size: download.size, source: next)
    }

    /// All its bytes, once the last has come.
    public func whole() async throws(FilesFault) -> [UInt8] {
        var all: [UInt8] = []
        for try await chunk in bytes { all += chunk }
        return all
    }
}

/// A reading's bytes, read once, in order: they end where its file ends, and bytes that end
/// at other than the size its reading said end in a fault (`FilesFault.cut`).
public struct FilesBytes: AsyncSequence, Sendable {
    public typealias Element = [UInt8]
    public typealias Failure = FilesFault

    fileprivate let size: FilesDownload.Size
    fileprivate let source: FilesReading.Next

    public func makeAsyncIterator() -> Iterator {
        Iterator(size: size, source: source)
    }

    public struct Iterator: AsyncIteratorProtocol {
        fileprivate let size: FilesDownload.Size
        fileprivate let source: FilesReading.Next
        /// The bytes given so far, or that they have ended: nothing is asked of the source
        /// after it.
        private var given: Given = .counted(0)

        private enum Given {
            case counted(UInt64)
            case ended
        }

        fileprivate init(size: FilesDownload.Size, source: @escaping FilesReading.Next) {
            self.size = size
            self.source = source
        }

        public mutating func next(isolation actor: isolated (any Actor)?) async throws(FilesFault) -> [UInt8]? {
            guard case .counted(let count) = given else { return nil }
            given = .ended
            guard let chunk = try await source() else {
                switch size {
                case .bytes(let size) where count != size: throw .cut(after: count, of: size)
                case .bytes, .unsaid: return nil
                }
            }
            given = .counted(count + UInt64(chunk.count))
            return chunk
        }

        public mutating func next() async throws(FilesFault) -> [UInt8]? {
            try await next(isolation: nil)
        }
    }
}
