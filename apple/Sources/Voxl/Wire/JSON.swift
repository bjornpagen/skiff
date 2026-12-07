// The JSON a text message for the page is: read as the relay reads it (serde_json, which
// refuses what RFC 8259 does not allow, a number no f64 holds, an escape that is half a
// surrogate pair, and nesting deeper than it recurses), since what the relay refuses never
// reaches a page.

/// A JSON value. An object keeps its members as they came, in order, a name twice if it
/// came twice: which of the two a reader takes is the reader's rule.
enum JSON: Equatable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSON])
    case object([Member])

    struct Member: Equatable {
        var name: String
        var value: JSON
    }

    /// Text that is not JSON.
    struct Invalid: Error, Equatable {}

    /// The value `text` is, whole.
    init(parsing text: String) throws(Invalid) {
        var parser = Parser(bytes: Array(text.utf8))
        parser.skipSpace()
        self = try parser.value()
        parser.skipSpace()
        guard parser.at == parser.bytes.endIndex else { throw Invalid() }
    }

    /// An object's members named `name`, in order.
    func members(named name: String) -> [JSON] {
        switch self {
        case .object(let members): members.filter { $0.name == name }.map(\.value)
        case .null, .bool, .number, .string, .array: []
        }
    }
}

private struct Parser {
    let bytes: [UInt8]
    var at = 0
    /// How much deeper a value may nest: serde_json's own bound (`remaining_depth: 128`,
    /// refused when it reaches 0), which is the relay's.
    var depth = 128

    init(bytes: [UInt8]) {
        self.bytes = bytes
    }

    var peek: UInt8? {
        at < bytes.endIndex ? bytes[at] : nil
    }

    mutating func skipSpace() {
        while let byte = peek, byte == 0x20 || byte == 0x09 || byte == 0x0a || byte == 0x0d {
            at += 1
        }
    }

    /// Takes `literal`, which must come next.
    mutating func expect(_ literal: String) throws(JSON.Invalid) {
        for byte in literal.utf8 {
            guard peek == byte else { throw JSON.Invalid() }
            at += 1
        }
    }

    mutating func value() throws(JSON.Invalid) -> JSON {
        switch peek {
        case UInt8(ascii: "n"):
            try expect("null")
            return .null
        case UInt8(ascii: "t"):
            try expect("true")
            return .bool(true)
        case UInt8(ascii: "f"):
            try expect("false")
            return .bool(false)
        case UInt8(ascii: "\""):
            return .string(try string())
        case UInt8(ascii: "["):
            try deeper()
            defer { depth += 1 }
            return try array()
        case UInt8(ascii: "{"):
            try deeper()
            defer { depth += 1 }
            return try object()
        case UInt8(ascii: "-"), .some(UInt8(ascii: "0")...UInt8(ascii: "9")):
            return .number(try number())
        default:
            throw JSON.Invalid()
        }
    }

    /// A value nests one level deeper, if it may.
    mutating func deeper() throws(JSON.Invalid) {
        depth -= 1
        guard depth > 0 else { throw JSON.Invalid() }
    }

    mutating func array() throws(JSON.Invalid) -> JSON {
        try expect("[")
        var elements: [JSON] = []
        skipSpace()
        if peek == UInt8(ascii: "]") {
            at += 1
            return .array(elements)
        }
        while true {
            skipSpace()
            elements.append(try value())
            skipSpace()
            switch peek {
            case UInt8(ascii: ","): at += 1
            case UInt8(ascii: "]"):
                at += 1
                return .array(elements)
            default: throw JSON.Invalid()
            }
        }
    }

    mutating func object() throws(JSON.Invalid) -> JSON {
        try expect("{")
        var members: [JSON.Member] = []
        skipSpace()
        if peek == UInt8(ascii: "}") {
            at += 1
            return .object(members)
        }
        while true {
            skipSpace()
            let name = try string()
            skipSpace()
            try expect(":")
            skipSpace()
            members.append(JSON.Member(name: name, value: try value()))
            skipSpace()
            switch peek {
            case UInt8(ascii: ","): at += 1
            case UInt8(ascii: "}"):
                at += 1
                return .object(members)
            default: throw JSON.Invalid()
            }
        }
    }

    /// `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`, as a number an f64 holds.
    mutating func number() throws(JSON.Invalid) -> Double {
        let start = at
        if peek == UInt8(ascii: "-") { at += 1 }
        switch peek {
        case UInt8(ascii: "0"): at += 1
        case .some(UInt8(ascii: "1")...UInt8(ascii: "9")): digits()
        default: throw JSON.Invalid()
        }
        if peek == UInt8(ascii: ".") {
            at += 1
            guard digits() > 0 else { throw JSON.Invalid() }
        }
        if peek == UInt8(ascii: "e") || peek == UInt8(ascii: "E") {
            at += 1
            if peek == UInt8(ascii: "+") || peek == UInt8(ascii: "-") { at += 1 }
            guard digits() > 0 else { throw JSON.Invalid() }
        }
        guard let number = Double(String(decoding: bytes[start..<at], as: UTF8.self)), number.isFinite
        else { throw JSON.Invalid() }
        return number
    }

    /// Takes the digits that come next: how many there were.
    @discardableResult
    mutating func digits() -> Int {
        let start = at
        while let byte = peek, (UInt8(ascii: "0")...UInt8(ascii: "9")).contains(byte) {
            at += 1
        }
        return at - start
    }

    mutating func string() throws(JSON.Invalid) -> String {
        try expect("\"")
        var units: [UInt8] = []
        while true {
            guard let byte = peek else { throw JSON.Invalid() }
            at += 1
            switch byte {
            case UInt8(ascii: "\""):
                // The text was UTF-8 and every escape adds whole scalars, so this is too.
                return String(decoding: units, as: UTF8.self)
            case UInt8(ascii: "\\"):
                units.append(contentsOf: try escape())
            case 0..<0x20:
                throw JSON.Invalid()
            default:
                units.append(byte)
            }
        }
    }

    /// What follows a backslash, as UTF-8.
    mutating func escape() throws(JSON.Invalid) -> [UInt8] {
        guard let byte = peek else { throw JSON.Invalid() }
        at += 1
        switch byte {
        case UInt8(ascii: "\""), UInt8(ascii: "\\"), UInt8(ascii: "/"): return [byte]
        case UInt8(ascii: "b"): return [0x08]
        case UInt8(ascii: "f"): return [0x0c]
        case UInt8(ascii: "n"): return [0x0a]
        case UInt8(ascii: "r"): return [0x0d]
        case UInt8(ascii: "t"): return [0x09]
        case UInt8(ascii: "u"):
            let first = try hex4()
            let scalar: Unicode.Scalar?
            switch first {
            case 0xd800...0xdbff:
                // The first of a pair: the second must follow, escaped as it is.
                try expect("\\u")
                let second = try hex4()
                guard (0xdc00...0xdfff).contains(second) else { throw JSON.Invalid() }
                scalar = Unicode.Scalar(0x10000 + (first - 0xd800) << 10 + (second - 0xdc00))
            default:
                // The second of a pair with no first is no scalar.
                scalar = Unicode.Scalar(first)
            }
            guard let scalar else { throw JSON.Invalid() }
            return Array(String(scalar).utf8)
        default:
            throw JSON.Invalid()
        }
    }

    mutating func hex4() throws(JSON.Invalid) -> UInt32 {
        var value: UInt32 = 0
        for _ in 0..<4 {
            guard let byte = peek, let digit = Character(Unicode.Scalar(byte)).hexDigitValue
            else { throw JSON.Invalid() }
            at += 1
            value = value << 4 | UInt32(digit)
        }
        return value
    }
}
