// What the desktop opens, read on the device's side, the desktop's files as the app reaches
// them, and the files service's wire: a link is opened only of the web's schemes, a file is
// its folder and its name and is handed on whole; a reading's bytes are whole only at the
// size it said; and a request and an answer are each one line that reads as it was written.
import Foundation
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
}

@Suite struct TheFilesLines {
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
            try FilesAnswer.listing(listing)
                == FilesListing(
                    path: "Downloads",
                    entries: [
                        FilesEntry(name: "a b", kind: .file(size: 12), modified: -5),
                        FilesEntry(name: "d", kind: .folder, modified: 1.7e12),
                    ]))
        #expect(
            try FilesAnswer.download(line(#"{"name":"d.zip","type":"application/zip"}"#))
                == FilesDownload(name: "d.zip", type: "application/zip", size: .unsaid))
        #expect(
            try FilesAnswer.download(line(#"{"name":"a","type":"text/html","size":3}"#))
                == FilesDownload(name: "a", type: "text/html", size: .bytes(3)))
        #expect(try FilesAnswer.saved(line(#"{"path":"up/a (1).png","size":9}"#)) == FilesSaved(path: "up/a (1).png", size: 9))
        let refusal = line(#"{"error":"outside the root","status":403}"#)
        let refused = FilesFault.refused("outside the root")
        #expect(throws: refused) { try FilesAnswer.listing(refusal) }
        #expect(throws: refused) { try FilesAnswer.download(refusal) }
        #expect(throws: refused) { try FilesAnswer.saved(refusal) }
        for malformed in [
            "", "[]", "{}", #"{"name":"a","type":"t","size":-1}"#, #"{"path":"p","size":1.5}"#, "{",
            #"{"error":"no status"}"#,
        ] {
            #expect(throws: FilesFault.malformed, "\(malformed)") { try FilesAnswer.download(line(malformed)) }
            #expect(throws: FilesFault.malformed, "\(malformed)") { try FilesAnswer.listing(line(malformed)) }
        }
    }
}

@Suite struct TheDesktopsFiles {
    /// A reading's bytes come in order as its implementation gives them, and are whole
    /// exactly when they come to the size it said, or it said none: bytes that end at any
    /// other size end in the fault that says where they ended. Over generated bytes, cut
    /// into generated pieces, and sizes said and unsaid.
    @Test func aReadingIsWholeOnlyAtTheSizeItSaid() async {
        var rng = Xorshift(0x510E_527F_ADE6_82D1)
        var cut = 0
        for _ in 0..<2000 {
            let bytes = rng.bytes(rng.below(300))
            var pieces: [[UInt8]] = []
            var left = bytes[...]
            while !left.isEmpty || rng.below(4) == 0 {
                let piece = left.prefix(rng.below(60))
                pieces.append(Array(piece))
                left = left.dropFirst(piece.count)
            }
            let count = UInt64(bytes.count)
            let size: FilesDownload.Size =
                switch rng.below(4) {
                case 0: .unsaid
                case 1: .bytes(UInt64(rng.below(300)))
                default: .bytes(count)
                }
            let source = Pieces(pieces)
            let reading = FilesReading(FilesDownload(name: "n", type: "t", size: size)) { await source.next() }
            let read: Result<[UInt8], FilesFault>
            do throws(FilesFault) { read = .success(try await reading.whole()) } catch { read = .failure(error) }
            switch size {
            case .bytes(let said) where said != count:
                #expect(read == .failure(.cut(after: count, of: said)))
                cut += 1
            case .bytes, .unsaid: #expect(read == .success(bytes))
            }
        }
        #expect(cut > 300, "\(cut)")
    }

    /// A file the desktop opens is read whole from the desktop's files under its own
    /// folder, saved in the folder given under its own name, replacing one saved there by
    /// that name, and opened by the Files app's URL of what was saved; what the desktop
    /// refuses is said and nothing is saved of it. Over generated names and contents.
    @Test func aFileIsFetchedWholeSavedUnderItsNameAndOpenedInTheFilesApp() async throws {
        var rng = Xorshift(0x1F83_D9AB_5BE0_CD19)
        let documents = FileManager.default.temporaryDirectory.appending(
            path: "voxl-handoff-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: documents, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: documents) }
        var refused = 0
        for _ in 0..<60 {
            let name = (0..<rng.range(1, 10)).map { _ in rng.pick(["a", "b c", "é", "%", "#", "?", ".x"]) }.joined()
            let file = try DesktopFile(path: "/home/v/\(rng.pick(["site", "a b"]))/\(name)", type: "text/html")
            let saved = documents.appending(path: name, directoryHint: .notDirectory)
            let before = try? Data(contentsOf: saved)
            let bytes = rng.bytes(rng.range(1, 70_000))
            let files = MemoryFiles()
            let served = rng.below(3) != 0
            if served {
                _ = try await files.write(root: file.folder, folder: "", name: name, bytes: bytes)
            } else {
                _ = try await files.write(root: file.folder, folder: "", name: "\(name)-other", bytes: bytes)
            }
            let received: Result<URL, Unhanded>
            do throws(Unhanded) {
                received = .success(try await file.receive(from: files, into: documents))
            } catch {
                received = .failure(error)
            }
            if served {
                let url = try received.get()
                #expect(url.scheme == "shareddocuments")
                #expect(url.path(percentEncoded: false) == saved.path(percentEncoded: false))
                #expect(try Data(contentsOf: saved) == Data(bytes))
            } else {
                #expect(received == .failure(.unfetched(.refused("not found"))))
                let after = try? Data(contentsOf: saved)
                #expect(after == before)
                refused += 1
            }
        }
        #expect(refused > 6)
    }
}
