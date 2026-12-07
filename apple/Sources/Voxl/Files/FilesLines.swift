// The files service's wire (`voxl files serve`, src/files/tool.rs): one request a
// connection, a line of JSON, and for an upload its bytes after it; one answer, a line of
// JSON, and for a download the file's bytes after it. Every client speaks it alike: the
// relay over ssh for the page, and a native viewer over a mount's files socket. This is one
// way of carrying `DesktopFiles`, and no I/O: whoever holds a connection writes a request's
// `line` and reads its answer with `AnswerLine` and `FilesAnswer`.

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

/// An answer's line, as one of the service's: `read` makes what the request asked of the
/// line's JSON, if it is that.
private func answer<Answer>(
    _ line: [UInt8], _ read: (JSON) -> Answer?
) throws(FilesFault) -> Answer {
    guard let json = try? JSON(parsing: String(decoding: line, as: UTF8.self)), case .object = json
    else { throw .malformed }
    // A refusal says the HTTP status a page would see, which a device has no use for.
    if case .string(let why)? = one(json, "error"), case .number? = one(json, "status") {
        throw .refused(why)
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

/// The answers of the service, each read from its line as what its request asked, or as the
/// service's refusal.
public enum FilesAnswer {
    /// A listing's line.
    public static func listing(_ line: [UInt8]) throws(FilesFault) -> FilesListing {
        try answer(line) { json in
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

    /// A download's line: a file's says its size, a folder's zip's does not.
    public static func download(_ line: [UInt8]) throws(FilesFault) -> FilesDownload {
        try answer(line) { json in
            guard let name = field(json, "name"), let type = field(json, "type") else { return nil }
            switch (json.members(named: "size").isEmpty, whole(json, "size")) {
            case (true, _): return FilesDownload(name: name, type: type, size: .unsaid)
            case (false, let size?): return FilesDownload(name: name, type: type, size: .bytes(size))
            case (false, nil): return nil
            }
        }
    }

    /// An upload's line.
    public static func saved(_ line: [UInt8]) throws(FilesFault) -> FilesSaved {
        try answer(line) { json in
            guard let path = field(json, "path"), let size = whole(json, "size") else { return nil }
            return FilesSaved(path: path, size: size)
        }
    }
}
