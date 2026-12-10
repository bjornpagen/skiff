import SkiffWire

/// The four modifier key families used for `KeyboardEnter` synthesis and reconciliation.
public enum ModifierFamily: Int, CaseIterable, Hashable, Comparable, Sendable {
    case control = 0
    case shift = 1
    case alt = 2
    case meta = 3

    public static func < (lhs: ModifierFamily, rhs: ModifierFamily) -> Bool {
        lhs.rawValue < rhs.rawValue
    }

    /// Canonical left-side physical usage synthesized when a modifier is reported active at focus.
    public var leftUsage: KeyUsage {
        switch self {
        case .control: .controlLeft
        case .shift: .shiftLeft
        case .alt: .altLeft
        case .meta: .metaLeft
        }
    }
}

extension KeyUsage {
    /// The modifier family this physical key belongs to, or `nil` for non-modifier keys.
    public var modifierFamily: ModifierFamily? {
        switch self {
        case .controlLeft, .controlRight: .control
        case .shiftLeft, .shiftRight: .shift
        case .altLeft, .altRight: .alt
        case .metaLeft, .metaRight: .meta
        default: nil
        }
    }
}
