import Dispatch
import Synchronization
import VoxlWire

/// Computes scale-aware `DisplayWish` values from a window's logical size and backing scale,
/// suppressing duplicate wishes.
public struct DisplayTarget: Equatable, Sendable {
    private var lastAsked: DisplayWish?

    public init() {}

    /// Builds a valid `DisplayWish` clamped to protocol bounds, or `nil` when size or scale
    /// is non-positive or non-finite.
    public static func wish(for window: WindowSize, scale: Double) -> DisplayWish? {
        guard window.width.isFinite, window.height.isFinite, scale.isFinite,
            window.width > 0, window.height > 0, scale > 0
        else { return nil }
        let rawWidth = roundHalfUp(window.width * scale)
        let rawHeight = roundHalfUp(window.height * scale)
        let rawScale120 = roundHalfUp(scale * 120.0)
        let width = UInt32(
            min(Double(DisplayWish.maxSide), max(Double(DisplayWish.minSide), rawWidth)))
        let height = UInt32(
            min(Double(DisplayWish.maxSide), max(Double(DisplayWish.minSide), rawHeight)))
        let scale120 = UInt32(
            min(Double(DisplayWish.maxScale120), max(Double(DisplayWish.minScale120), rawScale120)))
        return try? DisplayWish(width: width, height: height, scale120: scale120)
    }

    /// Returns a new `DisplayWish` iff valid and different from the last wish asked.
    public mutating func ask(window: WindowSize, scale: Double) -> DisplayWish? {
        guard let next = Self.wish(for: window, scale: scale), next != lastAsked else {
            return nil
        }
        lastAsked = next
        return next
    }
}

/// Whether the viewer's screen is currently visible, and if so the display wish it represents.
public enum Sight: Equatable, Sendable {
    case hidden
    case shown(DisplayWish)

    public init(inWindow: Bool, inForeground: Bool, size: WindowSize, scale: Double) {
        if inWindow, inForeground, let wish = DisplayTarget.wish(for: size, scale: scale) {
            self = .shown(wish)
        } else {
            self = .hidden
        }
    }

    /// Translates a visibility/geometry transition into ordered `SessionInput`s.
    public func inputs(becoming next: Sight) -> [SessionInput] {
        switch (self, next) {
        case (.hidden, .shown(let wish)):
            [.display(wish), .wantsVideo(true)]
        case (.shown(let old), .shown(let wish)):
            old == wish ? [] : [.display(wish)]
        case (.shown, .hidden):
            [.say(.leave), .wantsVideo(false)]
        case (.hidden, .hidden):
            []
        }
    }
}

/// Where the desktop picture is currently placed within the viewer's layout guide.
public enum Drawn: Equatable, Sendable {
    case nowhere
    case at(Fit)
}

/// Pure presentation lifecycle state of the single lifetime desktop screen.
///
/// A `.live` picture transitions to `.stale` ONLY when its session detaches or ends — never on
/// a `Sight` `.shown <-> .hidden` transition while the session remains running.
public enum ScreenShowing: Equatable, Sendable {
    public enum Awaits: Equatable, Sendable {
        case open
        case picture
    }

    case nothing(Awaits)
    case stale(Desk, Drawn)
    case live(Desk, Drawn)

    public mutating func attach() {
        if case .nothing = self {
            self = .nothing(.open)
        }
    }

    public mutating func opened() {
        if case .nothing(.open) = self {
            self = .nothing(.picture)
        }
    }

    public mutating func receiveFrame(_ desk: Desk) {
        self = .live(desk, .nowhere)
    }

    /// Visibility change while a session stays running: preserves `.live` without dimming or
    /// showing a spinner, so returning to an idle desktop is immediately interactive.
    public mutating func sightChanged(from was: Sight, to next: Sight) {
        _ = (was, next)
    }

    /// Session detached or ended: dims any `.live` picture to `.stale` until the next session's
    /// first frame arrives.
    public mutating func sessionStopped() {
        if case .live(let desk, let drawn) = self {
            self = .stale(desk, drawn)
        }
    }

    public mutating func lay(using place: (Desk) -> Drawn) {
        switch self {
        case .nothing:
            break
        case .stale(let desk, _):
            self = .stale(desk, place(desk))
        case .live(let desk, _):
            self = .live(desk, place(desk))
        }
    }
}

/// Activity-gated ProMotion display cadence state for a visible live session.
///
/// While `.idle`, `CADisplayLink` is paused so ProMotion drops to its hardware floor (10 Hz on
/// Tandem OLED iPad Pro). Incoming frames or local input boost immediately to `.boosted` (120 Hz)
/// and hold until `holdDurationNs` elapses with no new activity.
public enum DisplayCadence: Equatable, Sendable {
    case idle
    case boosted(lastActivityNs: UInt64)

    public enum Cooldown: Equatable, Sendable {
        case fellIdle
        case continueWaiting(remainingNs: UInt64)
    }

    /// Hold window after the most recent frame or local input before pausing `CADisplayLink` so
    /// ProMotion can drop to 10 Hz on static screens.
    ///
    /// @limitKind provisional
    /// @owner Voxl Apple display pacing (DisplayCadence in DisplayTarget.swift)
    /// @unit nanoseconds
    /// @scope one inactivity window following a video frame or local pointer/scroll/key event
    /// @guards avoids both locking Tandem OLED at 120 Hz nonstop on a static terminal and visible
    ///   ProMotion ramp-down/ramp-up stutter across brief pauses during typing or scrolling
    /// @measure measure iPad Pro 13" M4 power draw and frame-pacing hitch rate at 250 ms, 500 ms,
    ///   1000 ms, and 2000 ms across interleaved typing/reading and scrolling workloads
    /// @origin chosen for activity-gated ProMotion spin-down
    /// @recorded 2026-12-09
    public static let holdDurationNs: UInt64 = 1_000_000_000

    /// Records frame or input activity at monotonic timestamp `nowNs`.
    /// Returns `true` iff this transitioned `.idle -> .boosted` (the only edge requiring an
    /// `@MainActor` wake of `CADisplayLink`).
    @discardableResult
    public mutating func recordActivity(at nowNs: UInt64) -> Bool {
        switch self {
        case .idle:
            self = .boosted(lastActivityNs: nowNs)
            return true
        case .boosted(let prev):
            self = .boosted(lastActivityNs: max(prev, nowNs))
            return false
        }
    }

    /// Evaluates whether the boosted hold window has expired at `nowNs`.
    public mutating func checkCooldown(
        at nowNs: UInt64,
        holdDurationNs: UInt64 = Self.holdDurationNs
    ) -> Cooldown {
        switch self {
        case .idle:
            return .fellIdle
        case .boosted(let lastActivityNs):
            let elapsed = nowNs >= lastActivityNs ? nowNs - lastActivityNs : 0
            if elapsed >= holdDurationNs {
                self = .idle
                return .fellIdle
            }
            return .continueWaiting(remainingNs: holdDurationNs - elapsed)
        }
    }

    /// Immediately suspends back to `.idle` (on focus loss, `.hidden`, or detach).
    public mutating func suspend() {
        self = .idle
    }

    public var isBoosted: Bool {
        switch self {
        case .idle: false
        case .boosted: true
        }
    }
}

/// Thread-safe gate wrapping `DisplayCadence` so the off-main-thread 120 fps decoder worker
/// updates the last-activity timestamp in ~10 ns with zero `@MainActor` hops while steady-state
/// streaming, signaling `@MainActor` only on the `.idle -> .boosted` edge.
public final class DisplayCadenceGate: Sendable {
    private let state = Mutex<DisplayCadence>(.idle)
    private let nowNs: @Sendable () -> UInt64

    public init(
        nowNs: @escaping @Sendable () -> UInt64 = { DispatchTime.now().uptimeNanoseconds }
    ) {
        self.nowNs = nowNs
    }

    /// Records activity; returns `true` iff cadence transitioned `.idle -> .boosted`.
    @discardableResult
    public func recordActivity() -> Bool {
        let t = nowNs()
        return state.withLock { $0.recordActivity(at: t) }
    }

    public func checkCooldown(
        holdDurationNs: UInt64 = DisplayCadence.holdDurationNs
    ) -> DisplayCadence.Cooldown {
        let t = nowNs()
        return state.withLock { $0.checkCooldown(at: t, holdDurationNs: holdDurationNs) }
    }

    public func suspend() {
        state.withLock { $0.suspend() }
    }

    public var isBoosted: Bool {
        state.withLock { $0.isBoosted }
    }
}
