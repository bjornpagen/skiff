import Foundation
import Testing

@testable import Skiff
@testable import SkiffWire

let fixturesDirectory = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()  // SkiffTests
    .deletingLastPathComponent()  // Tests
    .deletingLastPathComponent()  // apple
    .appendingPathComponent("Fixtures", isDirectory: true)

func loadFixture(_ name: String) throws -> Data {
    try Data(contentsOf: fixturesDirectory.appendingPathComponent(name))
}

/// Deterministic xorshift64 PRNG for seeded property tests.
struct Xorshift {
    private var state: UInt64

    init(_ seed: UInt64) {
        state = seed
    }

    mutating func next() -> UInt64 {
        state ^= state << 13
        state ^= state >> 7
        state ^= state << 17
        return state
    }

    mutating func below(_ n: Int) -> Int {
        Int(next() % UInt64(n))
    }

    mutating func range(_ low: Int, _ high: Int) -> Int {
        low + below(high - low)
    }

    mutating func bytes(_ count: Int) -> [UInt8] {
        (0..<count).map { _ in UInt8(truncatingIfNeeded: next()) }
    }

    mutating func data(_ count: Int) -> Data {
        Data(bytes(count))
    }

    mutating func pick<T>(_ of: [T]) -> T {
        of[below(of.count)]
    }

    mutating func once(in n: Int) -> Bool {
        below(n) == 0
    }

    mutating func double(_ low: Double, _ high: Double) -> Double {
        low + (high - low) * Double(next() >> 11) / Double(1 << 53)
    }
}

/// Deterministic protobuf binary encoder for `skiff.fixtures.SessionTraces` (`proto/fixtures.proto`).
///
/// Reuses `SkiffWire`'s canonical encoders for every embedded `skiff.*` wire message so
/// `apple/Fixtures/sessions.binpb` is guaranteed byte-exact and has zero unknown fields.
enum SessionTracesEncoder {
    struct Trace {
        let name: String
        let initialWatch: Bool
        let initialAudio: Bool
        let steps: [(event: Event, actions: [Action])]
    }

    static func encode(_ traces: [Trace]) -> Data {
        var out = Data()
        for trace in traces {
            appendBytesField(1, encodeTrace(trace), into: &out)
        }
        return out
    }

    private static func encodeTrace(_ trace: Trace) -> Data {
        var out = Data()
        appendStringField(1, trace.name, into: &out)
        appendVarintField(2, trace.initialWatch ? 1 : 0, into: &out)
        appendVarintField(3, trace.initialAudio ? 1 : 0, into: &out)
        for step in trace.steps {
            appendBytesField(4, encodeStep(event: step.event, actions: step.actions), into: &out)
        }
        return out
    }

    private static func encodeStep(event: Event, actions: [Action]) -> Data {
        var out = Data()
        appendBytesField(1, encodeEvent(event), into: &out)
        for action in actions {
            if case .opened = action { continue }
            appendBytesField(2, encodeAction(action), into: &out)
        }
        return out
    }

    private static func encodeEvent(_ event: Event) -> Data {
        var out = Data()
        switch event {
        case .down(let down):
            appendBytesField(1, down.encode(), into: &out)
        case .controlEnded(let detail):
            appendStringField(2, detail, into: &out)
        case .laneConnected:
            appendBytesField(3, Data(), into: &out)
        case .laneRefused(let detail):
            appendStringField(4, detail, into: &out)
        case .laneUnattached(let detail):
            appendStringField(5, detail, into: &out)
        case .frame(let frame):
            appendBytesField(6, frame.encode(), into: &out)
        case .laneEnded(let detail):
            appendStringField(7, detail, into: &out)
        case .decoded(let version):
            appendVarintField(8, UInt64(version), into: &out)
        case .decoderLost(let version):
            appendVarintField(9, UInt64(version), into: &out)
        case .decoderFailed(let detail):
            appendStringField(10, detail, into: &out)
        case .say(let up):
            appendBytesField(11, up.encode(), into: &out)
        case .wantsVideo(let on):
            appendVarintField(12, on ? 1 : 0, into: &out)
        case .wantsAudio(let on):
            appendVarintField(13, on ? 1 : 0, into: &out)
        case .close:
            appendBytesField(14, Data(), into: &out)
        }
        return out
    }

    private static func encodeAction(_ action: Action) -> Data {
        var out = Data()
        switch action {
        case .opened:
            return out
        case .connectLane:
            appendBytesField(1, Data(), into: &out)
        case .attachLane(let opening):
            appendBytesField(2, opening.encode(), into: &out)
        case .send(let up):
            appendBytesField(3, up.encode(), into: &out)
        case .decode(let frame):
            appendBytesField(4, frame.encode(), into: &out)
        case .play(let packet):
            appendBytesField(5, unwrapOneofSubmessage(Down.audio(packet).encode()), into: &out)
        case .audioStatus(let status):
            appendBytesField(6, unwrapOneofSubmessage(Down.audioStatus(status).encode()), into: &out)
        case .micStatus(let status):
            appendBytesField(7, unwrapOneofSubmessage(Down.micStatus(status).encode()), into: &out)
        case .cursor(let cursor):
            appendBytesField(8, unwrapOneofSubmessage(Down.cursor(cursor).encode()), into: &out)
        case .selection(let selection):
            appendBytesField(9, unwrapOneofSubmessage(Down.selection(selection).encode()), into: &out)
        case .openTarget(let target):
            appendBytesField(10, unwrapOneofSubmessage(Down.openTarget(target).encode()), into: &out)
        case .end(let end):
            appendStringField(11, end.code, into: &out)
        }
        return out
    }

    /// Strips the outer field tag varint + length varint from a single-field oneof wrapper
    /// (`Down.cursor(x).encode()`, etc.) to recover the canonical submessage bytes verbatim.
    private static func unwrapOneofSubmessage(_ wrapped: Data) -> Data {
        let bytes = Array(wrapped)
        var i = 0
        // Skip outer field tag varint.
        while i < bytes.count && bytes[i] >= 0x80 { i += 1 }
        i += 1
        // Read length varint.
        var length = 0
        var shift = 0
        while i < bytes.count {
            let b = bytes[i]
            i += 1
            length |= Int(b & 0x7F) << shift
            if b < 0x80 { break }
            shift += 7
        }
        return Data(bytes[i..<(i + length)])
    }

    private static func appendVarintField(_ field: UInt64, _ value: UInt64, into out: inout Data) {
        encodeVarint((field << 3) | 0, into: &out)
        encodeVarint(value, into: &out)
    }

    private static func appendBytesField(_ field: UInt64, _ payload: Data, into out: inout Data) {
        encodeVarint((field << 3) | 2, into: &out)
        encodeVarint(UInt64(payload.count), into: &out)
        out.append(payload)
    }

    private static func appendStringField(_ field: UInt64, _ value: String, into out: inout Data) {
        appendBytesField(field, Data(value.utf8), into: &out)
    }
}
