import Foundation

/// Common wire encoding/decoding interface for all 8 top-level `proto/skiff.proto` messages.
public protocol WireMessage: Equatable, Sendable {
    /// Encodes this message to raw protobuf bytes.
    func encode() -> Data

    /// Encodes this message prefixed by its canonical varint length.
    func encodeFramed() throws(ProtocolError) -> Data

    /// Decodes and validates a raw protobuf payload strictly.
    static func decode(_ data: Data) throws(ProtocolError) -> Self

    /// Decodes one varint-framed message from the front of `input`, returning `(message, remaining)`.
    static func decodeFramed(_ input: Data) throws(ProtocolError) -> (message: Self, remaining: Data)
}

// ---------------------------------------------------------------------------
// Local control socket: Opening & Answer.

public enum Opening: Equatable, Hashable, Sendable {
    case join
    case stats
    case screenshot
    case open(Link)
}

public enum Told: Equatable, Hashable, Sendable, CaseIterable {
    case viewer
    case nobody
}

public enum Answer: Equatable, Hashable, Sendable {
    case statsJson(StatsJson)
    case png(Png)
    case told(Told)
    case failed(Failure)
}

// ---------------------------------------------------------------------------
// Control stream: Down (daemon -> viewer) and shared types.

public enum Down: Equatable, Sendable {
    case open(Open)
    case laneAttached
    case cursor(Cursor)
    case selection(Selection)
    case link(Link)
    case ended(Ended)
    case audio(AudioPacket)
    case audioStatus(AudioStatus)
    case micStatus(AudioStatus)
}

public struct Open: Equatable, Sendable {
    public let capability: Capability
    public let codec: Codec
    public let schema: SchemaDigest

    public init(capability: Capability, codec: Codec, schema: SchemaDigest) {
        self.capability = capability
        self.codec = codec
        self.schema = schema
    }
}

public enum Cursor: Equatable, Hashable, Sendable {
    case hidden
    case image(CursorImage)
}

/// Premultiplied BGRA8 cursor image (`1...512` each side) with in-bounds hot spot.
public struct CursorImage: Equatable, Hashable, Sendable {
    public static let minSide: UInt32 = 1
    public static let maxSide: UInt32 = 512

    public let width: UInt32
    public let height: UInt32
    public let hotX: UInt32
    public let hotY: UInt32
    public let bgra: Data

    public init(
        width: UInt32,
        height: UInt32,
        hotX: UInt32,
        hotY: UInt32,
        bgra: Data
    ) throws(ProtocolError) {
        guard (Self.minSide...Self.maxSide).contains(width) else {
            throw .outOfRange("cursor_image.width")
        }
        guard (Self.minSide...Self.maxSide).contains(height) else {
            throw .outOfRange("cursor_image.height")
        }
        let expectedLength = Int(width) * Int(height) * 4
        guard bgra.count == expectedLength else {
            throw .cursorPixels
        }
        guard hotX < width && hotY < height else {
            throw .cursorHot
        }
        self.width = width
        self.height = height
        self.hotX = hotX
        self.hotY = hotY
        self.bgra = bgra
    }
}

/// Payload carried by a `Representation`: UTF-8 text for `text/*`, raw bytes otherwise.
public enum RepresentationPayload: Equatable, Hashable, Sendable {
    case text(String)
    case bytes(Data)
}

/// One MIME-typed clipboard representation with `mime.isText == (payload is .text)`.
public struct Representation: Equatable, Hashable, Sendable {
    public static let maxBytes: Int = maxSelectionBytes

    public let mime: MimeType
    public let payload: RepresentationPayload

    public var byteLength: Int {
        switch payload {
        case .text(let s): return s.utf8.count
        case .bytes(let d): return d.count
        }
    }

    public init(mime: MimeType, payload: RepresentationPayload) throws(ProtocolError) {
        switch payload {
        case .text(let s):
            if s.isEmpty || s.utf8.count > Self.maxBytes {
                throw .invalidLength("representation.text")
            }
            if !mime.isText {
                throw .representationText
            }
        case .bytes(let d):
            if d.isEmpty || d.count > Self.maxBytes {
                throw .invalidLength("representation.data")
            }
            if mime.isText {
                throw .representationText
            }
        }
        self.mime = mime
        self.payload = payload
    }

    public static func text(mime: MimeType, _ text: String) throws(ProtocolError) -> Representation {
        try Representation(mime: mime, payload: .text(text))
    }

    public static func bytes(mime: MimeType, _ data: Data) throws(ProtocolError) -> Representation {
        try Representation(mime: mime, payload: .bytes(data))
    }
}

/// Clipboard selection (`1...32` unique MIME representations, total payload `<= 16 MiB`).
public struct Selection: Equatable, Hashable, Sendable {
    public static let minItems = 1
    public static let maxItems = 32

    public let representations: [Representation]

    public var totalBytes: Int {
        representations.reduce(0) { $0 + $1.byteLength }
    }

    public init(representations: [Representation]) throws(ProtocolError) {
        guard (Self.minItems...Self.maxItems).contains(representations.count) else {
            throw .invalidLength("selection.representations")
        }
        var seen = Set<MimeType>(minimumCapacity: representations.count)
        var total = 0
        for rep in representations {
            guard seen.insert(rep.mime).inserted else {
                throw .selectionUnique
            }
            let (next, overflow) = total.addingReportingOverflow(rep.byteLength)
            total = overflow ? Int.max : next
            if total > maxSelectionBytes {
                throw .selectionTooLarge(total: total)
            }
        }
        self.representations = representations
    }
}

public enum Ended: Equatable, Hashable, Sendable {
    case displaced
    case refused(Failure)
}

// ---------------------------------------------------------------------------
// First-class Opus 48 kHz audio.

/// One 48 kHz Opus audio packet (`1...4096` bytes).
public struct AudioPacket: Equatable, Hashable, Sendable {
    public static let maxOpusBytes = 4096

    public let ptsUs: UInt64
    public let samples: AudioSamples
    public let channels: AudioChannels
    public let opus: Data

    public init(
        ptsUs: UInt64,
        samples: AudioSamples,
        channels: AudioChannels,
        opus: Data
    ) throws(ProtocolError) {
        if opus.isEmpty || opus.count > Self.maxOpusBytes {
            throw .invalidLength("audio_packet.opus")
        }
        self.ptsUs = ptsUs
        self.samples = samples
        self.channels = channels
        self.opus = opus
    }
}

public enum AudioWish: Equatable, Hashable, Sendable, CaseIterable {
    case off
    case on
}

public enum MicWish: Equatable, Hashable, Sendable, CaseIterable {
    case off
    case on
}

public enum AudioStatus: Equatable, Hashable, Sendable {
    case off
    case active
    case unavailable(Failure)
}

// ---------------------------------------------------------------------------
// Control stream: Up (viewer -> daemon).

public enum Up: Equatable, Hashable, Sendable {
    case pointer(PointerFrame)
    case keyboardEnter(KeyboardEnter)
    case key(Key)
    case leave
    case textCommit(TextCommit)
    case textDelete(TextDelete)
    case selection(Selection)
    case display(DisplayWish)
    case watch(Watch)
    case unwatch
    case took(Took)
    case audio(AudioWish)
    case mic(MicWish)
    case micPacket(AudioPacket)
    case tablet(TabletFrame)
}

/// Barrel button transition carried in `TabletMotion`.
public struct TabletButtonChange: Equatable, Hashable, Sendable {
    public let button: TabletButton
    public let state: ButtonState

    public init(button: TabletButton, state: ButtonState) {
        self.button = button
        self.state = state
    }
}

/// One high-rate (up to 240 Hz) stylus telemetry sample, batched inside `TabletMotion`.
public struct TabletSample: Equatable, Hashable, Sendable {
    public static let maxPressure: UInt16 = 65_535
    public static let maxDistance: UInt16 = 65_535
    public static let minTilt256: Int32 = -23_040
    public static let maxTilt256: Int32 = 23_040
    public static let maxRotation256: UInt32 = 92_159
    public static let maxDtUs: UInt32 = 100_000

    public let at: Point
    public let pressure: UInt16
    public let distance: UInt16
    public let tiltX256: Int32
    public let tiltY256: Int32
    public let rotation256: UInt32
    public let dtUs: UInt32

    public init(
        at: Point,
        pressure: UInt16 = 0,
        distance: UInt16 = 0,
        tiltX256: Int32 = 0,
        tiltY256: Int32 = 0,
        rotation256: UInt32 = 0,
        dtUs: UInt32 = 0
    ) throws(ProtocolError) {
        guard (Self.minTilt256...Self.maxTilt256).contains(tiltX256) else {
            throw .outOfRange("tablet_sample.tilt_x_256")
        }
        guard (Self.minTilt256...Self.maxTilt256).contains(tiltY256) else {
            throw .outOfRange("tablet_sample.tilt_y_256")
        }
        guard rotation256 <= Self.maxRotation256 else {
            throw .outOfRange("tablet_sample.rotation_256")
        }
        guard dtUs <= Self.maxDtUs else {
            throw .outOfRange("tablet_sample.dt_us")
        }
        self.at = at
        self.pressure = pressure
        self.distance = distance
        self.tiltX256 = tiltX256
        self.tiltY256 = tiltY256
        self.rotation256 = rotation256
        self.dtUs = dtUs
    }
}

/// Stylus entered digitizer proximity with its initial hover or contact pose.
public struct TabletProximityIn: Equatable, Hashable, Sendable {
    public let tool: TabletTool
    public let pose: TabletSample

    public init(tool: TabletTool, pose: TabletSample) {
        self.tool = tool
        self.pose = pose
    }
}

/// Motion, tip contact change, and/or barrel button changes while in proximity.
public struct TabletMotion: Equatable, Hashable, Sendable {
    public static let maxSamples = 64
    public static let maxButtons = 3

    public let samples: [TabletSample]
    public let tip: TabletTip?
    public let buttons: [TabletButtonChange]

    public init(
        samples: [TabletSample] = [],
        tip: TabletTip? = nil,
        buttons: [TabletButtonChange] = []
    ) throws(ProtocolError) {
        guard samples.count <= Self.maxSamples else {
            throw .invalidLength("tablet_motion.samples")
        }
        guard buttons.count <= Self.maxButtons else {
            throw .invalidLength("tablet_motion.buttons")
        }
        guard !samples.isEmpty || tip != nil || !buttons.isEmpty else {
            throw .tabletMotionEmpty
        }
        var seen = Set<TabletButton>(minimumCapacity: buttons.count)
        for change in buttons {
            guard seen.insert(change.button).inserted else {
                throw .tabletButtonsUnique
            }
        }
        self.samples = samples
        self.tip = tip
        self.buttons = buttons
    }
}

/// Stylus / graphics tablet frame (`Up.tablet`).
public enum TabletFrame: Equatable, Hashable, Sendable {
    case proximityIn(TabletProximityIn)
    case motion(TabletMotion)
    case proximityOut
}

/// Position in 1/256ths of a picture pixel (`0...16_777_216`).
public struct Point: Equatable, Hashable, Sendable {
    public static let max: UInt32 = 16_777_216

    public let x: UInt32
    public let y: UInt32

    public init(x: UInt32, y: UInt32) throws(ProtocolError) {
        guard x <= Self.max else { throw .outOfRange("point.x") }
        guard y <= Self.max else { throw .outOfRange("point.y") }
        self.x = x
        self.y = y
    }
}

public enum Button: Equatable, Hashable, Sendable, CaseIterable {
    case primary
    case secondary
    case tertiary
    case back
    case forward
}

public enum ButtonState: Equatable, Hashable, Sendable, CaseIterable {
    case released
    case pressed
}

public struct ButtonChange: Equatable, Hashable, Sendable {
    public let button: Button
    public let state: ButtonState

    public init(button: Button, state: ButtonState) {
        self.button = button
        self.state = state
    }
}

public enum ScrollPhase: Equatable, Hashable, Sendable, CaseIterable {
    case began
    case changed
    case ended
    case cancelled
}

/// Continuous pixel-surface scroll (`-16_777_216...16_777_216`; zero delta allowed only on
/// `ended` / `cancelled`).
public struct ContinuousScroll: Equatable, Hashable, Sendable {
    public static let min: Int32 = -16_777_216
    public static let max: Int32 = 16_777_216

    public let dx: Int32
    public let dy: Int32
    public let phase: ScrollPhase?

    public init(dx: Int32, dy: Int32, phase: ScrollPhase? = nil) throws(ProtocolError) {
        guard (Self.min...Self.max).contains(dx) else {
            throw .outOfRange("continuous_scroll.dx")
        }
        guard (Self.min...Self.max).contains(dy) else {
            throw .outOfRange("continuous_scroll.dy")
        }
        let isTerminal = phase == .ended || phase == .cancelled
        if dx == 0 && dy == 0 && !isTerminal {
            throw .continuousScrollEmpty
        }
        self.dx = dx
        self.dy = dy
        self.phase = phase
    }
}

/// Discrete mouse-wheel scroll in 1/120th detent units (`-120_000...120_000`, non-zero).
public struct DiscreteScroll: Equatable, Hashable, Sendable {
    public static let min: Int32 = -120_000
    public static let max: Int32 = 120_000

    public let dx120: Int32
    public let dy120: Int32

    public init(dx120: Int32, dy120: Int32) throws(ProtocolError) {
        guard (Self.min...Self.max).contains(dx120) else {
            throw .outOfRange("discrete_scroll.dx_120")
        }
        guard (Self.min...Self.max).contains(dy120) else {
            throw .outOfRange("discrete_scroll.dy_120")
        }
        if dx120 == 0 && dy120 == 0 {
            throw .discreteScrollEmpty
        }
        self.dx120 = dx120
        self.dy120 = dy120
    }
}

public enum Scroll: Equatable, Hashable, Sendable {
    case continuous(ContinuousScroll)
    case discrete(DiscreteScroll)
}

/// Atomic pointer frame: carries at least one of motion, unique button changes (`<= 5`), or scroll.
public struct PointerFrame: Equatable, Hashable, Sendable {
    public static let maxButtons = 5

    public let at: Point?
    public let buttons: [ButtonChange]
    public let scroll: Scroll?

    public init(
        at: Point? = nil,
        buttons: [ButtonChange] = [],
        scroll: Scroll? = nil
    ) throws(ProtocolError) {
        guard buttons.count <= Self.maxButtons else {
            throw .invalidLength("pointer_frame.buttons")
        }
        guard at != nil || !buttons.isEmpty || scroll != nil else {
            throw .pointerEmpty
        }
        var seen = Set<Button>(minimumCapacity: buttons.count)
        for change in buttons {
            guard seen.insert(change.button).inserted else {
                throw .pointerButtonsUnique
            }
        }
        self.at = at
        self.buttons = buttons
        self.scroll = scroll
    }
}

public enum Lock: Equatable, Hashable, Sendable, CaseIterable {
    case caps
    case num
}

/// Keyboard focus arrival: unique pressed keys (`<= 16`) and unique active locks.
public struct KeyboardEnter: Equatable, Hashable, Sendable {
    public static let maxPressed = 16

    public let pressed: [KeyUsage]
    public let locked: [Lock]

    public init(pressed: [KeyUsage] = [], locked: [Lock] = []) throws(ProtocolError) {
        guard pressed.count <= Self.maxPressed else {
            throw .invalidLength("keyboard_enter.pressed")
        }
        var seenKeys = Set<KeyUsage>(minimumCapacity: pressed.count)
        for key in pressed {
            guard seenKeys.insert(key).inserted else {
                throw .duplicateItem("keyboard_enter.pressed")
            }
        }
        var seenLocks = Set<Lock>(minimumCapacity: locked.count)
        for lock in locked {
            guard seenLocks.insert(lock).inserted else {
                throw .duplicateItem("keyboard_enter.locked")
            }
        }
        self.pressed = pressed
        self.locked = locked
    }
}

public enum KeyState: Equatable, Hashable, Sendable, CaseIterable {
    case released
    case pressed
    case repeated
}

public struct Key: Equatable, Hashable, Sendable {
    public let usage: KeyUsage
    public let state: KeyState

    public init(usage: KeyUsage, state: KeyState) {
        self.usage = usage
        self.state = state
    }
}

/// Settled UTF-8 text (`1...4096` UTF-8 bytes, no NUL).
public struct TextCommit: Equatable, Hashable, Sendable, CustomStringConvertible {
    public static let maxBytes = 4096

    public let text: String

    public init(_ text: String) throws(ProtocolError) {
        if text.isEmpty || text.utf8.count > Self.maxBytes {
            throw .invalidLength("text_commit.text")
        }
        if text.utf8.contains(0) {
            throw .textCommitNul
        }
        self.text = text
    }

    public var description: String { text }
}

/// Non-empty editing deletion (`before <= 1024`, `after <= 1024`, `before + after > 0`).
public struct TextDelete: Equatable, Hashable, Sendable {
    public static let maxSide: UInt32 = 1024

    public let before: UInt32
    public let after: UInt32

    public init(before: UInt32, after: UInt32) throws(ProtocolError) {
        guard before <= Self.maxSide else { throw .outOfRange("text_delete.before") }
        guard after <= Self.maxSide else { throw .outOfRange("text_delete.after") }
        guard before > 0 || after > 0 else { throw .textDeleteEmpty }
        self.before = before
        self.after = after
    }
}

/// Desired display geometry (`1...16384` px each side, `30...1200` scale in 1/120ths).
public struct DisplayWish: Equatable, Hashable, Sendable {
    public static let minSide: UInt32 = 1
    public static let maxSide: UInt32 = 16_384
    public static let minScale120: UInt32 = 30
    public static let maxScale120: UInt32 = 1_200

    public let width: UInt32
    public let height: UInt32
    public let scale120: UInt32

    public init(width: UInt32, height: UInt32, scale120: UInt32) throws(ProtocolError) {
        guard (Self.minSide...Self.maxSide).contains(width) else {
            throw .outOfRange("display_wish.width")
        }
        guard (Self.minSide...Self.maxSide).contains(height) else {
            throw .outOfRange("display_wish.height")
        }
        guard (Self.minScale120...Self.maxScale120).contains(scale120) else {
            throw .outOfRange("display_wish.scale_120")
        }
        self.width = width
        self.height = height
        self.scale120 = scale120
    }
}

public enum Holds: Equatable, Hashable, Sendable {
    case nothing
    case through(UInt32)
}

public struct Watch: Equatable, Hashable, Sendable {
    public let holds: Holds

    public init(holds: Holds) {
        self.holds = holds
    }
}

public struct Took: Equatable, Hashable, Sendable {
    public let version: UInt32

    public init(version: UInt32) {
        self.version = version
    }
}

// ---------------------------------------------------------------------------
// Lane & Page WebSocket messages.

public struct LaneOpening: Equatable, Sendable {
    public let capability: Capability
    public let holds: Holds

    public init(capability: Capability, holds: Holds) {
        self.capability = capability
        self.holds = holds
    }
}

public enum Coding: Equatable, Hashable, Sendable, CaseIterable {
    case key
    case delta
}

/// One encoded AV1 video frame with non-empty temporal unit bytes.
public struct Frame: Equatable, Hashable, Sendable {
    public let version: UInt32
    public let coding: Coding
    public let pipeUs: UInt32
    public let av1: Data

    public init(
        version: UInt32,
        coding: Coding,
        pipeUs: UInt32,
        av1: Data
    ) throws(ProtocolError) {
        guard !av1.isEmpty else {
            throw .invalidLength("frame.av1")
        }
        self.version = version
        self.coding = coding
        self.pipeUs = pipeUs
        self.av1 = av1
    }
}

public enum FromPage: Equatable, Sendable {
    case up(Up)
    case openLane(LaneOpening)
}

public enum RelayEnded: Equatable, Hashable, Sendable {
    case noDoor
    case ssh(Failure)
    case controlEnded(Failure)
    case laneRefused(Failure)
    case malformed(Failure)
}

public enum ToPage: Equatable, Sendable {
    case down(Down)
    case frame(Frame)
    case laneEnded
    case ended(RelayEnded)
}
