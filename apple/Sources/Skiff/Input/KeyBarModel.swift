import SkiffWire

/// Control latch state on the floating key bar.
public enum Latch: Equatable, Hashable, Sendable {
    case off
    /// Latched for the next non-modifier key or text commit.
    case next
    /// Locked for all subsequent keys until tapped again.
    case locked

    public var isActive: Bool {
        self != .off
    }

    /// Updates latch state after a tap with UIKit tap count `count`.
    public func tapped(count: Int) -> Latch {
        switch (self, count) {
        case (_, 2): .locked
        case (.off, _): .next
        case (.next, _), (.locked, _): .off
        }
    }

    /// State after one non-modifier key or text commit consumes the latch.
    public var consumed: Latch {
        switch self {
        case .next: .off
        case .off, .locked: self
        }
    }
}

/// Keys shown on the floating terminal key bar, each mapped directly to a physical `KeyUsage`.
public enum BarKey: CaseIterable, Equatable, Hashable, Sendable {
    case escape
    case tab
    case control
    case left
    case up
    case down
    case right
    case enter

    public enum Behavior: Equatable, Hashable, Sendable {
        case key(KeyUsage)
        case repeating(KeyUsage)
        case latch
    }

    public var behavior: Behavior {
        switch self {
        case .escape: .key(.escape)
        case .tab: .key(.tab)
        case .control: .latch
        case .left: .repeating(.arrowLeft)
        case .up: .repeating(.arrowUp)
        case .down: .repeating(.arrowDown)
        case .right: .repeating(.arrowRight)
        case .enter: .key(.enter)
        }
    }
}
