import Foundation
#if (os(iOS) && !targetEnvironment(simulator)) || SKIFF_NATIVE
    import SkiffNative
#endif

// ---------------------------------------------------------------------------
// Canonical unsigned base-128 varint framing for byte streams.

/// Appends the canonical unsigned base-128 varint encoding of `value` to `out`.
public func encodeVarint(_ value: UInt64, into out: inout Data) {
    var v = value
    while v >= 0x80 {
        out.append(UInt8((v & 0x7F) | 0x80))
        v >>= 7
    }
    out.append(UInt8(v))
}

/// Appends `payload` prefixed by its canonical varint byte length to `out`.
public func writeFramedBytes(_ payload: Data, into out: inout Data) throws(ProtocolError) {
    if payload.count > maxMessage {
        throw .overMaxMessage(length: UInt64(payload.count))
    }
    encodeVarint(UInt64(payload.count), into: &out)
    out.append(payload)
}

/// Returns `payload` prefixed by its canonical varint byte length.
public func frameBytes(_ payload: Data) throws(ProtocolError) -> Data {
    var out = Data()
    out.reserveCapacity(payload.count + 5)
    try writeFramedBytes(payload, into: &out)
    return out
}

private enum VarintStep {
    case needMore
    case ready(value: UInt64, consumed: Int)
}

private let maxVarintBytes = 5

private func parseCanonicalVarint(_ bytes: UnsafeRawBufferPointer) -> Result<VarintStep, ProtocolError> {
    #if (os(iOS) && !targetEnvironment(simulator)) || SKIFF_NATIVE
    let count = min(maxVarintBytes, bytes.count)
    var prefix: UInt64 = 0
    for i in 0..<count {
        prefix |= UInt64(bytes[i]) << (8 * i)
    }
    let result = skiff_frame_length_v1(prefix, UInt32(count))
    if result == .max { return .failure(.overlongVarint) }
    if result == 0 { return .success(.needMore) }
    return .success(.ready(value: result >> 8, consumed: Int(result & 255)))
    #else
    var value: UInt64 = 0
    for i in 0..<bytes.count {
        let byte = bytes[i]
        if byte < 0x80 {
            // Multi-byte varint ending in 0x00 is non-canonical (overlong).
            if i > 0 && byte == 0 {
                return .failure(.overlongVarint)
            }
            value |= UInt64(byte) << (i * 7)
            return .success(.ready(value: value, consumed: i + 1))
        }
        if i + 1 >= maxVarintBytes {
            return .failure(.overlongVarint)
        }
        value |= UInt64(byte & 0x7F) << (i * 7)
    }
    return .success(.needMore)
    #endif
}

/// Decodes one canonical varint-framed payload from the front of `input`, returning
/// `(payload, remaining)`.
public func decodeFramedSlice(_ input: Data) throws(ProtocolError) -> (payload: Data, remaining: Data) {
    guard !input.isEmpty else {
        throw .truncated
    }
    let step = try input.withUnsafeBytes { raw in
        parseCanonicalVarint(raw)
    }.get()
    let length: UInt64
    let consumed: Int
    switch step {
    case .needMore:
        throw .truncated
    case .ready(let v, let c):
        length = v
        consumed = c
    }
    if length > UInt64(maxMessage) {
        throw .overMaxMessage(length: length)
    }
    let bodyLength = Int(length)
    guard input.count - consumed >= bodyLength else {
        throw .truncated
    }
    let bodyStart = input.index(input.startIndex, offsetBy: consumed)
    let bodyEnd = input.index(bodyStart, offsetBy: bodyLength)
    return (Data(input[bodyStart..<bodyEnd]), Data(input[bodyEnd..<input.endIndex]))
}

/// Decodes a single complete varint-framed payload covering all of `input`.
public func unframeExact(_ input: Data) throws(ProtocolError) -> Data {
    let (payload, remaining) = try decodeFramedSlice(input)
    guard remaining.isEmpty else {
        throw .wireDecode("trailing bytes after frame")
    }
    return payload
}

/// Streaming incremental varint-length-prefixed framer for byte streams.
///
/// Rejects overlong varints and lengths exceeding `maxMessage` as soon as the header
/// bytes arrive, without buffering or allocating based on untrusted length prefixes.
public struct Framer: Sendable {
    private var buffer: [UInt8] = []
    private var readOffset: Int = 0

    public init() {}

    /// Whether no unread bytes remain buffered.
    public var isEmpty: Bool {
        readOffset >= buffer.count
    }

    /// Appends newly arrived bytes from the stream.
    public mutating func push(_ bytes: some Sequence<UInt8>) {
        compactIfNeeded()
        buffer.append(contentsOf: bytes)
    }

    /// Returns the next whole frame payload if buffered, `nil` if more bytes are needed,
    /// or throws a `ProtocolError` if the stream violates framing rules.
    public mutating func nextFrame() throws(ProtocolError) -> Data? {
        guard readOffset < buffer.count else {
            compactIfNeeded()
            return nil
        }
        let step = try buffer[readOffset...].withUnsafeBytes { raw in
            parseCanonicalVarint(raw)
        }.get()
        let length: UInt64
        let consumed: Int
        switch step {
        case .needMore:
            return nil
        case .ready(let v, let c):
            length = v
            consumed = c
        }
        if length > UInt64(maxMessage) {
            throw .overMaxMessage(length: length)
        }
        let bodyStart = readOffset + consumed
        let availableBody = buffer.count - bodyStart
        guard availableBody >= Int(length) else {
            return nil
        }
        let bodyEnd = bodyStart + Int(length)
        let payload = Data(buffer[bodyStart..<bodyEnd])
        readOffset = bodyEnd
        compactIfNeeded()
        return payload
    }

    /// Call on stream EOF: succeeds iff no partial frame bytes remain buffered.
    public mutating func finish() throws(ProtocolError) {
        compactIfNeeded()
        guard buffer.isEmpty else {
            throw .truncated
        }
    }

    private mutating func compactIfNeeded() {
        if readOffset == 0 { return }
        if readOffset >= buffer.count {
            buffer.removeAll(keepingCapacity: true)
            readOffset = 0
        } else if readOffset >= 4096 && readOffset * 2 >= buffer.count {
            buffer.removeFirst(readOffset)
            readOffset = 0
        }
    }
}

// ---------------------------------------------------------------------------
// Default WireMessage framing helpers.

public extension WireMessage {
    func encodeFramed() throws(ProtocolError) -> Data {
        try frameBytes(encode())
    }

    static func decodeFramed(_ input: Data) throws(ProtocolError) -> (message: Self, remaining: Data) {
        let (payload, remaining) = try decodeFramedSlice(input)
        return (try decode(payload), remaining)
    }
}
