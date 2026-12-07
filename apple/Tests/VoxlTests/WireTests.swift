// The wire against voxl's own word of it: apple/Fixtures/wire.jsonl, which the Rust crate
// writes from its own writers and readers (src/relay/session/tests/apple.rs) and holds to
// what it writes; and web/src/wire.json and web/src/video-header.json, which the daemon
// and the page are each held to.
import Foundation
import Testing

@testable import Voxl

/// What a lane says its viewer holds, as a vector says it.
private func holds(_ said: Vector) throws -> Holds {
    let (name, of) = try said.arm()
    switch name {
    case "nothing": return .nothing
    case "through": return .through(Version(try of.uint32))
    default: throw Vector.Missing(description: "\(said): no such holding")
    }
}

private func coding(_ said: Vector) throws -> Coding {
    switch try said.string {
    case "key": return .key
    case "delta": return .delta
    default: throw Vector.Missing(description: "\(said): no such coding")
    }
}

/// A reader of one kind of message, and its writer: bytes to the message they are, and the
/// message to its bytes.
private func check<Message: Equatable>(
    kind: String,
    read: ([UInt8]) throws(Malformed) -> Message,
    write: (Message) -> [UInt8],
    stated: (Vector) throws -> Message
) throws -> (read: Int, refused: Int) {
    var counts = (read: 0, refused: 0)
    for vector in try vectors("wire.jsonl", kind: kind) {
        let bytes = try vector["bytes"].bytes
        if let why = try vector.field("why") {
            let refusal = try malformed(why)
            #expect(throws: refusal, "\(vector)") { try read(bytes) }
            counts.refused += 1
        } else {
            let message = try stated(try vector["is"])
            #expect(try read(bytes) == message, "\(vector)")
            #expect(write(message) == bytes, "\(vector)")
            counts.read += 1
        }
    }
    return counts
}

@Suite struct WireVectors {
    /// Every message the daemon writes on the control stream reads as the fields the daemon
    /// wrote it from, and is written back as the same bytes; and bytes the daemon's own
    /// reader refuses are refused, for the same cause.
    @Test func theDaemonsControlMessagesReadAsWrittenAndRefuseAsTheDaemonDoes() throws {
        let counts = try check(
            kind: "down",
            read: { (bytes: [UInt8]) throws(Malformed) in try Down(decoding: bytes) },
            write: \.encoded
        ) { said in
            let (name, of) = try said.arm()
            switch name {
            case "capability": return .capability(try Capability(bytes: try of.bytes))
            case "attached": return .attached
            case "text": return .text(try of.text)
            case "binary": return .binary(try of.bytes)
            default: throw Vector.Missing(description: "\(said): no such message")
            }
        }
        #expect(counts.read > 100 && counts.refused > 100, "\(counts)")
    }

    /// The same of the viewer's messages on the control stream.
    @Test func theViewersControlMessagesReadAsWrittenAndRefuseAsTheDaemonDoes() throws {
        let counts = try check(
            kind: "up",
            read: { (bytes: [UInt8]) throws(Malformed) in try Up(decoding: bytes) },
            write: \.encoded
        ) { said in
            let (name, of) = try said.arm()
            switch name {
            case "text": return .text(try of.text)
            case "binary": return .binary(try of.bytes)
            case "took": return .took(FrameSequence(try of.uint32))
            default: throw Vector.Missing(description: "\(said): no such message")
            }
        }
        #expect(counts.read > 100 && counts.refused > 100, "\(counts)")
    }

    /// What a lane says its viewer holds reads and writes as the daemon's, and a tag says
    /// how many bytes follow it, as the daemon reads a lane's first bytes.
    @Test func whatALaneHoldsReadsAsWrittenAndRefusesAsTheDaemonDoes() throws {
        let counts = try check(
            kind: "holds",
            read: { (bytes: [UInt8]) throws(Malformed) in try Holds(decoding: bytes) },
            write: \.encoded,
            stated: holds
        )
        #expect(counts.read > 100 && counts.refused > 100, "\(counts)")
        for vector in try vectors("wire.jsonl", kind: "holds") where try vector.field("is") != nil {
            let bytes = try vector["bytes"].bytes
            #expect(try Holds.after(tag: bytes[0]) == bytes.count - 1, "\(vector)")
        }
        for tag in UInt8.min...UInt8.max {
            let read = Result { () throws(Malformed) in try Holds.after(tag: tag) }
            let whole = Result { () throws(Malformed) in try Holds(decoding: [tag] + [0, 0, 0, 0]) }
            let alone = Result { () throws(Malformed) in try Holds(decoding: [tag]) }
            switch read {
            case .success(0): #expect(alone == .success(.nothing) && whole == .failure(.trailing))
            case .success: #expect(whole == .success(.through(Version(0))) && alone == .failure(.truncated))
            case .failure(let why): #expect(why == .tag(tag) && whole == .failure(.tag(tag)))
            }
        }
    }

    /// Every frame of a lane reads as its name and what the relay reads of it (the update's
    /// header and picture, or the packet), is written back as the same bytes, and what the
    /// viewer holds of the stream once it took an update is what the relay says; a frame
    /// the relay refuses (shorter than its name, of no track, an update short of its header
    /// or its picture, or with flags no reader knows) is refused for the same cause.
    @Test func framesReadAsTheRelayReadsThem() throws {
        var taken: [Holds] = []
        let counts = try check(
            kind: "frame",
            read: { (bytes: [UInt8]) throws(Malformed) in try Frame(decoding: bytes) },
            write: \.encoded
        ) { said in
            let sequence = FrameSequence(try said["sequence"].uint32)
            let (track, of) = try said["carries"].arm()
            switch track {
            case "video":
                let update = try VideoUpdate(
                    coding: try coding(try of["coding"]), version: Version(try of["version"].uint32),
                    pipe: PipeTime(tenthsOfAMillisecond: try of["pipe"].uint32),
                    picture: try of["picture"].bytes)
                #expect(update.holds == (try holds(try of["holds"])), "\(said)")
                taken.append(update.holds)
                // The page's message is the frame without its name.
                let frame = Frame(sequence: sequence, message: .video(update))
                #expect(Array(frame.encoded.dropFirst(4)) == (try said["page"].bytes), "\(said)")
                return frame
            case "audio":
                return Frame(sequence: sequence, message: .audio(OpusPacket(try of.bytes)))
            default: throw Vector.Missing(description: "\(said): no such track")
            }
        }
        #expect(counts.read > 100 && counts.refused > 300 && taken.count > 50, "\(counts)")
    }

    /// A lane's first bytes, as the relay writes them when it attaches one: the capability
    /// and what the viewer holds, and nothing else; and they read back as the two.
    @Test func aLanesFirstBytesAreTheCapabilityAndWhatItsViewerHolds() throws {
        for vector in try vectors("wire.jsonl", kind: "opening") {
            let opening = LaneOpening(
                capability: try Capability(bytes: try vector["capability"].bytes),
                holds: try holds(try vector["holds"]))
            #expect(opening.encoded == (try vector["bytes"].bytes), "\(vector)")
            #expect(try LaneOpening(decoding: opening.encoded) == opening, "\(vector)")
        }
    }

    /// A stream in pieces of any size comes out as its messages, whole and in order, as
    /// the daemon's framer cuts the same pieces.
    @Test func aStreamInPiecesIsCutBackIntoItsMessages() throws {
        var cut = 0
        for vector in try vectors("wire.jsonl", kind: "stream") {
            var framer = Framer()
            var messages: [[UInt8]] = []
            for chunk in try vector["chunks"].list {
                framer.push(try chunk.bytes)
                while let message = try framer.next() {
                    messages.append(message)
                }
            }
            #expect(messages == (try vector["messages"].list.map { try $0.bytes }), "\(vector)")
            cut += messages.count
        }
        #expect(cut > 60)
    }

    /// A length alone: of no bytes it is a whole message, up to the longest it is one to
    /// wait for, and over the longest it is refused as soon as it is whole.
    @Test func aLengthOverTheLongestIsRefusedAsSoonAsItIsWhole() throws {
        var seen: Set<String> = []
        for vector in try vectors("wire.jsonl", kind: "length") {
            var framer = Framer()
            framer.push(try vector["bytes"].bytes)
            let next = Result { () throws(Malformed) in try framer.next() }
            if let why = try vector.field("why") {
                #expect(next == .failure(try malformed(why)), "\(vector)")
                seen.insert("refused")
            } else {
                let stated = try vector["is"].string
                #expect(next == .success(stated == "empty" ? [] : nil), "\(vector)")
                seen.insert(stated)
            }
        }
        #expect(seen == ["empty", "waiting", "refused"])
    }
}

@Suite struct PageVectors {
    /// Every text the daemon writes for the page (`ServerMessage::json`), and the relay's
    /// word that a session ends, reads as the fields it was written from: a hello's scale
    /// to the bit.
    @Test func theDaemonsTextsReadAsTheFieldsTheyWereWrittenFrom() throws {
        var seen: [String: Int] = [:]
        for vector in try vectors("wire.jsonl", kind: "said") {
            let (kind, of) = try vector["is"].arm()
            let stated: Said
            switch kind {
            case "hello":
                let scale = try #require(UInt64(try of["scale"].string, radix: 16))
                stated = .hello(
                    Hello(codec: try of["codec"].text, resize: Hello.Resize(scale: Double(bitPattern: scale))))
            case "clip": stated = .clip(try of.text)
            case "mic": stated = .mic(on: try of.bool)
            case "open": stated = .open(try WebLink(try of["link"].text))
            case "close": stated = .close(why: try of.text)
            default: throw Vector.Missing(description: "\(vector): no such message")
            }
            let read = try Said(reading: try vector["text"].text)
            // A scale is compared by its bits: the daemon writes any finite float.
            if case (.hello(let got), .hello(let wanted)) = (read, stated) {
                #expect(got.resize.scale.bitPattern == wanted.resize.scale.bitPattern, "\(vector)")
            }
            #expect(read == stated, "\(vector)")
            seen[kind, default: 0] += 1
        }
        #expect(seen.count == 5 && seen.values.allSatisfy { $0 > 20 }, "\(seen)")
    }

    /// A text the relay refuses (`Greeting` in src/relay/session.rs) is refused; one it
    /// reads is JSON with its kind, so it is read or refused by the page's rule for its
    /// kind. Over the daemon's own texts with one thing wrong, and JSON's edges.
    @Test func aTextTheRelayRefusesIsRefused() throws {
        var seen: [String: Int] = [:]
        for vector in try vectors("wire.jsonl", kind: "relayed") {
            let text = try vector["text"].text
            let (relay, _) = try vector["relay"].arm()
            let read = Result { () throws(Said.Fault) in try Said(reading: text) }
            switch (relay, read) {
            case ("refused", .failure):
                seen["refused", default: 0] += 1
            case ("hello", .success(.hello)):
                seen["hello read", default: 0] += 1
            case ("hello", .failure(let fault)):
                let pages: [Said.Fault] = [.helloWithoutItsCodec, .helloWithoutItsResize]
                #expect(pages.contains(fault), "\(vector): \(fault)")
                seen["hello the page refuses", default: 0] += 1
            case ("other", .success(.clip)), ("other", .success(.mic)), ("other", .success(.open)),
                ("other", .success(.close)):
                seen["other read", default: 0] += 1
            case ("other", .failure(let fault)):
                #expect(fault != .notAMessage, "\(vector)")
                seen["other the page refuses", default: 0] += 1
            default:
                Issue.record("\(vector): the relay \(relay), the viewer \(read)")
            }
        }
        let needed = [
            "refused", "hello read", "hello the page refuses", "other read",
            "other the page refuses",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 5 }, "\(seen)")
    }

    /// A cursor's image and the desktop's clipboard image read as what they were written
    /// from, and a cursor of no size is the desktop hiding it.
    @Test func theDaemonsImagesReadAsWritten() throws {
        var seen: [String: Int] = [:]
        for vector in try vectors("wire.jsonl", kind: "shown") {
            let (kind, of) = try vector["is"].arm()
            let stated: Shown
            switch (kind, of.value as? String) {
            case ("clipImage", _): stated = .clipImage(try of.bytes)
            case ("cursor", "hidden"?): stated = .cursor(.hidden)
            case ("cursor", nil):
                stated = .cursor(
                    .image(
                        Cursor.Image(
                            width: try of["width"].uint16, height: try of["height"].uint16,
                            hotX: try of["hotX"].uint16, hotY: try of["hotY"].uint16,
                            serial: try of["serial"].uint32, rgba: try of["rgba"].bytes)))
            default: throw Vector.Missing(description: "\(vector): no such image")
            }
            let bytes = try vector["bytes"].bytes
            #expect(try Shown(reading: bytes) == stated, "\(vector)")
            // Cut anywhere, or with a byte more, a cursor is none: its header says its size.
            if case .cursor = stated {
                let cut = Array(bytes.dropLast(1 + seen.count % 3))
                #expect(throws: Shown.Fault.cursor(.truncated)) { try Shown(reading: cut) }
                #expect(throws: Shown.Fault.cursor(.trailing)) { try Shown(reading: bytes + [0]) }
            }
            switch stated {
            case .clipImage: seen["an image", default: 0] += 1
            case .cursor(.hidden): seen["no cursor", default: 0] += 1
            case .cursor(.image): seen["a cursor", default: 0] += 1
            }
        }
        #expect(seen.count == 3 && seen.values.allSatisfy { $0 > 10 }, "\(seen)")
    }

    /// A binary message of the control stream is read by its type byte: the lane's own
    /// types, the page's own, and a byte that is no type's are each refused as that.
    @Test func aBinaryMessageOfNoControlTypeIsRefused() throws {
        #expect(throws: Shown.Fault.untyped) { try Shown(reading: []) }
        for byte in UInt8.min...UInt8.max {
            let read = Result { () throws(Shown.Fault) in try Shown(reading: [byte, 0]) }
            switch Bin(rawValue: byte) {
            case .cursor: #expect(read == .failure(.cursor(.truncated)))
            case .clipImage: #expect(read == .success(.clipImage([0])))
            case .video, .audio, .clipImageUp, .micOpus, .took:
                #expect(read == .failure(.notTheControlStreams(Bin(rawValue: byte)!)))
            case nil: #expect(read == .failure(.type(byte)))
            }
        }
    }
}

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
}

@Suite struct ThePagesOwnFiles {
    /// The type bytes, the commands' words and the two audio formats are web/src/wire.json's,
    /// name for name: the file the daemon and the page are each held to.
    @Test func theTypeBytesAndTheWordsAreWireJsons() throws {
        let wire = Vector(
            value: try JSONSerialization.jsonObject(with: Data(try source("web/src/wire.json").utf8)),
            description: "wire.json")
        let bin = try wire["bin"].as([String: NSNumber].self).mapValues(\.uint8Value)
        #expect(bin == Dictionary(uniqueKeysWithValues: Bin.allCases.map { ("\($0)", $0.rawValue) }))
        let words = try wire["command"].as([String: String].self)
        #expect(
            words == Dictionary(uniqueKeysWithValues: Command.Word.allCases.map { ("\($0)", $0.rawValue) }))
        #expect(Track.video.rawValue == Bin.video.rawValue && Track.audio.rawValue == Bin.audio.rawValue)
        #expect(
            try wire["desktopAudio"].as([String: NSNumber].self).mapValues(\.intValue) == [
                "sampleRate": DesktopAudio.sampleRate, "channels": DesktopAudio.channels,
                "frameSamples": DesktopAudio.frameSamples, "packets": DesktopAudio.packets,
            ])
        #expect(
            try wire["microphone"].as([String: NSNumber].self).mapValues(\.intValue) == [
                "sampleRate": Microphone.sampleRate, "frameSamples": Microphone.frameSamples,
            ])
    }

    /// The page messages web/src/video-header.json holds the daemon's and the page's
    /// readers to: each is the video type byte, then the header, then the picture.
    @Test func aVideoHeaderIsWhatTheFixtureSays() throws {
        let cases = try Vector(
            value: try JSONSerialization.jsonObject(
                with: Data(try source("web/src/video-header.json").utf8)),
            description: "video-header.json"
        ).list
        #expect(cases.count >= 4)
        for stated in cases {
            let spaced = { (field: String) in try unhex(try stated[field].string.filter { $0 != " " }) }
            let (header, picture) = (try spaced("header"), try spaced("picture"))
            #expect(header.first == Bin.video.rawValue)
            let update = try VideoUpdate(decoding: header.dropFirst() + picture)
            #expect(update.coding == (try coding(try stated["coding"])))
            #expect(update.version == Version(try stated["version"].uint32))
            #expect(update.pipe == PipeTime(tenthsOfAMillisecond: try stated["pipe"].uint32))
            #expect(update.picture == picture && update.encoded == header.dropFirst() + picture)
        }
    }
}
