/// The capability that lets a lane attach to a session: 32 random bytes the daemon mints
/// for each control connection and forgets when it closes (`Capability` in src/wire.rs).
///
/// The viewer holds the one copy the control stream brought, and presents it as each
/// lane's first bytes. It is one object, never copied as a value; it says nothing of its
/// bytes when described, and zeroes them when the last reference goes. What a lane's
/// first bytes are written from (`LaneOpening.encoded`) is a copy, the stream's to drop.
public final class Capability: @unchecked Sendable {
    /// A capability's bytes: 256 bits.
    public static let length = 32

    /// Its bytes, written once here and zeroed when the capability goes.
    private let storage: UnsafeMutablePointer<UInt8>

    /// The capability a stream brought as these bytes: exactly 32 of them.
    public init(bytes: some Sequence<UInt8>) throws(Malformed) {
        var reader = Reader(bytes)
        let taken = try reader.take(Capability.length)
        try reader.end()
        storage = .allocate(capacity: Capability.length)
        storage.initialize(from: Array(taken), count: Capability.length)
    }

    deinit {
        // Through a raw pointer, byte by byte: the zeroing is of memory still allocated.
        let raw = UnsafeMutableRawPointer(storage)
        for offset in 0..<Capability.length {
            raw.storeBytes(of: 0, toByteOffset: offset, as: UInt8.self)
        }
        storage.deallocate()
    }

    /// Its bytes, as a lane's first bytes carry them.
    public var bytes: [UInt8] {
        Array(UnsafeBufferPointer(start: storage, count: Capability.length))
    }
}

extension Capability: Equatable {
    /// Whether two capabilities' bytes are the same, looking at every byte whatever they
    /// hold.
    public static func == (a: Capability, b: Capability) -> Bool {
        var difference: UInt8 = 0
        for offset in 0..<Capability.length {
            difference |= a.storage[offset] ^ b.storage[offset]
        }
        return difference == 0
    }
}

extension Capability: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "Capability" }
    public var debugDescription: String { "Capability" }
    public var customMirror: Mirror { Mirror(self, children: []) }
}
