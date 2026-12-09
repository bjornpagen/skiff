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
