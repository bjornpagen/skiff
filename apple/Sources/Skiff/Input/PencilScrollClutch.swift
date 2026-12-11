/// Pure state machine for Apple Pencil Pro **Scroll Clutch**: holding Squeeze while hovering
/// or gliding the Pencil tip converts movement into smooth 120 Hz continuous scrolling without
/// ever emitting stray clicks, stylus button presses, or text selection.
///
/// Invalid combinations (e.g. stray touch drag after releasing Squeeze while the tip is still on
/// glass) are eliminated structurally by `.drainingTouchUntilLift`.
public enum PencilScrollClutch: Equatable, Sendable {
    /// Minimum cumulative displacement from the Squeeze anchor (in window points) before scrolling engages.
    public static let deadzonePoints: Double = 2.0
    /// Multiplier applied to Pencil motion so a compact wrist gesture scrolls smoothly through output.
    public static let scrollGain: Double = 1.8

    /// Scroll delta ready to feed directly into `Pointer.continuousScroll`.
    public struct ScrollOutput: Equatable, Sendable {
        public let dx: Double
        public let dy: Double
        public let phase: ScrollGesturePhase
        public let anchor: Place

        public init(dx: Double, dy: Double, phase: ScrollGesturePhase, anchor: Place) {
            self.dx = dx
            self.dy = dy
            self.phase = phase
            self.anchor = anchor
        }
    }

    /// Result of routing a `.pencil` touch event through the clutch.
    public struct TouchHandling: Equatable, Sendable {
        /// `true` when the clutch owns this touch and caller MUST suppress `Tablet` forwarding.
        public let suppressed: Bool
        /// Optional smooth-scroll output to emit via `Pointer.continuousScroll`.
        public let scroll: ScrollOutput?

        public init(suppressed: Bool, scroll: ScrollOutput? = nil) {
            self.suppressed = suppressed
            self.scroll = scroll
        }
    }

    case off
    case armed(anchor: Place?)
    case scrolling(anchor: Place, last: Place)
    case drainingTouchUntilLift

    /// `true` while Squeeze is actively held (`.armed` or `.scrolling`).
    public var isEngaged: Bool {
        switch self {
        case .armed, .scrolling: true
        case .off, .drainingTouchUntilLift: false
        }
    }

    /// `true` whenever remote `Tablet` input MUST be suppressed (armed, scrolling, or draining).
    public var isSuppressingTabletInput: Bool {
        switch self {
        case .off: false
        case .armed, .scrolling, .drainingTouchUntilLift: true
        }
    }

    /// Handles Apple Pencil Pro Squeeze `.began`.
    ///
    /// Does not hijack an active desktop drag (`self == .off && hasLiveContact`); arms cleanly
    /// when hovering or when re-squeezing a previously drained touch.
    public mutating func squeezeBegan(at location: Place?, hasLiveContact: Bool) {
        switch self {
        case .off:
            guard !hasLiveContact else { return }
            self = .armed(anchor: location)
        case .drainingTouchUntilLift:
            self = .armed(anchor: location)
        case .armed(let existing):
            if existing == nil, let location {
                self = .armed(anchor: location)
            }
        case .scrolling:
            break
        }
    }

    /// Processes Pencil movement from hover or Squeeze `.changed` while squeezed.
    /// Deduplicates identical locations and enforces the `deadzonePoints` threshold.
    public mutating func moved(to point: Place) -> ScrollOutput? {
        switch self {
        case .off, .drainingTouchUntilLift:
            return nil
        case .armed(let existingAnchor):
            guard let anchor = existingAnchor else {
                self = .armed(anchor: point)
                return nil
            }
            guard point != anchor else { return nil }
            let dx = point.x - anchor.x
            let dy = point.y - anchor.y
            let distanceSq = dx * dx + dy * dy
            guard distanceSq > Self.deadzonePoints * Self.deadzonePoints else {
                return nil
            }
            self = .scrolling(anchor: anchor, last: point)
            return ScrollOutput(
                dx: -dx * Self.scrollGain,
                dy: -dy * Self.scrollGain,
                phase: .began,
                anchor: anchor)
        case .scrolling(let anchor, let last):
            guard point != last else { return nil }
            let dx = point.x - last.x
            let dy = point.y - last.y
            self = .scrolling(anchor: anchor, last: point)
            return ScrollOutput(
                dx: -dx * Self.scrollGain,
                dy: -dy * Self.scrollGain,
                phase: .changed,
                anchor: anchor)
        }
    }

    /// Routes a `.pencil` `touchesBegan` location through the clutch.
    /// A brand new touch while `.drainingTouchUntilLift` self-heals to `.off` (since iPadOS only
    /// tracks one Apple Pencil touch at a time).
    public mutating func touchBegan(at point: Place) -> TouchHandling {
        switch self {
        case .off:
            return TouchHandling(suppressed: false)
        case .drainingTouchUntilLift:
            self = .off
            return TouchHandling(suppressed: false)
        case .armed, .scrolling:
            return TouchHandling(suppressed: true, scroll: moved(to: point))
        }
    }

    /// Routes a `.pencil` `touchesMoved` location through the clutch.
    public mutating func touchMoved(at point: Place) -> TouchHandling {
        switch self {
        case .off:
            return TouchHandling(suppressed: false)
        case .drainingTouchUntilLift:
            return TouchHandling(suppressed: true)
        case .armed, .scrolling:
            return TouchHandling(suppressed: true, scroll: moved(to: point))
        }
    }

    /// Handles Apple Pencil Pro Squeeze `.ended` or `.cancelled`.
    ///
    /// Transitions to `.drainingTouchUntilLift` when the tip is still touching glass so lifting or
    /// sliding after Squeeze release can never emit a stray click or selection.
    public mutating func squeezeEnded(cancelled: Bool, hasLiveContact: Bool) -> ScrollOutput? {
        switch self {
        case .off, .drainingTouchUntilLift:
            return nil
        case .armed:
            self = hasLiveContact ? .drainingTouchUntilLift : .off
            return nil
        case .scrolling(let anchor, _):
            self = hasLiveContact ? .drainingTouchUntilLift : .off
            return ScrollOutput(
                dx: 0,
                dy: 0,
                phase: cancelled ? .cancelled : .ended,
                anchor: anchor)
        }
    }

    /// Handles `.pencil` `touchesEnded` or `touchesCancelled`.
    /// Returns `true` when the touch belonged to the clutch (caller MUST suppress `Tablet`).
    public mutating func touchEnded() -> Bool {
        switch self {
        case .off:
            return false
        case .armed, .scrolling:
            return true
        case .drainingTouchUntilLift:
            self = .off
            return true
        }
    }

    /// Cancels any active clutch on focus loss, background entry, or session teardown.
    /// Returns a `.cancelled` terminal scroll output if a scroll was active.
    public mutating func cancel() -> ScrollOutput? {
        let output: ScrollOutput?
        switch self {
        case .scrolling(let anchor, _):
            output = ScrollOutput(dx: 0, dy: 0, phase: .cancelled, anchor: anchor)
        case .off, .armed, .drainingTouchUntilLift:
            output = nil
        }
        self = .off
        return output
    }
}
