import Dispatch
import SkiffWire
import Synchronization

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

/// Foreground/background lifecycle activity of the viewer's window scene.
///
/// Replaces split `(inForeground, isWindowActive)` booleans so `.foregroundInactive` (e.g.
/// iPadOS dismissing the on-screen keyboard right before entering `.background`, or Control
/// Center / App Switcher) cannot fire spurious RandR `DisplayWish` resizes.
public enum SceneActivity: Equatable, Sendable {
    case background
    case foregroundInactive
    case foregroundActive
}

/// Whether the viewer's screen is currently visible, and if so the display wish it represents.
public enum Sight: Equatable, Sendable {
    case hidden
    case shown(DisplayWish)

    public init(inWindow: Bool, activity: SceneActivity, size: WindowSize, scale: Double) {
        if inWindow, activity == .foregroundActive,
            let wish = DisplayTarget.wish(for: size, scale: scale)
        {
            self = .shown(wish)
        } else {
            self = .hidden
        }
    }

    /// Advances visibility/geometry for `activity`:
    /// - `.background` transitions to `.hidden`,
    /// - `.foregroundInactive` holds any currently shown `DisplayWish` (avoiding keyboard-dismissal
    ///   resize storms on app switch),
    /// - `.foregroundActive` computes a fresh `DisplayWish` from the active layout frame.
    public func updated(
        inWindow: Bool,
        activity: SceneActivity,
        size: WindowSize,
        scale: Double
    ) -> Sight {
        guard inWindow else { return .hidden }
        switch activity {
        case .background:
            return .hidden
        case .foregroundInactive:
            return self
        case .foregroundActive:
            if let wish = DisplayTarget.wish(for: size, scale: scale) {
                return .shown(wish)
            }
            return .hidden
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
/// While `.idle` or `.primed`, `CADisplayLink` is paused so ProMotion drops to its hardware floor
/// (10 Hz on Tandem OLED iPad Pro). Local input boosts immediately to `.boosted` (120 Hz);
/// incoming video frames require at least two frames within `frameBurstWindowNs` so a lone
/// terminal cursor blink or 1 Hz status tick renders immediately via `AVSampleBufferDisplayLayer`
/// without waking 120 Hz ProMotion.
public enum DisplayCadence: Equatable, Sendable {
    case idle
    case primed(firstFrameNs: UInt64)
    case boosted(lastActivityNs: UInt64)

    public enum Cooldown: Equatable, Sendable {
        case fellIdle
        case continueWaiting(remainingNs: UInt64)
    }

    /// Hold window after the most recent motion/input before pausing `CADisplayLink` so
    /// ProMotion can drop to 10 Hz on static screens.
    ///
    /// @limitKind measured
    /// @owner Skiff Apple display pacing (DisplayCadence in DisplayTarget.swift)
    /// @unit nanoseconds
    /// @scope one inactivity window following boosted video motion or local pointer/scroll/key input
    /// @evidence live Tandem OLED iPad Pro 13" M5 reading/terminal sessions on metis-box (2026-12-09)
    /// @observed 2026-12-09 America/Chicago
    /// @environment iPad Pro 13" M5 (10–120 Hz ProMotion Tandem OLED) viewing XFCE + Claude Code
    /// @workload reading terminal output with ~1 Hz cursor blinks / status ticks interleaved with typing
    /// @result a 1000 ms hold window exceeded the ~500 ms 1 Hz cursor blink half-period, trapping
    ///   ProMotion at 120 Hz continuously while reading; 250 ms stays safely below 500 ms so the
    ///   panel drops to 10 Hz between blinks while still bridging natural keystroke intervals
    /// @decision set `holdDurationNs = 250_000_000` (250 ms)
    /// @revalidate if Tandem OLED power profiling shows visible ramp stutter at 250 ms
    public static let holdDurationNs: UInt64 = 250_000_000

    /// Maximum spacing between two incoming video frames to classify remote output as sustained
    /// motion and unpause `CADisplayLink` at 120 Hz.
    ///
    /// @limitKind measured
    /// @owner Skiff Apple display pacing (DisplayCadence in DisplayTarget.swift)
    /// @unit nanoseconds
    /// @scope inter-frame interval required for frame-triggered `.idle -> .primed -> .boosted`
    /// @evidence live Tandem OLED iPad Pro 13" M5 reading/terminal sessions on metis-box (2026-12-09)
    /// @observed 2026-12-09 America/Chicago
    /// @environment iPad Pro 13" M5 (10–120 Hz ProMotion) viewing XFCE + Claude Code
    /// @workload lone cursor blinks / 1 Hz clock ticks (>=500 ms spacing) vs scrolling/streaming (<=16 ms)
    /// @result requiring 2 frames within 150 ms (>=6.7 Hz) lets lone cursor blinks and clock ticks
    ///   display directly on `AVSampleBufferDisplayLayer` at 10 Hz while engaging 120 Hz by the
    ///   second frame of any scroll, animation, or Claude Code streaming burst
    /// @decision set `frameBurstWindowNs = 150_000_000` (150 ms)
    /// @revalidate if slow animations (~5 Hz) show perceptible cadence judder
    public static let frameBurstWindowNs: UInt64 = 150_000_000

    /// Records local user input (touch, scroll, key, Pencil) at `nowNs`.
    /// Boosts immediately to `.boosted`; returns `true` iff this transitioned into `.boosted`.
    @discardableResult
    public mutating func recordInput(at nowNs: UInt64) -> Bool {
        switch self {
        case .idle, .primed:
            self = .boosted(lastActivityNs: nowNs)
            return true
        case .boosted(let prev):
            self = .boosted(lastActivityNs: max(prev, nowNs))
            return false
        }
    }

    /// Records an incoming decoded video frame at `nowNs`.
    /// A single isolated frame primes cadence without waking 120 Hz; a second frame within
    /// `burstWindowNs` transitions to `.boosted` and returns `true`.
    @discardableResult
    public mutating func recordFrame(
        at nowNs: UInt64,
        burstWindowNs: UInt64 = Self.frameBurstWindowNs
    ) -> Bool {
        switch self {
        case .idle:
            self = .primed(firstFrameNs: nowNs)
            return false
        case .primed(let firstFrameNs):
            let gap = nowNs >= firstFrameNs ? nowNs - firstFrameNs : 0
            if gap <= burstWindowNs {
                self = .boosted(lastActivityNs: nowNs)
                return true
            }
            self = .primed(firstFrameNs: nowNs)
            return false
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
        case .idle, .primed:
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
        case .idle, .primed: false
        case .boosted: true
        }
    }
}

/// Thread-safe gate wrapping `DisplayCadence` so the off-main-thread 120 fps decoder worker
/// updates the last-activity timestamp in ~10 ns with zero `@MainActor` hops while steady-state
/// streaming, signaling `@MainActor` only on the transition into `.boosted`.
public final class DisplayCadenceGate: Sendable {
    private let state = Mutex<DisplayCadence>(.idle)
    private let nowNs: @Sendable () -> UInt64

    public init(
        nowNs: @escaping @Sendable () -> UInt64 = { DispatchTime.now().uptimeNanoseconds }
    ) {
        self.nowNs = nowNs
    }

    /// Records local input; boosts immediately and returns `true` iff cadence entered `.boosted`.
    @discardableResult
    public func recordInput() -> Bool {
        let t = nowNs()
        return state.withLock { $0.recordInput(at: t) }
    }

    /// Records a decoded video frame; returns `true` iff cadence entered `.boosted` (>=2 frames
    /// within `burstWindowNs`).
    @discardableResult
    public func recordFrame(
        burstWindowNs: UInt64 = DisplayCadence.frameBurstWindowNs
    ) -> Bool {
        let t = nowNs()
        return state.withLock { $0.recordFrame(at: t, burstWindowNs: burstWindowNs) }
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
