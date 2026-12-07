// The files service (`voxl files serve`, src/files/tool.rs): one request a connection, a line
// of JSON, and for an upload its bytes after it; one answer, a line of JSON, and for a
// download the file's bytes after it. Every client speaks it alike: the relay over ssh for
// the page, and a native viewer over a mount's files socket. This is the protocol, and no
// I/O: whoever holds a connection writes a request's `line` and reads its answer with
// `AnswerLine` and the readers here.

/// A request of the files service, each under its root: a folder on the desktop the
/// service serves, by its absolute path. Every path in it is relative to that root.
public enum FilesRequest: Equatable, Sendable {
    /// A folder's entries.
    case list(root: String, path: String)
    /// A file's bytes, or a folder zipped.
    case get(root: String, path: String)
    /// `bytes` bytes, which follow the line, saved as `name` in `folder`, made as needed.
    case put(root: String, folder: String, name: String, bytes: UInt64)

    /// The request as the service reads it: one line of JSON, its newline at its end.
    public var line: [UInt8] {
        var o = JSONObject()
        switch self {
        case .list(let root, let path):
            o.text("op", "list")
            o.text("root", root)
            o.text("path", path)
        case .get(let root, let path):
            o.text("op", "get")
            o.text("root", root)
            o.text("path", path)
        case .put(let root, let folder, let name, let bytes):
            o.text("op", "put")
            o.text("root", root)
            o.text("folder", folder)
            o.text("name", name)
            o.raw("bytes", "\(bytes)")
        }
        return Array((o.end() + "\n").utf8)
    }
}

/// A JSON object being written: each value text or a number, written here.
private struct JSONObject {
    private var written = "{"

    mutating func raw(_ name: String, _ value: String) {
        if written.count > 1 { written += "," }
        written += quoted(name) + ":" + value
    }

    mutating func text(_ name: String, _ value: String) {
        raw(name, quoted(value))
    }

    func end() -> String {
        written + "}"
    }
}

/// `text` as a JSON string (RFC 8259 §7): a quote and a backslash escaped, and every control
/// character as `\u00XX`, as the daemon writes its own (`quote` in src/hub.rs).
func quoted(_ text: String) -> String {
    let hex = Array("0123456789abcdef")
    var out = "\""
    for scalar in text.unicodeScalars {
        switch scalar {
        case "\"": out += "\\\""
        case "\\": out += "\\\\"
        case _ where scalar.value < 0x20:
            out += "\\u00\(hex[Int(scalar.value >> 4)])\(hex[Int(scalar.value & 15)])"
        default: out.unicodeScalars.append(scalar)
        }
    }
    return out + "\""
}

/// The answer's first line, cut from the bytes of its connection as they arrive: the bytes
/// after it are a download's.
public struct AnswerLine: Sendable {
    private var held: [UInt8] = []

    public init() {}

    /// Takes `bytes`, the next to arrive: the line and what came after it, once its newline
    /// has come.
    public mutating func take(_ bytes: [UInt8]) -> (line: [UInt8], after: [UInt8])? {
        held += bytes
        guard let end = held.firstIndex(of: UInt8(ascii: "\n")) else { return nil }
        return (Array(held[..<end]), Array(held[(end + 1)...]))
    }
}

/// Why the files service answered no request.
public enum FilesFault: Error, Equatable, Sendable {
    /// It refused it, and why, with the HTTP status a page would see.
    case refused(status: Int, why: String)
    /// It said what is no answer of its.
    case malformed
    /// The connection to it, and what the system said of it.
    case stream(String)

    /// In plain words.
    public var why: String {
        switch self {
        case .refused(_, let why): why
        case .malformed: "the desktop's files service answered what is no answer"
        case .stream(let why): why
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

/// A folder as the service lists it.
public struct FilesListing: Equatable, Sendable {
    /// Its path, relative to the root.
    public let path: String
    public let entries: [FilesEntry]

    public init(path: String, entries: [FilesEntry]) {
        self.path = path
        self.entries = entries
    }
}

/// What a download is, as its line says before its bytes.
public struct FilesDownload: Equatable, Sendable {
    /// The name it is saved as: a folder's is its zip's.
    public let name: String
    /// Its media type, as the desktop names it.
    public let type: String
    /// Its size, which a file's line says and a folder's zip, made as it is sent, does not.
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

/// Where an upload was saved.
public struct FilesSaved: Equatable, Sendable {
    /// Its path, relative to the root: its own name, if the one asked was taken.
    public let path: String
    public let size: UInt64

    public init(path: String, size: UInt64) {
        self.path = path
        self.size = size
    }
}

/// An answer's line, as one of the service's: `read` makes what the request asked of the
/// line's JSON, if it is that.
private func answer<Answer>(
    _ line: [UInt8], _ read: (JSON) -> Answer?
) throws(FilesFault) -> Answer {
    guard let json = try? JSON(parsing: String(decoding: line, as: UTF8.self)), case .object = json
    else { throw .malformed }
    if case .string(let why)? = one(json, "error"), case .number(let status)? = one(json, "status") {
        throw .refused(status: Int(status), why: why)
    }
    guard let read = read(json) else { throw .malformed }
    return read
}

/// The member of `json` named `name`, if it has one of that name, and only one.
private func one(_ json: JSON, _ name: String) -> JSON? {
    let all = json.members(named: name)
    return all.count == 1 ? all.first : nil
}

private func field(_ json: JSON, _ name: String) -> String? {
    guard case .string(let text)? = one(json, name) else { return nil }
    return text
}

/// A whole number of bytes, as JSON's number holds one exactly.
private func whole(_ json: JSON, _ name: String) -> UInt64? {
    guard case .number(let n)? = one(json, name) else { return nil }
    return UInt64(exactly: n)
}

extension FilesListing {
    /// A listing's line, or the service's refusal.
    public init(answer line: [UInt8]) throws(FilesFault) {
        self = try answer(line) { json in
            guard let path = field(json, "path"), case .array(let all)? = one(json, "entries")
            else { return nil }
            var entries: [FilesEntry] = []
            for entry in all {
                guard let name = field(entry, "name"), case .bool(let folder)? = one(entry, "dir"),
                    let size = whole(entry, "size"), case .number(let modified)? = one(entry, "mtime")
                else { return nil }
                entries.append(
                    FilesEntry(name: name, kind: folder ? .folder : .file(size: size), modified: modified))
            }
            return FilesListing(path: path, entries: entries)
        }
    }
}

extension FilesDownload {
    /// A download's line, or the service's refusal: a file's says its size, a folder's zip's
    /// does not.
    public init(answer line: [UInt8]) throws(FilesFault) {
        self = try answer(line) { json in
            guard let name = field(json, "name"), let type = field(json, "type") else { return nil }
            switch (json.members(named: "size").isEmpty, whole(json, "size")) {
            case (true, _): return FilesDownload(name: name, type: type, size: .unsaid)
            case (false, let size?): return FilesDownload(name: name, type: type, size: .bytes(size))
            case (false, nil): return nil
            }
        }
    }
}

extension FilesSaved {
    /// An upload's line, or the service's refusal.
    public init(answer line: [UInt8]) throws(FilesFault) {
        self = try answer(line) { json in
            guard let path = field(json, "path"), let size = whole(json, "size") else { return nil }
            return FilesSaved(path: path, size: size)
        }
    }
}

/// The folder a viewer of a desktop's file may reach: the file's own folder and what is
/// below it. A page the viewer shows names what it loads by paths under a root that is that
/// folder; one that would climb out of it is refused here, and the service refuses it too,
/// since the folder is every request's root.
public struct FileFolder: Equatable, Sendable {
    /// The folder, by its absolute path on the desktop.
    public let root: String
    /// The file opened, by its name in it.
    public let opened: String

    public init(of file: DesktopFile) {
        root = file.folder
        opened = file.name
    }

    /// A path the viewer climbs out of the folder by: one with a `..` part.
    public struct Outside: Error, Equatable, Sendable {}

    /// The request for the path `path` of a viewer's own URL (its path, decoded: `/` is the
    /// folder), as a path under the folder: its empty and `.` parts are nothing.
    public func request(for path: String) throws(Outside) -> FilesRequest {
        let parts = path.split(separator: "/").filter { $0 != "." }
        guard !parts.contains("..") else { throw Outside() }
        return .get(root: root, path: parts.joined(separator: "/"))
    }
}
