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

/// This governs a refresh-rate hint only. Every decoded picture still goes
/// straight to the renderer, including the first frame after an idle period.
public enum DisplayCadence: Equatable, Sendable {
    case idle
    case primed(firstFrameNs: UInt64)
    case boosted(lastActivityNs: UInt64, lastFrameNs: UInt64? = nil)

    public enum Cooldown: Equatable, Sendable {
        case fellIdle
        case continueWaiting(remainingNs: UInt64)
    }

    /// A short input tail bridges brief gaps in a gesture. These provisional
    /// thresholds leave jitter room at 60 fps without promoting 30 fps or
    /// intermittent terminal updates. Check motion and input latency on device.
    public static let holdDurationNs: UInt64 = 120_000_000
    public static let frameBurstWindowNs: UInt64 = 20_000_000

    /// Local input requests high refresh immediately, without waiting for video.
    @discardableResult
    public mutating func recordInput(at nowNs: UInt64) -> Bool {
        switch self {
        case .idle:
            self = .boosted(lastActivityNs: nowNs)
        case .primed(let frame):
            self = .boosted(lastActivityNs: nowNs, lastFrameNs: frame)
        case .boosted(let previous, let frame):
            self = .boosted(lastActivityNs: max(previous, nowNs), lastFrameNs: frame)
            return false
        }
        return true
    }

    /// Check consecutive frames even while boosted. A slow stream following
    /// one touch must never renew the high-rate request indefinitely.
    @discardableResult
    public mutating func recordFrame(
        at nowNs: UInt64,
        burstWindowNs: UInt64 = Self.frameBurstWindowNs
    ) -> Bool {
        switch self {
        case .idle:
            self = .primed(firstFrameNs: nowNs)
        case .primed(let last):
            guard nowNs >= last else { return false }
            if nowNs - last <= burstWindowNs {
                self = .boosted(lastActivityNs: nowNs, lastFrameNs: nowNs)
                return true
            }
            self = .primed(firstFrameNs: nowNs)
        case .boosted(let activity, let frame):
            guard nowNs >= activity, nowNs >= (frame ?? 0) else { return false }
            let fast = frame.map { nowNs - $0 <= burstWindowNs } ?? false
            self = .boosted(lastActivityNs: fast ? nowNs : activity, lastFrameNs: nowNs)
        }
        return false
    }

    /// Evaluates whether the boosted hold window has expired at `nowNs`.
    public mutating func checkCooldown(
        at nowNs: UInt64,
        holdDurationNs: UInt64 = Self.holdDurationNs
    ) -> Cooldown {
        switch self {
        case .idle, .primed:
            return .fellIdle
        case .boosted(let lastActivityNs, let lastFrameNs):
            let elapsed = nowNs >= lastActivityNs ? nowNs - lastActivityNs : 0
            if elapsed >= holdDurationNs {
                if let lastFrameNs, nowNs >= lastFrameNs,
                    nowNs - lastFrameNs <= Self.frameBurstWindowNs
                {
                    self = .primed(firstFrameNs: lastFrameNs)
                } else {
                    self = .idle
                }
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

/// A disabled gate ignores late frames while hidden or using system pacing.
/// The decoder only signals the main actor when a boost actually starts.
public final class DisplayCadenceGate: Sendable {
    private let state: Mutex<DisplayCadence?>
    private let nowNs: @Sendable () -> UInt64

    public init(
        enabled: Bool = true,
        nowNs: @escaping @Sendable () -> UInt64 = { DispatchTime.now().uptimeNanoseconds }
    ) {
        state = Mutex(enabled ? .idle : nil)
        self.nowNs = nowNs
    }

    public func setEnabled(_ enabled: Bool) {
        state.withLock { cadence in
            if enabled {
                if cadence == nil { cadence = .idle }
            } else {
                cadence = nil
            }
        }
    }

    @discardableResult
    public func recordInput() -> Bool {
        let t = nowNs()
        return state.withLock { $0?.recordInput(at: t) ?? false }
    }

    @discardableResult
    public func recordFrame(
        burstWindowNs: UInt64 = DisplayCadence.frameBurstWindowNs
    ) -> Bool {
        let t = nowNs()
        return state.withLock { $0?.recordFrame(at: t, burstWindowNs: burstWindowNs) ?? false }
    }

    public func checkCooldown(
        holdDurationNs: UInt64 = DisplayCadence.holdDurationNs
    ) -> DisplayCadence.Cooldown {
        let t = nowNs()
        return state.withLock { $0?.checkCooldown(at: t, holdDurationNs: holdDurationNs) ?? .fellIdle }
    }

    public func suspend() {
        state.withLock { $0?.suspend() }
    }

    public var isBoosted: Bool {
        state.withLock { $0?.isBoosted ?? false }
    }
}
