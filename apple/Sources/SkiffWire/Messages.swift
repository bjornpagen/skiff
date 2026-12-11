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
// Web targets (`skiff open`).

/// Request to show a URL in the viewer's native in-app web surface, optionally bound to an
/// opaque non-zero reply token (`target`) and human-readable desktop origin label (`origin`,
/// `1...128` UTF-8 bytes without Unicode control characters).
public struct SurfaceShow: Equatable, Hashable, Sendable {
    public static let maxOriginBytes = 128

    public let url: SkiffURL
    public let target: UInt64?
    public let origin: String?

    public init(
        url: SkiffURL,
        target: UInt64? = nil,
        origin: String? = nil
    ) throws(ProtocolError) {
        if target == 0 {
            throw .outOfRange("surface_show.target")
        }
        if let origin {
            let count = origin.utf8.count
            if count == 0 || count > Self.maxOriginBytes
                || origin.unicodeScalars.contains(where: { $0.properties.generalCategory == .control })
            {
                throw .invalidLength("surface_show.origin")
            }
        }
        self.url = url
        self.target = target
        self.origin = origin
    }
}

public enum SurfaceAction: Equatable, Hashable, Sendable {
    case show(SurfaceShow)
    case dismiss
}

public enum OpenTarget: Equatable, Hashable, Sendable {
    case external(SkiffURL)
    case surface(SurfaceAction)
}

// ---------------------------------------------------------------------------
// Local control socket: Opening & Answer.

public enum Opening: Equatable, Hashable, Sendable {
    case join
    case stats
    case screenshot
    case open(OpenTarget)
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
    case openTarget(OpenTarget)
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

public enum AudioStatus: Equatable, Hashable, Sendable {
    case off
    case active
    case unavailable(Failure)
}

// ---------------------------------------------------------------------------
// Control stream: Up (viewer -> daemon).

public enum Up: Equatable, Hashable, Sendable {
    case pointer(PointerEvent)
    case keyboardEnter(KeyboardEnter)
    case key(Key)
    case leave
    case textCommit(TextCommit)
    case textDelete(TextDelete)
    case selection(Selection)
    case display(DisplayWish)
    case watch(WatchState)
    case took(UInt32)
    case audio(StreamWish)
    case mic(StreamWish)
    case micPacket(AudioPacket)
    case tablet(TabletFrame)
    case deliver(Deliver)
}

// ---------------------------------------------------------------------------
// Atomic content delivery (`Up.deliver`).

/// Payload carried by `Deliver`: UTF-8 text or raw PNG bytes.
public enum DeliverPayload: Equatable, Hashable, Sendable {
    case text(String)
    case png(Data)
}

/// Atomic content handoff from the viewer directly into the target desktop window
/// (`1...16 MiB`), bypassing the viewer's system clipboard.
///
/// When `target` is non-nil (guaranteed non-zero), it echoes an opaque reply token received on
/// `SurfaceShow.target`; when `nil`, the daemon delivers to the currently focused desktop window.
public struct Deliver: Equatable, Hashable, Sendable {
    public static let maxBytes: Int = maxSelectionBytes

    public let payload: DeliverPayload
    public let submit: Bool
    public let target: UInt64?

    public var byteLength: Int {
        switch payload {
        case .text(let s): s.utf8.count
        case .png(let d): d.count
        }
    }

    public init(
        payload: DeliverPayload,
        submit: Bool,
        target: UInt64? = nil
    ) throws(ProtocolError) {
        switch payload {
        case .text(let text):
            try self.init(text: text, submit: submit, target: target)
        case .png(let png):
            try self.init(png: png, submit: submit, target: target)
        }
    }

    public init(text: String, submit: Bool, target: UInt64? = nil) throws(ProtocolError) {
        if text.isEmpty || text.utf8.count > Self.maxBytes {
            throw .invalidLength("deliver.text")
        }
        if text.utf8.contains(0) {
            throw .deliverTextNul
        }
        if target == 0 {
            throw .outOfRange("deliver.target")
        }
        self.payload = .text(text)
        self.submit = submit
        self.target = target
    }

    public init(png: Data, submit: Bool, target: UInt64? = nil) throws(ProtocolError) {
        if png.isEmpty || png.count > Self.maxBytes {
            throw .invalidLength("deliver.png")
        }
        if target == 0 {
            throw .outOfRange("deliver.target")
        }
        self.payload = .png(png)
        self.submit = submit
        self.target = target
    }

    /// Normalizes viewer-authored text for atomic delivery: converts `\r\n` and `\r` to `\n`,
    /// strips NUL (`\0`) scalars, and trims trailing whitespace/newlines while preserving internal
    /// newlines. Returns `nil` if the result is empty, exceeds `maxBytes`, or `target == 0`.
    public static func normalizedText(_ raw: String, submit: Bool, target: UInt64? = nil) -> Deliver? {
        if target == 0 {
            return nil
        }
        var out = String.UnicodeScalarView()
        out.reserveCapacity(raw.unicodeScalars.count)
        var previousWasCR = false
        for scalar in raw.unicodeScalars {
            if scalar.value == 0 {
                previousWasCR = false
                continue
            }
            if scalar == "\r" {
                out.append("\n")
                previousWasCR = true
            } else if scalar == "\n" {
                if !previousWasCR {
                    out.append("\n")
                }
                previousWasCR = false
            } else {
                out.append(scalar)
                previousWasCR = false
            }
        }
        while let last = out.last, last.properties.isWhitespace {
            out.removeLast()
        }
        let normalized = String(out)
        return try? Deliver(text: normalized, submit: submit, target: target)
    }
}

// ---------------------------------------------------------------------------
// Stylus / graphics tablet input (Apple Pencil Pro, Wacom, pen PointerEvent).

/// Barrel button transition carried in `TabletPoses` or `TabletButtons`.
public struct TabletButtonChange: Equatable, Hashable, Sendable {
    public let button: TabletButton
    public let state: ButtonState

    public init(button: TabletButton, state: ButtonState) {
        self.button = button
        self.state = state
    }
}

/// Stylus pose while hovering above the digitizer (`distance` in `0...65535`).
public struct HoverPose: Equatable, Hashable, Sendable {
    public static let maxDistance: UInt32 = 65_535
    public static let minTilt256: Int32 = -23_040
    public static let maxTilt256: Int32 = 23_040
    public static let maxRotation256: UInt32 = 92_159
    public static let maxDtUs: UInt32 = 100_000

    public let at: Point
    public let distance: UInt32
    public let tiltX256: Int32
    public let tiltY256: Int32
    public let rotation256: UInt32
    public let dtUs: UInt32

    public init(
        at: Point,
        distance: UInt32 = 0,
        tiltX256: Int32 = 0,
        tiltY256: Int32 = 0,
        rotation256: UInt32 = 0,
        dtUs: UInt32 = 0
    ) throws(ProtocolError) {
        guard distance <= Self.maxDistance else {
            throw .outOfRange("hover_pose.distance")
        }
        guard (Self.minTilt256...Self.maxTilt256).contains(tiltX256) else {
            throw .outOfRange("hover_pose.tilt_x_256")
        }
        guard (Self.minTilt256...Self.maxTilt256).contains(tiltY256) else {
            throw .outOfRange("hover_pose.tilt_y_256")
        }
        guard rotation256 <= Self.maxRotation256 else {
            throw .outOfRange("hover_pose.rotation_256")
        }
        guard dtUs <= Self.maxDtUs else {
            throw .outOfRange("hover_pose.dt_us")
        }
        self.at = at
        self.distance = distance
        self.tiltX256 = tiltX256
        self.tiltY256 = tiltY256
        self.rotation256 = rotation256
        self.dtUs = dtUs
    }
}

/// Stylus pose while in tip contact with the digitizer (`pressure` in `0...65535`).
public struct ContactPose: Equatable, Hashable, Sendable {
    public static let maxPressure: UInt32 = 65_535
    public static let minTilt256: Int32 = -23_040
    public static let maxTilt256: Int32 = 23_040
    public static let maxRotation256: UInt32 = 92_159
    public static let maxDtUs: UInt32 = 100_000

    public let at: Point
    public let pressure: UInt32
    public let tiltX256: Int32
    public let tiltY256: Int32
    public let rotation256: UInt32
    public let dtUs: UInt32

    public init(
        at: Point,
        pressure: UInt32 = 0,
        tiltX256: Int32 = 0,
        tiltY256: Int32 = 0,
        rotation256: UInt32 = 0,
        dtUs: UInt32 = 0
    ) throws(ProtocolError) {
        guard pressure <= Self.maxPressure else {
            throw .outOfRange("contact_pose.pressure")
        }
        guard (Self.minTilt256...Self.maxTilt256).contains(tiltX256) else {
            throw .outOfRange("contact_pose.tilt_x_256")
        }
        guard (Self.minTilt256...Self.maxTilt256).contains(tiltY256) else {
            throw .outOfRange("contact_pose.tilt_y_256")
        }
        guard rotation256 <= Self.maxRotation256 else {
            throw .outOfRange("contact_pose.rotation_256")
        }
        guard dtUs <= Self.maxDtUs else {
            throw .outOfRange("contact_pose.dt_us")
        }
        self.at = at
        self.pressure = pressure
        self.tiltX256 = tiltX256
        self.tiltY256 = tiltY256
        self.rotation256 = rotation256
        self.dtUs = dtUs
    }
}

/// Stylus pose separating hover (distance) and contact (pressure) by construction.
public enum TabletPose: Equatable, Hashable, Sendable {
    case hover(HoverPose)
    case contact(ContactPose)

    public var at: Point {
        switch self {
        case .hover(let h): h.at
        case .contact(let c): c.at
        }
    }

    public var dtUs: UInt32 {
        switch self {
        case .hover(let h): h.dtUs
        case .contact(let c): c.dtUs
        }
    }

    public var isContact: Bool {
        if case .contact = self { true } else { false }
    }
}

/// Stylus entered digitizer proximity with its initial hover or contact pose.
public struct TabletProximityIn: Equatable, Hashable, Sendable {
    public let tool: TabletTool
    public let pose: TabletPose

    public init(tool: TabletTool, pose: TabletPose) {
        self.tool = tool
        self.pose = pose
    }
}

/// Non-empty pose batch (`1...64`) with optional unique barrel button transitions (`0...3`).
public struct TabletPoses: Equatable, Hashable, Sendable {
    public static let minPoses = 1
    public static let maxPoses = 64
    public static let maxButtons = 3

    public let poses: [TabletPose]
    public let buttons: [TabletButtonChange]

    public init(
        poses: [TabletPose],
        buttons: [TabletButtonChange] = []
    ) throws(ProtocolError) {
        guard (Self.minPoses...Self.maxPoses).contains(poses.count) else {
            throw .invalidLength("tablet_poses.poses")
        }
        guard buttons.count <= Self.maxButtons else {
            throw .invalidLength("tablet_poses.buttons")
        }
        var seen = Set<TabletButton>(minimumCapacity: buttons.count)
        for change in buttons {
            guard seen.insert(change.button).inserted else {
                throw .tabletButtonsUnique
            }
        }
        self.poses = poses
        self.buttons = buttons
    }
}

/// Non-empty barrel button transitions (`1...3` unique) while in proximity.
public struct TabletButtons: Equatable, Hashable, Sendable {
    public static let minButtons = 1
    public static let maxButtons = 3

    public let buttons: [TabletButtonChange]

    public init(buttons: [TabletButtonChange]) throws(ProtocolError) {
        guard (Self.minButtons...Self.maxButtons).contains(buttons.count) else {
            throw .invalidLength("tablet_buttons.buttons")
        }
        var seen = Set<TabletButton>(minimumCapacity: buttons.count)
        for change in buttons {
            guard seen.insert(change.button).inserted else {
                throw .tabletButtonsUnique
            }
        }
        self.buttons = buttons
    }
}

/// Non-empty in-proximity tablet update.
public enum TabletUpdate: Equatable, Hashable, Sendable {
    case poses(TabletPoses)
    case buttons(TabletButtons)
}

/// Stylus / graphics tablet frame (`Up.tablet`).
public enum TabletFrame: Equatable, Hashable, Sendable {
    case proximityIn(TabletProximityIn)
    case update(TabletUpdate)
    case proximityOut
    case gesture(TabletGesture)
}

// ---------------------------------------------------------------------------
// Pointer & scroll input (non-empty by construction).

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

public enum ScrollMovePhase: Equatable, Hashable, Sendable, CaseIterable {
    case began
    case changed
}

public enum ScrollStop: Equatable, Hashable, Sendable, CaseIterable {
    case ended
    case cancelled
}

/// Non-zero continuous scroll delta in 1/256ths of a picture pixel (`-16_777_216...16_777_216`).
public struct ScrollMove: Equatable, Hashable, Sendable {
    public static let min: Int32 = -16_777_216
    public static let max: Int32 = 16_777_216

    public let dx: Int32
    public let dy: Int32
    public let phase: ScrollMovePhase?

    public init(dx: Int32, dy: Int32, phase: ScrollMovePhase? = nil) throws(ProtocolError) {
        guard (Self.min...Self.max).contains(dx) else {
            throw .outOfRange("scroll_move.dx")
        }
        guard (Self.min...Self.max).contains(dy) else {
            throw .outOfRange("scroll_move.dy")
        }
        guard dx != 0 || dy != 0 else {
            throw .scrollMoveEmpty
        }
        self.dx = dx
        self.dy = dy
        self.phase = phase
    }
}

/// Continuous pixel-surface scroll: either a non-zero movement or a zero-delta gesture stop.
public enum ContinuousScroll: Equatable, Hashable, Sendable {
    case move(ScrollMove)
    case stop(ScrollStop)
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

/// Pointer motion with optional unique button changes (`0...5`) and optional scroll.
public struct PointerMove: Equatable, Hashable, Sendable {
    public static let maxButtons = 5

    public let at: Point
    public let buttons: [ButtonChange]
    public let scroll: Scroll?

    public init(
        at: Point,
        buttons: [ButtonChange] = [],
        scroll: Scroll? = nil
    ) throws(ProtocolError) {
        guard buttons.count <= Self.maxButtons else {
            throw .invalidLength("pointer_move.buttons")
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

/// Non-empty unique pointer button changes (`1...5`) with optional scroll.
public struct PointerButtons: Equatable, Hashable, Sendable {
    public static let minButtons = 1
    public static let maxButtons = 5

    public let buttons: [ButtonChange]
    public let scroll: Scroll?

    public init(
        buttons: [ButtonChange],
        scroll: Scroll? = nil
    ) throws(ProtocolError) {
        guard (Self.minButtons...Self.maxButtons).contains(buttons.count) else {
            throw .invalidLength("pointer_buttons.buttons")
        }
        var seen = Set<Button>(minimumCapacity: buttons.count)
        for change in buttons {
            guard seen.insert(change.button).inserted else {
                throw .pointerButtonsUnique
            }
        }
        self.buttons = buttons
        self.scroll = scroll
    }
}

/// Atomic non-empty pointer event.
public enum PointerEvent: Equatable, Hashable, Sendable {
    case move(PointerMove)
    case buttons(PointerButtons)
    case scroll(Scroll)
}

// ---------------------------------------------------------------------------
// Keyboard & non-physical text entry.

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

/// Non-empty editing deletion around the insertion point (each side `1...1024`).
public enum TextDelete: Equatable, Hashable, Sendable {
    public static let minSide: UInt32 = 1
    public static let maxSide: UInt32 = 1024

    case before(UInt32)
    case after(UInt32)
    case both(before: UInt32, after: UInt32)

    public static func make(before: UInt32, after: UInt32) throws(ProtocolError) -> TextDelete {
        guard before <= Self.maxSide else { throw .outOfRange("text_delete.before") }
        guard after <= Self.maxSide else { throw .outOfRange("text_delete.after") }
        switch (before, after) {
        case (0, 0):
            throw .outOfRange("text_delete.before")
        case (let b, 0):
            return .before(b)
        case (0, let a):
            return .after(a)
        case (let b, let a):
            return .both(before: b, after: a)
        }
    }

    public var beforeCount: UInt32 {
        switch self {
        case .before(let b), .both(let b, _): b
        case .after: 0
        }
    }

    public var afterCount: UInt32 {
        switch self {
        case .after(let a), .both(_, let a): a
        case .before: 0
        }
    }
}

// ---------------------------------------------------------------------------
// Display geometry, video watch state, and 1-frame lane.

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

public enum WatchState: Equatable, Hashable, Sendable {
    case off
    case watching(Holds)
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
