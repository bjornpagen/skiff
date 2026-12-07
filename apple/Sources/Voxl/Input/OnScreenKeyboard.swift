// The on-screen keyboard, or any keyboard that types text and not keys (a dictation
// keyboard, an input method): what its text says to the daemon is what the page's says
// (web/src/client/keyboard.ts). Text is typed as keysyms, a tap for each code point and a
// newline as Return; a deletion is a tap of BackSpace; and text being composed says nothing
// until it is settled, when it is typed. It is typed through the device's one keyboard
// (`DeviceKeyboard`), so Control latched holds for the next key it types as for any other.
//
// The document the keyboard types into is the page's hidden textarea, which the page empties
// after every edit: it holds the text being composed and nothing else. The viewer does not
// know what the desktop holds where the keyboard types, so it tells the keyboard of none.

/// What a keyboard that types text typed.
public enum Typed: Equatable, Sendable {
    case text(String)
    case edit(Edit)
}

/// The document an on-screen keyboard types into, and what each edit of it types.
public struct OnScreenKeyboard: Sendable {
    /// The text being composed (the system's marked text): all the document holds.
    public private(set) var composing = ""

    public init() {}

    /// The keyboard inserted `text`: it takes the place of what was being composed, and
    /// is typed.
    public mutating func insert(_ text: String) -> Typed {
        composing = ""
        return .text(text)
    }

    /// The keyboard deleted backward. While text is composed the deletion is of its last
    /// character, and types nothing; otherwise it is the desktop's, a tap of BackSpace.
    public mutating func deleteBackward() -> Typed? {
        if composing.isEmpty { return .edit(.deleteContentBackward) }
        composing.removeLast()
        return nil
    }

    /// The keyboard composes `text` in place of what it was composing.
    public mutating func compose(_ text: String) {
        composing = text
    }

    /// What was being composed is settled: it is typed.
    public mutating func settle() -> Typed {
        insert(composing)
    }

    /// The keyboard put `text` in place of a range of the document, in UTF-16 code units
    /// as UIKit counts: the document as that leaves it is settled, and typed.
    public mutating func replace(_ range: Range<Int>, with text: String) -> Typed {
        var units = Array(composing.utf16)
        precondition(
            range.lowerBound >= 0 && range.upperBound <= units.count,
            "a range of the document is inside it")
        units.replaceSubrange(range, with: text.utf16)
        return insert(String(decoding: units, as: UTF16.self))
    }

    /// The keyboard went away: what it was composing is typed by no one.
    public mutating func dismissed() {
        composing = ""
    }
}
