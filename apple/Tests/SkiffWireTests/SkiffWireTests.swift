import Foundation
import Testing

@testable import SkiffWire

private let fixturesDirectory = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent() // SkiffWireTests
    .deletingLastPathComponent() // Tests
    .deletingLastPathComponent() // apple
    .appendingPathComponent("Fixtures", isDirectory: true)

private func loadFixture(_ name: String) throws -> Data {
    try Data(contentsOf: fixturesDirectory.appendingPathComponent(name))
}

private func refusalRule(for error: ProtocolError) -> Skiff_Fixtures_RefusalRule {
    switch error {
    case .truncated: return .truncated
    case .overlongVarint: return .overlongVarint
    case .overMaxMessage: return .overMaxMessage
    case .wireDecode: return .wireDecode
    case .unknownField: return .unknownField
    case .missingOneof: return .missingOneof
    case .missingRequired: return .missingRequired
    case .outOfRange: return .outOfRange
    case .invalidLength: return .invalidLength
    case .invalidPattern: return .invalidPattern
    case .duplicateItem: return .duplicateItem
    case .cursorPixels: return .cursorPixels
    case .cursorHot: return .cursorHot
    case .selectionUnique: return .selectionUnique
    case .selectionTooLarge: return .selectionTooLarge
    case .representationText: return .representationText
    case .urlScheme: return .urlScheme
    case .urlInvalid: return .urlInvalid
    case .urlWithoutHost: return .urlWithoutHost
    case .pointerButtonsUnique: return .pointerButtonsUnique
    case .scrollMoveEmpty: return .scrollMoveEmpty
    case .discreteScrollEmpty: return .discreteScrollEmpty
    case .textCommitNul: return .textCommitNul
    case .audioSamples: return .audioSamples
    case .tabletButtonsUnique: return .tabletButtonsUnique
    case .deliverTextNul: return .deliverTextNul
    }
}

private func roundTripMessage(
    kind: Skiff_Fixtures_MessageKind,
    payload: Data
) throws(ProtocolError) -> Data {
    func check<M: WireMessage>(_ type: M.Type) throws(ProtocolError) -> Data {
        let decoded = try M.decode(payload)
        let reencoded = decoded.encode()
        let redecoded = try M.decode(reencoded)
        guard redecoded == decoded else {
            throw .wireDecode("re-decoded value differed from original decoded value")
        }
        return reencoded
    }

    switch kind {
    case .opening: return try check(Opening.self)
    case .answer: return try check(Answer.self)
    case .down: return try check(Down.self)
    case .up: return try check(Up.self)
    case .laneOpening: return try check(LaneOpening.self)
    case .frame: return try check(Frame.self)
    case .fromPage: return try check(FromPage.self)
    case .toPage: return try check(ToPage.self)
    }
}

@Suite struct SkiffWireTests {
    @Test func keysFixtureMatchesBijection144() throws {
        let data = try loadFixture("keys.binpb")
        let table = try decodeFixtureProto(Skiff_Fixtures_KeyTable.self, from: data)
        #expect(!hasUnknownFields(table))
        #expect(table.rows.count == 144)
        #expect(KeyUsage.allCases.count == 144)

        // KeyA must explicitly carry macVirtualKey == 0 (never conflated with nil).
        #expect(KeyUsage.keyA.macVirtualKey == 0)
        #expect(KeyUsage.fromMacVirtualKey(0) == .keyA)

        var seenHIDs = Set<UInt32>()
        var seenEvdevs = Set<UInt16>()
        var seenDOMs = Set<String>()
        var seenMacVKs = Set<UInt16>()
        var previousHID: UInt32 = 0

        for (index, row) in table.rows.enumerated() {
            #expect(!hasUnknownFields(row), "row \(index) has unknown fields")
            #expect(row.hasUsage, "row \(index) missing usage")
            #expect(row.hasDomCode, "row \(index) missing dom_code")
            #expect(row.hasEvdev, "row \(index) missing evdev")

            let hid = UInt32(row.usage.rawValue)
            let key = try #require(KeyUsage.fromHID(hid), "missing KeyUsage for HID \(hid)")
            #expect(KeyUsage.allCases[index] == key)
            #expect(key.hid == hid)
            #expect(hid > previousHID, "keys not ascending at \(key)")
            previousHID = hid
            #expect(seenHIDs.insert(hid).inserted)

            #expect(key.domCode == row.domCode)
            #expect(KeyUsage.fromDOMCode(row.domCode) == key)
            #expect(seenDOMs.insert(row.domCode).inserted)

            let evdev = try #require(UInt16(exactly: row.evdev))
            #expect(key.evdev == evdev)
            #expect(KeyUsage.fromEvdev(evdev) == key)
            #expect(seenEvdevs.insert(evdev).inserted)

            if row.hasMacVirtualKey {
                let vk = try #require(UInt16(exactly: row.macVirtualKey))
                #expect(key.macVirtualKey == vk, "\(key) macVirtualKey mismatch")
                #expect(KeyUsage.fromMacVirtualKey(vk) == key, "\(key) fromMacVirtualKey mismatch")
                #expect(seenMacVKs.insert(vk).inserted)
            } else {
                #expect(key.macVirtualKey == nil, "\(key) should have nil macVirtualKey")
            }
        }

        // Verify gaps and out-of-range lookups return nil.
        #expect(KeyUsage.fromHID(0x00) == nil)
        #expect(KeyUsage.fromHID(0x32) == nil)
        #expect(KeyUsage.fromHID(0xFF) == nil)
        #expect(KeyUsage.fromHID(0x1000) == nil)
        #expect(KeyUsage.fromEvdev(0) == nil)
        #expect(KeyUsage.fromEvdev(255) == nil)
        #expect(KeyUsage.fromEvdev(999) == nil)
        #expect(KeyUsage.fromMacVirtualKey(0x80) == nil)
        #expect(KeyUsage.fromDOMCode("") == nil)
        #expect(KeyUsage.fromDOMCode("NoSuchKey") == nil)
    }

    @Test func av1FixtureDecodesCleanly() throws {
        let data = try loadFixture("av1.binpb")
        let clip = try decodeFixtureProto(Skiff_Fixtures_Av1Clip.self, from: data)
        #expect(!hasUnknownFields(clip))
        #expect(clip.streams.count == 6)

        let temporalDelimiter = Data([0x12, 0x00])
        for (index, stream) in clip.streams.enumerated() {
            #expect(!hasUnknownFields(stream), "stream \(index) has unknown fields")
            #expect(stream.hasWidth && stream.width >= 1)
            #expect(stream.hasHeight && stream.height >= 1)
            #expect(stream.hasCodec)
            #expect(stream.hasLevel)
            #expect(stream.hasSequenceHeader && !stream.sequenceHeader.isEmpty)
            #expect(stream.hasAv1C && !stream.av1C.isEmpty)
            #expect(stream.hasKey && !stream.key.isEmpty)
            #expect(stream.hasDelta && !stream.delta.isEmpty)

            let codec = try Codec(stream.codec)
            #expect(codec.rawValue == stream.codec)
            #expect(stream.key.starts(with: temporalDelimiter))
            #expect(stream.delta.starts(with: temporalDelimiter))

            let keyFrame = try Frame(version: 1, coding: .key, pipeUs: 100, av1: stream.key)
            #expect(try Frame.decode(keyFrame.encode()) == keyFrame)
            let deltaFrame = try Frame(version: 2, coding: .delta, pipeUs: 120, av1: stream.delta)
            #expect(try Frame.decode(deltaFrame.encode()) == deltaFrame)
        }
    }

    @Test func wireFixtureConformance() throws {
        let data = try loadFixture("wire.binpb")
        let suite = try decodeFixtureProto(Skiff_Fixtures_WireCases.self, from: data)
        #expect(!hasUnknownFields(suite))
        #expect(suite.cases.count >= 150)

        var seenNames = Set<String>()
        var rulesSeen = Set<Skiff_Fixtures_RefusalRule>()
        var validCount = 0
        var refusedCount = 0

        for wireCase in suite.cases {
            #expect(!hasUnknownFields(wireCase))
            #expect(wireCase.hasName)
            let name = wireCase.name
            #expect(seenNames.insert(name).inserted, "duplicate case name: \(name)")

            let input = try #require(wireCase.input, "\(name): missing input")
            let verdict = try #require(wireCase.verdict, "\(name): missing verdict")

            switch (input, verdict) {
            case (.message(let msg), .canonical(let want)):
                #expect(!hasUnknownFields(msg), "\(name): WireMessage has unknown fields")
                #expect(msg.hasKind && msg.hasPayload, "\(name): incomplete WireMessage")
                validCount += 1

                let got = try roundTripMessage(kind: msg.kind, payload: msg.payload)
                #expect(got == want, "\(name): canonical mismatch")

                // Idempotence: canonical bytes decode and re-encode identically.
                let again = try roundTripMessage(kind: msg.kind, payload: got)
                #expect(again == got, "\(name): not idempotent")

            case (.message(let msg), .refused(let wantRule)):
                #expect(!hasUnknownFields(msg), "\(name): WireMessage has unknown fields")
                #expect(msg.hasKind && msg.hasPayload, "\(name): incomplete WireMessage")
                refusedCount += 1
                rulesSeen.insert(wantRule)

                do {
                    _ = try roundTripMessage(kind: msg.kind, payload: msg.payload)
                    Issue.record("\(name): expected refusal \(wantRule), but decoded cleanly")
                } catch {
                    #expect(
                        refusalRule(for: error) == wantRule,
                        "\(name): expected \(wantRule), got \(error)"
                    )
                }

            case (.framed(let framed), .canonical(let want)):
                validCount += 1
                let unframed = try unframeExact(framed)
                #expect(unframed == want, "\(name): unframed payload mismatch")
                let reframed = try frameBytes(want)
                #expect(reframed == framed, "\(name): re-framed bytes mismatch")

                // Verify streaming Framer yields the exact same payload 1 byte at a time.
                var framer = Framer()
                var collected: [Data] = []
                for byte in framed {
                    framer.push([byte])
                    while let frame = try framer.nextFrame() {
                        collected.append(frame)
                    }
                }
                try framer.finish()
                #expect(collected == [want], "\(name): streaming framer mismatch")

            case (.framed(let framed), .refused(let wantRule)):
                refusedCount += 1
                rulesSeen.insert(wantRule)

                do {
                    _ = try decodeFramedSlice(framed)
                    Issue.record("\(name): expected framed refusal \(wantRule), but decoded cleanly")
                } catch {
                    #expect(
                        refusalRule(for: error) == wantRule,
                        "\(name): expected framed \(wantRule), got \(error)"
                    )
                }
            }
        }

        #expect(validCount >= 80)
        #expect(refusedCount >= 80)
        for rule in Skiff_Fixtures_RefusalRule.allCases {
            #expect(rulesSeen.contains(rule), "wire.binpb missing coverage for \(rule)")
        }
    }

    @Test func streamingFramerArbitraryChunkingAndErrors() throws {
        let messages: [Data] = [
            Opening.join.encode(),
            Opening.stats.encode(),
            Opening.open(.external(try SkiffURL("https://example.com/a?x=1"))).encode(),
            Opening.open(.surface(.show(try SurfaceShow(url: try SkiffURL("http://localhost:3000/app"))))).encode(),
            Opening.open(.surface(.dismiss)).encode(),
            Data(repeating: 0xAB, count: 300),
        ]
        var stream = Data()
        for msg in messages {
            try writeFramedBytes(msg, into: &stream)
        }

        var framer = Framer()
        var decoded: [Data] = []
        for byte in stream {
            framer.push([byte])
            while let frame = try framer.nextFrame() {
                decoded.append(frame)
            }
        }
        try framer.finish()
        #expect(framer.isEmpty)
        #expect(decoded == messages)

        // Partial frame at EOF returns .truncated.
        var partial = Framer()
        partial.push([0x05, 0x01, 0x02])
        #expect(try partial.nextFrame() == nil)
        #expect(throws: ProtocolError.truncated) {
            try partial.finish()
        }

        // Overlong varint fails immediately without waiting for more bytes.
        var overlong = Framer()
        overlong.push([UInt8](repeating: 0x80, count: 10))
        #expect(throws: ProtocolError.overlongVarint) {
            _ = try overlong.nextFrame()
        }

        // Over-max message fails immediately as soon as varint completes.
        var huge = Framer()
        var header = Data()
        encodeVarint(UInt64(maxMessage + 1), into: &header)
        huge.push(header)
        #expect(throws: ProtocolError.overMaxMessage(length: UInt64(maxMessage + 1))) {
            _ = try huge.nextFrame()
        }

        // Trailing bytes rejected by unframeExact.
        let extra = Data([0x01, 0xAA, 0xBB])
        #expect(throws: ProtocolError.wireDecode("trailing bytes after frame")) {
            _ = try unframeExact(extra)
        }

        // Sliced Data with non-zero startIndex works cleanly.
        let prefixed = Data([0xFF, 0xFF]) + stream
        let slice = prefixed.dropFirst(2)
        let (firstMsg, rest) = try Opening.decodeFramed(slice)
        #expect(firstMsg == .join)
        #expect(!rest.isEmpty)
    }

    @Test func capabilityRedactionSchemaDigestAndSkiffURLEdges() throws {
        let cap = try Capability(bytes: [UInt8](repeating: 0xDE, count: 32))
        #expect(String(describing: cap) == "Capability([REDACTED])")
        #expect(String(reflecting: cap) == "Capability([REDACTED])")
        #expect(!String(reflecting: cap).lowercased().contains("de"))
        #expect(cap == (try Capability(bytes: [UInt8](repeating: 0xDE, count: 32))))
        #expect(cap != (try Capability(bytes: [UInt8](repeating: 0xDF, count: 32))))
        #expect(Capability.mint().bytes.count == 32)

        #expect(SchemaDigest.current.isCurrent)
        let other = try SchemaDigest(bytes: [UInt8](repeating: 0, count: 32))
        #expect(!other.isCurrent)

        // Valid URLs including IPv6 zone ID, IPv4-mapped IPv6, and ports 0..65535.
        let ok1 = try SkiffURL("http://[fe80::1%25en0]:8080/ok")
        #expect(ok1.foundationURL != nil)
        _ = try SkiffURL("http://[::ffff:192.0.2.1]/path")
        _ = try SkiffURL("https://[1:2:3:4:5:6:7::]/")
        _ = try SkiffURL("https://[::]/")
        _ = try SkiffURL("http://example.com:0/")
        _ = try SkiffURL("http://example.com:65535/a%20b?x=1#f")

        // OpenTarget round-trips on Opening & Down.
        for target in [
            OpenTarget.external(ok1),
            OpenTarget.surface(.show(try SurfaceShow(url: try SkiffURL("https://example.com/preview")))),
            OpenTarget.surface(
                .show(
                    try SurfaceShow(
                        url: try SkiffURL("http://127.0.0.1:8787/brief.html"),
                        target: 42,
                        origin: "Terminal - ◑ metis"))),
            OpenTarget.surface(.dismiss),
        ] {
            let opening = Opening.open(target)
            #expect(try Opening.decode(opening.encode()) == opening)
            let down = Down.openTarget(target)
            #expect(try Down.decode(down.encode()) == down)
        }

        // Rejected length, scheme, host, IPv6, port, and percent-encoding edge cases.
        #expect(throws: ProtocolError.invalidLength("url.raw")) {
            _ = try SkiffURL("")
        }
        #expect(throws: ProtocolError.invalidLength("url.raw")) {
            _ = try SkiffURL("https://example.com/" + String(repeating: "a", count: 8173))
        }
        #expect(throws: ProtocolError.urlScheme) {
            _ = try SkiffURL("ftp://example.com/file")
        }
        #expect(throws: ProtocolError.urlScheme) {
            _ = try SkiffURL("javascript:alert(1)")
        }
        #expect(throws: ProtocolError.urlScheme) {
            _ = try SkiffURL("HTTPS://example.com")
        }
        #expect(throws: ProtocolError.urlWithoutHost) {
            _ = try SkiffURL("https://")
        }
        #expect(throws: ProtocolError.urlWithoutHost) {
            _ = try SkiffURL("https:///path")
        }
        #expect(throws: ProtocolError.urlWithoutHost) {
            _ = try SkiffURL("http://:8080/path")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("https://example.com/a b")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("https://[::1/path")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("http://example.com/%ZZ")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("https://[1:2:3:4:5:6:7:8::]/")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("https://[::ffff:192.0.2.999]/")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("https://exa%ffmple.com/")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("https://example.com/café")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("http://example.com:65536/")
        }
        #expect(throws: ProtocolError.urlInvalid) {
            _ = try SkiffURL("http://example.com:99999999999999999999/")
        }
    }

    @Test func wireTypeMismatchesAndNestedUnknownsAndCompaction() throws {
        // Known enum field (Answer.told = field 3) sent with wrong wire type (length-delimited) -> wireDecode.
        do {
            _ = try Answer.decode(Data([0x1A, 0x01, 0x01]))
            Issue.record("expected wireDecode")
        } catch {
            #expect(refusalRule(for: error) == .wireDecode)
        }

        // Known oneof submessage field (Down.open = field 1) sent with wrong wire type (varint) -> wireDecode.
        do {
            _ = try Down.decode(Data([0x08, 0x01]))
            Issue.record("expected wireDecode")
        } catch {
            #expect(refusalRule(for: error) == .wireDecode)
        }

        // Unknown closed-enum value on Up.audio (field 11, wire 0: 0x58) and Up.mic (field 12: 0x60) -> unknownField.
        #expect(throws: ProtocolError.unknownField) {
            _ = try Up.decode(Data([0x58, 0x63]))
        }
        #expect(throws: ProtocolError.unknownField) {
            _ = try Up.decode(Data([0x60, 0x63]))
        }

        // Framer compaction across >4 KiB of streamed frames.
        var framer = Framer()
        let chunk = Data(repeating: 0x42, count: 600)
        var wire = Data()
        for _ in 0..<12 {
            try writeFramedBytes(chunk, into: &wire)
        }
        framer.push(wire)
        var count = 0
        while let frame = try framer.nextFrame() {
            #expect(frame == chunk)
            count += 1
        }
        #expect(count == 12)
        try framer.finish()

        // Domain constructor boundary checks (Unicode scalar count vs UTF-8 byte count).
        let emoji1024 = String(repeating: "🎉", count: 1024) // 1024 scalars, 4096 UTF-8 bytes
        #expect(try Failure(emoji1024).detail == emoji1024)
        #expect(try TextCommit(emoji1024).text == emoji1024)
        let emoji1025 = String(repeating: "🎉", count: 1025)
        #expect(throws: ProtocolError.invalidLength("detail")) {
            _ = try Failure(emoji1025)
        }
        #expect(throws: ProtocolError.invalidLength("text_commit.text")) {
            _ = try TextCommit(emoji1025)
        }
        #expect(throws: ProtocolError.textCommitNul) {
            _ = try TextCommit("ok\u{0000}bad")
        }
        #expect(throws: ProtocolError.audioSamples(500)) {
            _ = try AudioSamples(samples: 500)
        }
        #expect(AudioSamples.allCases.map(\.count) == [120, 240, 480, 960, 1920, 2880])

        // PointerEvent, ScrollMove, ContinuousScroll, TextDelete, WatchState, StreamWish round-trips.
        let p = try Point(x: 256, y: 512)
        let events: [Up] = [
            .pointer(.move(try PointerMove(at: p))),
            .pointer(
                .buttons(
                    try PointerButtons(
                        buttons: [ButtonChange(button: .primary, state: .pressed)],
                        scroll: .continuous(.move(try ScrollMove(dx: 0, dy: -128, phase: .began)))))),
            .pointer(.scroll(.continuous(.stop(.ended)))),
            .pointer(.scroll(.continuous(.stop(.cancelled)))),
            .textDelete(try TextDelete.make(before: 3, after: 0)),
            .textDelete(try TextDelete.make(before: 0, after: 5)),
            .textDelete(try TextDelete.make(before: 2, after: 4)),
            .watch(.off),
            .watch(.watching(.nothing)),
            .watch(.watching(.through(42))),
            .took(7),
            .audio(.off),
            .audio(.on),
            .mic(.off),
            .mic(.on),
        ]
        for up in events {
            #expect(try Up.decode(up.encode()) == up)
        }
        #expect(throws: ProtocolError.scrollMoveEmpty) {
            _ = try ScrollMove(dx: 0, dy: 0, phase: .began)
        }
        #expect(throws: ProtocolError.invalidLength("pointer_buttons.buttons")) {
            _ = try PointerButtons(buttons: [])
        }
        #expect(throws: ProtocolError.outOfRange("text_delete.before")) {
            _ = try TextDelete.make(before: 0, after: 0)
        }
    }

    @Test func tabletFrameRoundTripAndStrictValidation() throws {
        let p = try Point(x: 12_800, y: 25_600)
        let hover = TabletPose.hover(
            try HoverPose(
                at: p,
                distance: 16_384,
                tiltX256: -11_520,
                tiltY256: 5_760,
                rotation256: 92_159,
                dtUs: 0))
        let contact = TabletPose.contact(
            try ContactPose(
                at: p,
                pressure: 32_768,
                tiltX256: -11_520,
                tiltY256: 5_760,
                rotation256: 92_159,
                dtUs: 4_167))

        // ProximityIn (pen & eraser, hover & contact), Update (poses & buttons), ProximityOut, Gesture.
        for tool in TabletTool.allCases {
            for pose in [hover, contact] {
                let proxIn = Up.tablet(.proximityIn(TabletProximityIn(tool: tool, pose: pose)))
                let encoded = proxIn.encode()
                #expect(try Up.decode(encoded) == proxIn)
                let fromPage = FromPage.up(proxIn)
                #expect(try FromPage.decode(fromPage.encode()) == fromPage)
            }
        }

        let batch64 = Array(repeating: contact, count: TabletPoses.maxPoses)
        let posesUpdate = Up.tablet(
            .update(
                .poses(
                    try TabletPoses(
                        poses: batch64,
                        buttons: [
                            TabletButtonChange(button: .stylus, state: .pressed),
                            TabletButtonChange(button: .stylus2, state: .released),
                            TabletButtonChange(button: .stylus3, state: .pressed),
                        ]))))
        #expect(try Up.decode(posesUpdate.encode()) == posesUpdate)

        let buttonsUpdate = Up.tablet(
            .update(
                .buttons(
                    try TabletButtons(buttons: [
                        TabletButtonChange(button: .stylus, state: .released)
                    ]))))
        #expect(try Up.decode(buttonsUpdate.encode()) == buttonsUpdate)

        let proxOut = Up.tablet(.proximityOut)
        #expect(try Up.decode(proxOut.encode()) == proxOut)

        let doubleTap = Up.tablet(.gesture(.doubleTap))
        #expect(try Up.decode(doubleTap.encode()) == doubleTap)

        // Domain boundary refusals.
        #expect(throws: ProtocolError.outOfRange("hover_pose.distance")) {
            _ = try HoverPose(at: p, distance: 65_536)
        }
        #expect(throws: ProtocolError.outOfRange("contact_pose.pressure")) {
            _ = try ContactPose(at: p, pressure: 65_536)
        }
        #expect(throws: ProtocolError.outOfRange("contact_pose.tilt_x_256")) {
            _ = try ContactPose(at: p, tiltX256: 23_041)
        }
        #expect(throws: ProtocolError.outOfRange("contact_pose.tilt_x_256")) {
            _ = try ContactPose(at: p, tiltX256: -23_041)
        }
        #expect(throws: ProtocolError.outOfRange("hover_pose.tilt_y_256")) {
            _ = try HoverPose(at: p, tiltY256: 23_041)
        }
        #expect(throws: ProtocolError.outOfRange("contact_pose.rotation_256")) {
            _ = try ContactPose(at: p, rotation256: 92_160)
        }
        #expect(throws: ProtocolError.outOfRange("hover_pose.dt_us")) {
            _ = try HoverPose(at: p, dtUs: 100_001)
        }
        #expect(throws: ProtocolError.invalidLength("tablet_poses.poses")) {
            _ = try TabletPoses(poses: [])
        }
        #expect(throws: ProtocolError.invalidLength("tablet_poses.poses")) {
            _ = try TabletPoses(poses: Array(repeating: contact, count: 65))
        }
        #expect(throws: ProtocolError.invalidLength("tablet_buttons.buttons")) {
            _ = try TabletButtons(buttons: [])
        }
        #expect(throws: ProtocolError.tabletButtonsUnique) {
            _ = try TabletButtons(buttons: [
                TabletButtonChange(button: .stylus, state: .pressed),
                TabletButtonChange(button: .stylus, state: .released),
            ])
        }

        // Wire-level refusals: out-of-range uint32 pressure (65536), missing oneof on TabletFrame,
        // and unknown closed enum on TabletProximityIn.tool and TabletFrame.gesture.
        var badPressure = Skiff_ContactPose()
        badPressure.at = Skiff_Point.with { $0.x = 0; $0.y = 0 }
        badPressure.pressure = 65_536
        badPressure.tiltX256 = 0
        badPressure.tiltY256 = 0
        badPressure.rotation256 = 0
        badPressure.dtUs = 0
        var badUp = Skiff_Up()
        badUp.tablet = Skiff_TabletFrame.with {
            $0.proximityIn = Skiff_TabletProximityIn.with {
                $0.tool = .pen
                $0.pose = Skiff_TabletPose.with { $0.contact = badPressure }
            }
        }
        #expect(throws: ProtocolError.outOfRange("contact_pose.pressure")) {
            _ = try Up.decode(try badUp.serializedData())
        }

        var emptyTabletFrame = Skiff_Up()
        emptyTabletFrame.tablet = Skiff_TabletFrame()
        #expect(throws: ProtocolError.missingOneof("tablet_frame.event")) {
            _ = try Up.decode(try emptyTabletFrame.serializedData())
        }

        // Unknown closed-enum value on TabletProximityIn.tool (field 1, value 99) -> unknownField.
        // Tag for Up.tablet (field 14, wire 2) = (14 << 3) | 2 = 0x72.
        // Inside TabletFrame: proximity_in (field 1, wire 2) = 0x0A.
        // Inside TabletProximityIn: tool = 99 -> 0x08, 0x63.
        let unknownToolWire = Data([0x72, 0x04, 0x0A, 0x02, 0x08, 0x63])
        #expect(throws: ProtocolError.unknownField) {
            _ = try Up.decode(unknownToolWire)
        }

        // Unknown closed-enum value on TabletFrame.gesture (field 4, wire 0: 0x20, value 99) -> unknownField.
        let unknownGestureWire = Data([0x72, 0x02, 0x20, 0x63])
        #expect(throws: ProtocolError.unknownField) {
            _ = try Up.decode(unknownGestureWire)
        }
    }

    @Test func deliverRoundTripValidationAndNormalization() throws {
        // Text and PNG round-trips (both submit: false and submit: true), directly and via FromPage.
        let samplePNG = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00])
        let validDelivers: [Deliver] = [
            try Deliver(text: "hello world", submit: false),
            try Deliver(text: "line 1\nline 2\n🎉", submit: true),
            try Deliver(text: "targeted reply", submit: true, target: 42),
            try Deliver(text: "max target", submit: false, target: UInt64.max),
            try Deliver(png: samplePNG, submit: false),
            try Deliver(png: samplePNG, submit: true),
            try Deliver(png: samplePNG, submit: false, target: 1),
            try Deliver(payload: .text("via payload"), submit: false),
            try Deliver(payload: .text("via targeted payload"), submit: true, target: 99),
            try Deliver(payload: .png(samplePNG), submit: true),
            try Deliver(payload: .png(samplePNG), submit: false, target: 777),
        ]
        for deliver in validDelivers {
            let up = Up.deliver(deliver)
            let encoded = up.encode()
            #expect(try Up.decode(encoded) == up)
            let rawProto = try Skiff_Up(serializedBytes: encoded)
            #expect(rawProto.deliver.hasTarget == (deliver.target != nil))
            if let expectedTarget = deliver.target {
                #expect(rawProto.deliver.target == expectedTarget)
            }
            let fromPage = FromPage.up(up)
            #expect(try FromPage.decode(fromPage.encode()) == fromPage)
        }

        // Exact maxBytes (16 MiB) boundary succeeds; +1 byte fails.
        let maxText = String(repeating: "a", count: Deliver.maxBytes)
        let maxDeliverText = try Deliver(text: maxText, submit: false)
        #expect(maxDeliverText.byteLength == Deliver.maxBytes)
        let maxPNG = Data(count: Deliver.maxBytes)
        let maxDeliverPNG = try Deliver(png: maxPNG, submit: true)
        #expect(maxDeliverPNG.byteLength == Deliver.maxBytes)

        // Domain constructor refusals.
        #expect(throws: ProtocolError.invalidLength("deliver.text")) {
            _ = try Deliver(text: "", submit: false)
        }
        #expect(throws: ProtocolError.invalidLength("deliver.text")) {
            _ = try Deliver(text: String(repeating: "a", count: Deliver.maxBytes + 1), submit: false)
        }
        #expect(throws: ProtocolError.deliverTextNul) {
            _ = try Deliver(text: "ok\u{0000}bad", submit: true)
        }
        #expect(throws: ProtocolError.deliverTextNul) {
            _ = try Deliver(text: "\u{0000}", submit: false)
        }
        #expect(throws: ProtocolError.invalidLength("deliver.png")) {
            _ = try Deliver(png: Data(), submit: true)
        }
        #expect(throws: ProtocolError.invalidLength("deliver.png")) {
            _ = try Deliver(png: Data(count: Deliver.maxBytes + 1), submit: false)
        }
        #expect(throws: ProtocolError.outOfRange("deliver.target")) {
            _ = try Deliver(text: "hello", submit: true, target: 0)
        }
        #expect(throws: ProtocolError.outOfRange("deliver.target")) {
            _ = try Deliver(png: samplePNG, submit: false, target: 0)
        }
        #expect(throws: ProtocolError.outOfRange("deliver.target")) {
            _ = try Deliver(payload: .text("hello"), submit: true, target: 0)
        }
        #expect(throws: ProtocolError.outOfRange("deliver.target")) {
            _ = try Deliver(payload: .png(samplePNG), submit: false, target: 0)
        }

        // Wire-level strict decoding refusals.
        var missingPayloadUp = Skiff_Up()
        missingPayloadUp.deliver = Skiff_Deliver.with { $0.submit = true }
        #expect(throws: ProtocolError.missingOneof("deliver.payload")) {
            _ = try Up.decode(try missingPayloadUp.serializedData())
        }

        var emptyDeliverUp = Skiff_Up()
        emptyDeliverUp.deliver = Skiff_Deliver()
        #expect(throws: ProtocolError.missingOneof("deliver.payload")) {
            _ = try Up.decode(try emptyDeliverUp.serializedData())
        }

        var missingSubmitTextUp = Skiff_Up()
        missingSubmitTextUp.deliver = Skiff_Deliver.with { $0.text = "hi" }
        #expect(throws: ProtocolError.missingRequired("deliver.submit")) {
            _ = try Up.decode(try missingSubmitTextUp.serializedData())
        }

        var missingSubmitPNGUp = Skiff_Up()
        missingSubmitPNGUp.deliver = Skiff_Deliver.with { $0.png = samplePNG }
        #expect(throws: ProtocolError.missingRequired("deliver.submit")) {
            _ = try Up.decode(try missingSubmitPNGUp.serializedData())
        }

        var emptyTextWire = Skiff_Up()
        emptyTextWire.deliver = Skiff_Deliver.with {
            $0.text = ""
            $0.submit = true
        }
        #expect(throws: ProtocolError.invalidLength("deliver.text")) {
            _ = try Up.decode(try emptyTextWire.serializedData())
        }

        var emptyPNGWire = Skiff_Up()
        emptyPNGWire.deliver = Skiff_Deliver.with {
            $0.png = Data()
            $0.submit = false
        }
        #expect(throws: ProtocolError.invalidLength("deliver.png")) {
            _ = try Up.decode(try emptyPNGWire.serializedData())
        }

        var nulTextWire = Skiff_Up()
        nulTextWire.deliver = Skiff_Deliver.with {
            $0.text = "a\u{0000}b"
            $0.submit = false
        }
        #expect(throws: ProtocolError.deliverTextNul) {
            _ = try Up.decode(try nulTextWire.serializedData())
        }

        var zeroTargetTextWire = Skiff_Up()
        zeroTargetTextWire.deliver = Skiff_Deliver.with {
            $0.text = "hi"
            $0.submit = true
            $0.target = 0
        }
        #expect(throws: ProtocolError.outOfRange("deliver.target")) {
            _ = try Up.decode(try zeroTargetTextWire.serializedData())
        }

        var zeroTargetPNGWire = Skiff_Up()
        zeroTargetPNGWire.deliver = Skiff_Deliver.with {
            $0.png = samplePNG
            $0.submit = false
            $0.target = 0
        }
        #expect(throws: ProtocolError.outOfRange("deliver.target")) {
            _ = try Up.decode(try zeroTargetPNGWire.serializedData())
        }

        // Wire-type mismatch on Deliver.target (field 4, wire type 2 length-delimited: 0x22) -> wireDecode.
        do {
            let badTargetWireType = Data([0x7A, 0x08, 0x0A, 0x01, 0x61, 0x18, 0x01, 0x22, 0x01, 0x01])
            _ = try Up.decode(badTargetWireType)
            Issue.record("expected wireDecode for Deliver.target wire type mismatch")
        } catch {
            #expect(refusalRule(for: error) == .wireDecode)
        }

        // Unknown field inside Deliver (field 99 varint = 1):
        // Up.deliver (field 15, wire 2 = 0x7A), length 7:
        // text="a" (0x0A, 0x01, 0x61), submit=true (0x18, 0x01), field 99 varint 1 (0x98, 0x06, 0x01) -> len 8.
        let unknownInsideDeliver = Data([0x7A, 0x08, 0x0A, 0x01, 0x61, 0x18, 0x01, 0x98, 0x06, 0x01])
        #expect(throws: ProtocolError.unknownField) {
            _ = try Up.decode(unknownInsideDeliver)
        }

        // Wire-type mismatch on Up.deliver (field 15, wire type 0 varint: (15 << 3) | 0 = 0x78) -> wireDecode.
        do {
            _ = try Up.decode(Data([0x78, 0x01]))
            Issue.record("expected wireDecode for Up.deliver wire type mismatch")
        } catch {
            #expect(refusalRule(for: error) == .wireDecode)
        }

        // Wire-type mismatch on Deliver.submit (field 3, wire type 2 length-delimited: 0x1A) -> wireDecode.
        do {
            let badSubmitWireType = Data([0x7A, 0x06, 0x0A, 0x01, 0x61, 0x1A, 0x01, 0x01])
            _ = try Up.decode(badSubmitWireType)
            Issue.record("expected wireDecode for Deliver.submit wire type mismatch")
        } catch {
            #expect(refusalRule(for: error) == .wireDecode)
        }

        // Deliver.normalizedText behavior.
        #expect(Deliver.normalizedText("", submit: true) == nil)
        #expect(Deliver.normalizedText("   \t\r\n  \n ", submit: true) == nil)
        #expect(Deliver.normalizedText("\0\0", submit: false) == nil)
        #expect(Deliver.normalizedText("\0 \t\r\n\0", submit: true) == nil)

        #expect(
            Deliver.normalizedText("claude --fix  \n\t ", submit: true)
                == (try Deliver(text: "claude --fix", submit: true)))
        #expect(
            Deliver.normalizedText("line 1\nline 2\nline 3", submit: false)
                == (try Deliver(text: "line 1\nline 2\nline 3", submit: false)))
        #expect(
            Deliver.normalizedText("  indented\n    nested  \n\n", submit: true)
                == (try Deliver(text: "  indented\n    nested", submit: true)))
        #expect(
            Deliver.normalizedText("alpha\r\n\r\nbeta\rgam\0ma\r\n  ", submit: true)
                == (try Deliver(text: "alpha\n\nbeta\ngamma", submit: true)))

        // Over maxBytes returns nil; trailing whitespace trimmed down to exact maxBytes succeeds.
        #expect(
            Deliver.normalizedText(String(repeating: "a", count: Deliver.maxBytes + 1), submit: true)
                == nil)
        #expect(
            Deliver.normalizedText(maxText + "  \r\n", submit: false)?.byteLength == Deliver.maxBytes)

        // Target propagation and zero target refusal in normalizedText.
        #expect(Deliver.normalizedText("hello", submit: true, target: 0) == nil)
        #expect(
            Deliver.normalizedText("reply text  \r\n", submit: true, target: 55)
                == (try Deliver(text: "reply text", submit: true, target: 55)))
    }

    @Test func surfaceShowRoundTripAndStrictValidation() throws {
        let url = try SkiffURL("http://abc123.localhost:8787/brief.html")
        let exact128ASCII = String(repeating: "a", count: SurfaceShow.maxOriginBytes)
        let exact128Emoji = String(repeating: "🎉", count: SurfaceShow.maxOriginBytes / 4) // 32 scalars = 128 UTF-8 bytes

        let validShows: [SurfaceShow] = [
            try SurfaceShow(url: url),
            try SurfaceShow(url: url, target: 1),
            try SurfaceShow(url: url, target: UInt64.max),
            try SurfaceShow(url: url, origin: "Terminal - ◑ metis"),
            try SurfaceShow(url: url, target: 42, origin: "Terminal - ◑ metis"),
            try SurfaceShow(url: url, target: 7, origin: exact128ASCII),
            try SurfaceShow(url: url, target: 8, origin: exact128Emoji),
        ]

        for show in validShows {
            let down = Down.openTarget(.surface(.show(show)))
            let encodedDown = down.encode()
            #expect(try Down.decode(encodedDown) == down)
            let rawDown = try Skiff_Down(serializedBytes: encodedDown)
            let rawShow = rawDown.openTarget.surface.show
            #expect(rawShow.hasURL)
            #expect(rawShow.hasTarget == (show.target != nil))
            #expect(rawShow.hasOrigin == (show.origin != nil))
            if let target = show.target {
                #expect(rawShow.target == target)
            }
            if let origin = show.origin {
                #expect(rawShow.origin == origin)
            }

            let opening = Opening.open(.surface(.show(show)))
            #expect(try Opening.decode(opening.encode()) == opening)
        }

        // Domain constructor refusals.
        #expect(throws: ProtocolError.outOfRange("surface_show.target")) {
            _ = try SurfaceShow(url: url, target: 0)
        }
        #expect(throws: ProtocolError.outOfRange("surface_show.target")) {
            _ = try SurfaceShow(url: url, target: 0, origin: "Terminal")
        }
        #expect(throws: ProtocolError.invalidLength("surface_show.origin")) {
            _ = try SurfaceShow(url: url, origin: "")
        }
        #expect(throws: ProtocolError.invalidLength("surface_show.origin")) {
            _ = try SurfaceShow(url: url, origin: String(repeating: "a", count: SurfaceShow.maxOriginBytes + 1))
        }
        #expect(throws: ProtocolError.invalidLength("surface_show.origin")) {
            // 33 emoji scalars = 132 UTF-8 bytes (> 128 bytes).
            _ = try SurfaceShow(url: url, origin: String(repeating: "🎉", count: 33))
        }
        for badOrigin in [
            "a\u{0000}b",
            "line1\nline2",
            "line1\rline2",
            "col1\tcol2",
            "esc\u{001B}[31m",
            "del\u{007F}char",
            "c1\u{0085}nel",
        ] {
            #expect(throws: ProtocolError.invalidLength("surface_show.origin")) {
                _ = try SurfaceShow(url: url, origin: badOrigin)
            }
        }

        // Wire-level strict decoding refusals.
        func wrapDown(_ show: Skiff_SurfaceShow) throws -> Data {
            var down = Skiff_Down()
            down.openTarget = Skiff_OpenTarget.with {
                $0.surface = Skiff_SurfaceAction.with {
                    $0.show = show
                }
            }
            return try down.serializedData()
        }

        // Missing url.
        #expect(throws: ProtocolError.missingRequired("surface_show.url")) {
            _ = try Down.decode(try wrapDown(Skiff_SurfaceShow.with { $0.target = 1 }))
        }

        // Explicit target == 0 on wire.
        #expect(throws: ProtocolError.outOfRange("surface_show.target")) {
            let wire = try wrapDown(Skiff_SurfaceShow.with {
                $0.url = Skiff_Url.with { $0.raw = url.raw }
                $0.target = 0
            })
            _ = try Down.decode(wire)
        }

        // Explicit empty origin on wire.
        #expect(throws: ProtocolError.invalidLength("surface_show.origin")) {
            let wire = try wrapDown(Skiff_SurfaceShow.with {
                $0.url = Skiff_Url.with { $0.raw = url.raw }
                $0.origin = ""
            })
            _ = try Down.decode(wire)
        }

        // Control char in origin on wire.
        #expect(throws: ProtocolError.invalidLength("surface_show.origin")) {
            let wire = try wrapDown(Skiff_SurfaceShow.with {
                $0.url = Skiff_Url.with { $0.raw = url.raw }
                $0.origin = "term\ninjected"
            })
            _ = try Down.decode(wire)
        }

        // >128 UTF-8 byte origin on wire.
        #expect(throws: ProtocolError.invalidLength("surface_show.origin")) {
            let wire = try wrapDown(Skiff_SurfaceShow.with {
                $0.url = Skiff_Url.with { $0.raw = url.raw }
                $0.origin = String(repeating: "x", count: SurfaceShow.maxOriginBytes + 1)
            })
            _ = try Down.decode(wire)
        }

        // Unknown field (field 99 varint 1) inside SurfaceShow -> unknownField.
        let baseShowBytes = try Skiff_SurfaceShow.with {
            $0.url = Skiff_Url.with { $0.raw = "http://localhost/" }
        }.serializedData()
        let showWithUnknown = baseShowBytes + Data([0x98, 0x06, 0x01])
        func wrapRawShowBytes(_ showBytes: Data) -> Data {
            var surfaceAction = Data([0x0A])
            encodeVarint(UInt64(showBytes.count), into: &surfaceAction)
            surfaceAction.append(showBytes)
            var openTarget = Data([0x12])
            encodeVarint(UInt64(surfaceAction.count), into: &openTarget)
            openTarget.append(surfaceAction)
            var down = Data([0x2A]) // Down.open_target = field 5, wire 2
            encodeVarint(UInt64(openTarget.count), into: &down)
            down.append(openTarget)
            return down
        }
        #expect(throws: ProtocolError.unknownField) {
            _ = try Down.decode(wrapRawShowBytes(showWithUnknown))
        }

        // Wire-type mismatch on SurfaceShow.target (field 2, wire 2 = 0x12) -> wireDecode.
        do {
            _ = try Down.decode(wrapRawShowBytes(baseShowBytes + Data([0x12, 0x01, 0x01])))
            Issue.record("expected wireDecode for SurfaceShow.target wire type mismatch")
        } catch {
            #expect(refusalRule(for: error) == .wireDecode)
        }

        // Wire-type mismatch on SurfaceShow.origin (field 3, wire 0 = 0x18) -> wireDecode.
        do {
            _ = try Down.decode(wrapRawShowBytes(baseShowBytes + Data([0x18, 0x01])))
            Issue.record("expected wireDecode for SurfaceShow.origin wire type mismatch")
        } catch {
            #expect(refusalRule(for: error) == .wireDecode)
        }
    }
}
