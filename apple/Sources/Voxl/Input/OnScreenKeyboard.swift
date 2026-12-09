/// Settled output from a non-physical text input source (on-screen keyboard, dictation, IME).
public enum Typed: Equatable, Hashable, Sendable {
    case commit(String)
    case delete(before: UInt32, after: UInt32)
}

/// Composing document model backing iOS `UITextInput` (`TextEntry`).
///
/// Holds only marked/composing text so the viewer never guesses remote document contents;
/// settled inserts emit `Typed.commit` and backward deletes outside composition emit
/// `Typed.delete(before: 1, after: 0)`.
public struct OnScreenKeyboard: Sendable {
    public private(set) var composing = ""

    public init() {}

    public mutating func insert(_ text: String) -> Typed? {
        composing = ""
        guard !text.isEmpty else { return nil }
        return .commit(text)
    }

    public mutating func deleteBackward() -> Typed? {
        if composing.isEmpty {
            return .delete(before: 1, after: 0)
        }
        composing.removeLast()
        return nil
    }

    public mutating func compose(_ text: String) {
        composing = text
    }

    public mutating func settle() -> Typed? {
        insert(composing)
    }

    public mutating func replace(_ range: Range<Int>, with text: String) -> Typed? {
        var units = Array(composing.utf16)
        precondition(
            range.lowerBound >= 0 && range.upperBound <= units.count,
            "replacement range must lie inside composing buffer")
        units.replaceSubrange(range, with: text.utf16)
        return insert(String(decoding: units, as: UTF16.self))
    }

    public mutating func dismissed() {
        composing = ""
    }
}
