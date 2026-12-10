import Foundation
import Skiff
import SkiffWire

/// One recorded AV1 stream loaded from `apple/Fixtures/av1.binpb`.
struct Recording: Sendable {
    let width: UInt32
    let height: UInt32
    let codec: Codec
    let key: Data
    let delta: Data

    struct Unreadable: Error, CustomStringConvertible {
        let description: String
    }

    static func bundled() throws(Unreadable) -> [Recording] {
        guard let file = Bundle.main.url(forResource: "av1", withExtension: "binpb") else {
            throw Unreadable(description: "the app was built without its recording, av1.binpb")
        }
        let raw: Data
        do {
            raw = try Data(contentsOf: file)
        } catch {
            throw Unreadable(description: "the recording, av1.binpb, cannot be read: \(error)")
        }
        return try decodeAv1Clip(raw)
    }

    func frames() throws(Unreadable) -> [Frame] {
        do {
            return [
                try Frame(version: 1, coding: .key, pipeUs: 0, av1: key),
                try Frame(version: 2, coding: .delta, pipeUs: 0, av1: delta),
            ]
        } catch {
            throw Unreadable(description: "recording \(width) x \(height) invalid frame: \(error)")
        }
    }
}

/// Replays one recorded AV1 stream over in-memory `SkiffWire` streams.
actor RecordingPlayer {
    static let endedDetail = "the recording ended"

    private let control = Played()
    private let frames: [Frame]
    private var incoming = Framer()

    init(_ recording: Recording, frames: [Frame]) async {
        self.frames = frames
        let open = Open(
            capability: Daemon.capability(),
            codec: recording.codec,
            schema: .current)
        if let encoded = try? Down.open(open).encodeFramed() {
            await control.feed(encoded)
        }
    }

    nonisolated var transport: ReplayTransport {
        ReplayTransport(control: ReplayedStream(played: control) { await self.hear($0) }) {
            let lane = Played()
            return ReplayedStream(played: lane) { _ in await self.attached(lane) }
        }
    }

    private func attached(_ lane: Played) async {
        if let attached = try? Down.laneAttached.encodeFramed() {
            await control.feed(attached)
        }
        for frame in frames {
            if let encoded = try? frame.encodeFramed() {
                await lane.feed(encoded)
            }
        }
    }

    private func hear(_ data: Data) async {
        incoming.push(data)
        while let payload = try? incoming.nextFrame() {
            guard case .took(let took)? = try? Up.decode(payload),
                took.version == frames.last?.version
            else { continue }
            await control.close()
        }
    }
}

// MARK: Minimal protobuf wire decoder for `skiff.fixtures.Av1Clip`

private struct WireCursor {
    let bytes: [UInt8]
    var offset = 0

    var isAtEnd: Bool { offset >= bytes.count }

    mutating func readVarint() throws(Recording.Unreadable) -> UInt64 {
        var result: UInt64 = 0
        var shift: UInt64 = 0
        while offset < bytes.count {
            let b = bytes[offset]
            offset += 1
            result |= UInt64(b & 0x7F) << shift
            if b < 0x80 { return result }
            shift += 7
            if shift >= 64 {
                throw Recording.Unreadable(description: "overflowed varint in av1.binpb")
            }
        }
        throw Recording.Unreadable(description: "truncated varint in av1.binpb")
    }

    mutating func readBytes() throws(Recording.Unreadable) -> [UInt8] {
        let len = Int(try readVarint())
        guard len >= 0, offset + len <= bytes.count else {
            throw Recording.Unreadable(description: "truncated length-delimited field in av1.binpb")
        }
        let slice = Array(bytes[offset..<(offset + len)])
        offset += len
        return slice
    }

    mutating func skip(wireType: UInt64) throws(Recording.Unreadable) {
        switch wireType {
        case 0: _ = try readVarint()
        case 1:
            guard offset + 8 <= bytes.count else {
                throw Recording.Unreadable(description: "truncated 64-bit field")
            }
            offset += 8
        case 2: _ = try readBytes()
        case 5:
            guard offset + 4 <= bytes.count else {
                throw Recording.Unreadable(description: "truncated 32-bit field")
            }
            offset += 4
        default:
            throw Recording.Unreadable(description: "unsupported wire type \(wireType)")
        }
    }
}

private func decodeAv1Clip(_ data: Data) throws(Recording.Unreadable) -> [Recording] {
    var cursor = WireCursor(bytes: Array(data))
    var streams: [Recording] = []
    while !cursor.isAtEnd {
        let tag = try cursor.readVarint()
        let field = tag >> 3
        let wireType = tag & 7
        if field == 1 && wireType == 2 {
            let streamBytes = try cursor.readBytes()
            streams.append(try decodeAv1Stream(streamBytes))
        } else {
            try cursor.skip(wireType: wireType)
        }
    }
    guard !streams.isEmpty else {
        throw Recording.Unreadable(description: "av1.binpb contained no streams")
    }
    return streams
}

private func decodeAv1Stream(_ bytes: [UInt8]) throws(Recording.Unreadable) -> Recording {
    var cursor = WireCursor(bytes: bytes)
    var width: UInt32?
    var height: UInt32?
    var codecStr: String?
    var key: Data?
    var delta: Data?

    while !cursor.isAtEnd {
        let tag = try cursor.readVarint()
        let field = tag >> 3
        let wireType = tag & 7
        switch (field, wireType) {
        case (1, 0): width = UInt32(truncatingIfNeeded: try cursor.readVarint())
        case (2, 0): height = UInt32(truncatingIfNeeded: try cursor.readVarint())
        case (3, 2): codecStr = String(decoding: try cursor.readBytes(), as: UTF8.self)
        case (7, 2): key = Data(try cursor.readBytes())
        case (8, 2): delta = Data(try cursor.readBytes())
        default: try cursor.skip(wireType: wireType)
        }
    }

    guard let width, let height, let codecStr, let key, let delta else {
        throw Recording.Unreadable(description: "incomplete Av1Stream entry in av1.binpb")
    }
    let codec: Codec
    do {
        codec = try Codec(codecStr)
    } catch {
        throw Recording.Unreadable(description: "invalid codec \(codecStr): \(error)")
    }
    return Recording(width: width, height: height, codec: codec, key: key, delta: delta)
}
