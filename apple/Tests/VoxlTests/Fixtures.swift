// The fixtures the tests read: apple/Fixtures, which voxl's own code writes (the Rust
// crate's tests write wire.jsonl and av1.jsonl, and apple/Fixtures/page.mjs writes
// page.jsonl from the page's own modules), and the page's sources under web/src.
import Foundation
import Testing

@testable import Voxl

/// The repository's root: this file is apple/Tests/VoxlTests/Fixtures.swift in it.
let repository = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    .deletingLastPathComponent()

/// A file of the repository, as text.
func source(_ path: String) throws -> String {
    try String(contentsOf: repository.appendingPathComponent(path), encoding: .utf8)
}

/// One line of a fixture: a JSON object, read by the names of its fields. A field that is
/// not there, or not what it is asked as, fails the test that asked.
struct Vector: CustomStringConvertible {
    let value: Any
    let description: String

    struct Missing: Error, CustomStringConvertible {
        let description: String
    }

    func `as`<T>(_: T.Type = T.self) throws -> T {
        guard let value = value as? T else {
            throw Missing(description: "\(description): not \(T.self)")
        }
        return value
    }

    /// The field `name`, which is there.
    subscript(name: String) -> Vector {
        get throws {
            guard let field = try self.as([String: Any].self)[name] else {
                throw Missing(description: "\(description): no \(name)")
            }
            return Vector(value: field, description: "\(description).\(name)")
        }
    }

    /// The field `name`, if it is there.
    func field(_ name: String) throws -> Vector? {
        try self.as([String: Any].self)[name].map {
            Vector(value: $0, description: "\(description).\(name)")
        }
    }

    /// What it is of several: a word, or an object of one member, whose name it is.
    func arm() throws -> (name: String, of: Vector) {
        if let word = value as? String { return (word, self) }
        let members = try self.as([String: Any].self)
        guard members.count == 1, let (name, value) = members.first else {
            throw Missing(description: "\(description): not one of several")
        }
        return (name, Vector(value: value, description: "\(description).\(name)"))
    }

    var string: String { get throws { try self.as() } }
    var bool: Bool {
        get throws {
            let number: NSNumber = try self.as()
            guard CFGetTypeID(number) == CFBooleanGetTypeID() else {
                throw Missing(description: "\(description): not a truth")
            }
            return number.boolValue
        }
    }
    var uint32: UInt32 { get throws { UInt32(exactly: try self.as(NSNumber.self).int64Value)! } }
    var uint16: UInt16 { get throws { UInt16(exactly: try self.as(NSNumber.self).int64Value)! } }
    var uint8: UInt8 { get throws { UInt8(exactly: try self.as(NSNumber.self).int64Value)! } }
    var int: Int { get throws { try self.as(NSNumber.self).intValue } }
    var double: Double { get throws { try self.as(NSNumber.self).doubleValue } }
    var bytes: [UInt8] { get throws { try unhex(try string) } }
    /// A float, which a vector says by its bits in hex.
    var float: Double {
        get throws { Double(bitPattern: try #require(UInt64(try string, radix: 16))) }
    }
    /// Text, which a vector says as its UTF-8 in hex: Foundation's reader of JSON drops a
    /// byte-order mark from a string, and a text is held to its bytes.
    var text: String { get throws { try #require(String(validating: try bytes, as: UTF8.self)) } }
    var list: [Vector] {
        get throws {
            try self.as([Any].self).enumerated().map {
                Vector(value: $1, description: "\(description)[\($0)]")
            }
        }
    }
}

/// The lines of the fixture `name`, each a vector.
func vectors(_ name: String) throws -> [Vector] {
    try source("apple/Fixtures/\(name)").split(separator: "\n").enumerated().map { at, line in
        Vector(
            value: try JSONSerialization.jsonObject(with: Data(line.utf8)),
            description: "\(name):\(at + 1)")
    }
}

/// The vectors of the fixture `name` whose kind is `kind`: at least one.
func vectors(_ name: String, kind: String) throws -> [Vector] {
    let ofKind = try vectors(name).filter { try $0["kind"].string == kind }
    try #require(!ofKind.isEmpty, "\(name) has no vector of kind \(kind)")
    return ofKind
}

func unhex(_ digits: String) throws -> [UInt8] {
    let digits = Array(digits.utf8)
    return try stride(from: 0, to: digits.count, by: 2).map { at in
        try #require(UInt8(String(decoding: digits[at..<at + 2], as: UTF8.self), radix: 16))
    }
}

/// Why a reader refuses bytes, as a vector says it.
func malformed(_ why: Vector) throws -> Malformed {
    let (name, of) = try why.arm()
    switch name {
    case "truncated": return .truncated
    case "trailing": return .trailing
    case "tag": return .tag(try of.uint8)
    case "track": return .track(try of.uint8)
    case "flags": return .flags(try of.uint8)
    case "noPicture": return .noPicture
    case "utf8": return .utf8
    case "long": return .long(try of.int)
    default: throw Vector.Missing(description: "\(why): no such refusal")
    }
}

/// The tests' one generator of cases: Marsaglia's xorshift64, shifts 13, 7 and 17, as
/// src/xorshift.rs has it. Each test seeds its own, so it draws the same cases every run.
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

    /// A number from 0 to `n` less one.
    mutating func below(_ n: Int) -> Int {
        Int(next() % UInt64(n))
    }

    /// A number from `low` to `high` less one.
    mutating func range(_ low: Int, _ high: Int) -> Int {
        low + below(high - low)
    }

    mutating func bytes(_ count: Int) -> [UInt8] {
        (0..<count).map { _ in UInt8(truncatingIfNeeded: next()) }
    }

    mutating func pick<T>(_ of: [T]) -> T {
        of[below(of.count)]
    }

    /// One time in `n`.
    mutating func once(in n: Int) -> Bool {
        below(n) == 0
    }
}
