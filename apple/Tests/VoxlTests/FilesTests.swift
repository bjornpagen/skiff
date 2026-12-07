// What the desktop opens, read on the device's side, and the files service's protocol: a
// link is opened only of the web's schemes, a file is its folder and its name, a viewer of a
// file reaches nothing outside its folder, and a request and an answer are each one line
// that reads as it was written.
import Testing

@testable import Voxl

@Suite struct WhatTheDesktopOpens {
    /// A link is one exactly when its scheme is http or https in any case, `//` and a host
    /// follow it: over generated links of the web's schemes and others, with hosts and
    /// none, and paths.
    @Test func onlyAWebLinkIsALink() {
        var rng = Xorshift(0x6A09_E667_F3BC_C908)
        let schemes = ["http", "HTTPS", "Https", "ftp", "mailto", "javascript", "x-y+z.1", "file", "voxl"]
        let hosts = ["example.com", "", "127.0.0.1:8080", "[::1]", "u@h"]
        let paths = ["", "/", "/a%20b", "/a?q=1#f", "?x", "/%C3%A9"]
        var read = 0
        for _ in 0..<5000 {
            let (scheme, host, path) = (rng.pick(schemes), rng.pick(hosts), rng.pick(paths))
            let slashes = rng.below(4) == 0 ? "" : "//"
            let link = "\(scheme):\(slashes)\(host)\(path)"
            let web = ["http", "https"].contains(scheme.lowercased())
            let wanted = web && slashes == "//" && !host.isEmpty
            switch Result(catching: { () throws(WebLink.NotOne) in try WebLink(link) }) {
            case .success(let opened):
                #expect(wanted, "\(link) read")
                #expect(opened.url.absoluteString == link)
                read += 1
            case .failure: #expect(!wanted, "\(link) refused")
            }
        }
        #expect(read > 500)
    }

    /// A file is its folder and its name, both from its absolute path as the desktop said
    /// it; a path that is not absolute, names no file, or has an empty, `.` or `..` part is
    /// refused.
    @Test func aFileIsItsFolderAndItsName() throws {
        for (path, folder, name) in [
            ("/home/v/report.html", "/home/v", "report.html"),
            ("/x", "/", "x"),
            ("/a b/é/c.pdf", "/a b/é", "c.pdf"),
        ] {
            let file = try DesktopFile(path: path, type: "t")
            #expect((file.path, file.folder, file.name, file.type) == (path, folder, name, "t"))
        }
        for path in ["", "/", "relative/a", "/a/", "/a/../b", "/a/./b", "/a//b", "//a"] {
            #expect(throws: DesktopFile.NotOne.self, "\(path)") { try DesktopFile(path: path, type: "t") }
        }
    }

    /// A viewer of a file asks for each path it loads under the file's folder, as a path
    /// relative to it, its empty and `.` parts nothing; one with a `..` part is refused.
    /// Over generated paths of names, empty parts, `.` and `..`.
    @Test func aViewerReachesNothingOutsideItsFolder() throws {
        let file = try DesktopFile(path: "/home/v/site/index.html", type: "text/html")
        let folder = FileFolder(of: file)
        #expect((folder.root, folder.opened) == ("/home/v/site", "index.html"))
        var rng = Xorshift(0x510E_527F_ADE6_82D1)
        var outside = 0
        for _ in 0..<5000 {
            let parts = (0..<rng.range(0, 6)).map { _ in rng.pick(["a", "b c", "é", ".", "..", "", "x.css"]) }
            let path = "/" + parts.joined(separator: "/")
            let names = parts.filter { !$0.isEmpty && $0 != "." }
            switch Result(catching: { () throws(FileFolder.Outside) in try folder.request(for: path) }) {
            case .success(let request):
                #expect(!parts.contains(".."), "\(path)")
                #expect(request == .get(root: "/home/v/site", path: names.joined(separator: "/")))
            case .failure:
                #expect(parts.contains(".."), "\(path)")
                outside += 1
            }
        }
        #expect(outside > 500)
    }
}

@Suite struct TheFilesProtocol {
    /// Text of everything JSON escapes and of what it does not.
    private func text(_ rng: inout Xorshift) -> String {
        let pieces = ["a", "/", " ", "\"", "\\", "\u{1}", "\n", "é", "😀", "\u{7f}", "..", "%"]
        return (0..<rng.below(8)).map { _ in rng.pick(pieces) }.joined()
    }

    /// A request is one line of JSON, ended by its newline and holding no other, of its
    /// operation and its fields exactly: read back by a JSON reader as they were given, over
    /// generated requests of every operation and of text of every kind.
    @Test func aRequestIsOneLineOfItsFields() throws {
        var rng = Xorshift(0x1F83_D9AB_FB41_BD6B)
        for _ in 0..<3000 {
            let (root, path, name) = (text(&rng), text(&rng), text(&rng))
            let bytes = UInt64(rng.below(1 << 40))
            let (request, fields): (FilesRequest, [String: JSON]) =
                switch rng.below(3) {
                case 0: (.list(root: root, path: path), ["op": .string("list"), "root": .string(root), "path": .string(path)])
                case 1: (.get(root: root, path: path), ["op": .string("get"), "root": .string(root), "path": .string(path)])
                default:
                    (
                        .put(root: root, folder: path, name: name, bytes: bytes),
                        [
                            "op": .string("put"), "root": .string(root), "folder": .string(path),
                            "name": .string(name), "bytes": .number(Double(bytes)),
                        ]
                    )
                }
            let line = request.line
            #expect(line.last == UInt8(ascii: "\n") && line.filter { $0 == UInt8(ascii: "\n") }.count == 1)
            let json = try JSON(parsing: String(decoding: line.dropLast(), as: UTF8.self))
            guard case .object(let members) = json else {
                Issue.record("\(request): no object")
                continue
            }
            #expect(members.count == fields.count)
            for member in members { #expect(fields[member.name] == member.value, "\(request)") }
        }
    }

    /// An answer's line is cut from its connection's bytes however they arrive: the line,
    /// and everything after its newline, newlines among it, as it came.
    @Test func theAnswersLineIsCutFromItsBytesAsTheyArrive() {
        var rng = Xorshift(0x3C6E_F372_FE94_F82B)
        for _ in 0..<2000 {
            let line = rng.bytes(rng.below(200)).map { $0 == 10 ? 11 : $0 }
            let after = rng.bytes(rng.below(200))
            var all = line + [10] + after
            var cut = AnswerLine()
            var got: (line: [UInt8], after: [UInt8])?
            while !all.isEmpty {
                let piece = Array(all.prefix(rng.range(1, 40)))
                all.removeFirst(piece.count)
                switch got {
                case nil: got = cut.take(piece)
                case let came?: got = (came.line, came.after + piece)
                }
            }
            #expect(got?.line == line)
            #expect(got?.after == after)
        }
    }

    /// The service's answers read as what they say, and its refusal as the refusal it is
    /// for every request; a line that is neither is malformed.
    @Test func anAnswerReadsAsItsLine() throws {
        let line = { (text: String) in Array(text.utf8) }
        let listing = line(
            #"{"path":"Downloads","entries":[{"name":"a b","dir":false,"size":12,"mtime":-5},{"name":"d","dir":true,"size":64,"mtime":1.7e12}]}"#
        )
        #expect(
            try FilesListing(answer: listing)
                == FilesListing(
                    path: "Downloads",
                    entries: [
                        FilesEntry(name: "a b", kind: .file(size: 12), modified: -5),
                        FilesEntry(name: "d", kind: .folder, modified: 1.7e12),
                    ]))
        #expect(
            try FilesDownload(answer: line(#"{"name":"d.zip","type":"application/zip"}"#))
                == FilesDownload(name: "d.zip", type: "application/zip", size: .unsaid))
        #expect(
            try FilesDownload(answer: line(#"{"name":"a","type":"text/html","size":3}"#))
                == FilesDownload(name: "a", type: "text/html", size: .bytes(3)))
        #expect(try FilesSaved(answer: line(#"{"path":"up/a (1).png","size":9}"#)) == FilesSaved(path: "up/a (1).png", size: 9))
        let refusal = line(#"{"error":"outside the root","status":403}"#)
        let refused = FilesFault.refused(status: 403, why: "outside the root")
        #expect(throws: refused) { try FilesListing(answer: refusal) }
        #expect(throws: refused) { try FilesDownload(answer: refusal) }
        #expect(throws: refused) { try FilesSaved(answer: refusal) }
        for malformed in ["", "[]", "{}", #"{"name":"a","type":"t","size":-1}"#, #"{"path":"p","size":1.5}"#, "{"] {
            #expect(throws: FilesFault.malformed, "\(malformed)") { try FilesDownload(answer: line(malformed)) }
            #expect(throws: FilesFault.malformed, "\(malformed)") { try FilesListing(answer: line(malformed)) }
        }
    }
}
