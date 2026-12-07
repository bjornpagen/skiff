// A hardware keyboard, as a native viewer hears it: a key by its USB HID usage (the
// keyboard page's, which is what UIKit names a pressed key by, `UIKeyboardHIDUsage`), the
// text it types, and the modifiers held. `Keys` reads a key event in the page's vocabulary
// (a W3C keyboard event's `code` and `key`), and this is the way there: the usage is the
// `code`, by the table the W3C's UI Events code values give for USB, and the `key` is the
// key's name where it types nothing and the text it types where it types.
//
// No hardware keyboard has been tried with it.

/// The keys of a keyboard by their USB HID usage, in the page's vocabulary.
public enum HIDKey {
    /// The `code` of the keys whose usages run on from `first`, in order.
    private static func run(from first: Int, _ codes: [String]) -> [(Int, String)] {
        codes.enumerated().map { (first + $0.offset, $0.element) }
    }

    /// A key's `code` by its usage.
    public static let codes: [Int: String] = Dictionary(
        uniqueKeysWithValues:
            run(from: 0x04, "ABCDEFGHIJKLMNOPQRSTUVWXYZ".map { "Key\($0)" })
            + run(from: 0x1E, "1234567890".map { "Digit\($0)" })
            + run(
                from: 0x28,
                [
                    "Enter", "Escape", "Backspace", "Tab", "Space", "Minus", "Equal",
                    "BracketLeft", "BracketRight", "Backslash", "IntlHash", "Semicolon", "Quote",
                    "Backquote", "Comma", "Period", "Slash", "CapsLock",
                ])
            + run(from: 0x3A, (1...12).map { "F\($0)" })
            + run(
                from: 0x46,
                [
                    "PrintScreen", "ScrollLock", "Pause", "Insert", "Home", "PageUp", "Delete",
                    "End", "PageDown", "ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp",
                    "NumLock", "NumpadDivide", "NumpadMultiply", "NumpadSubtract", "NumpadAdd",
                    "NumpadEnter",
                ])
            + run(from: 0x59, "1234567890".map { "Numpad\($0)" })
            + run(from: 0x63, ["NumpadDecimal", "IntlBackslash", "ContextMenu"])
            + [(0x67, "NumpadEqual")]
            + run(from: 0x68, (13...24).map { "F\($0)" })
            + [(0x87, "IntlRo"), (0x89, "IntlYen")]
            + run(
                from: 0xE0,
                [
                    "ControlLeft", "ShiftLeft", "AltLeft", "MetaLeft", "ControlRight",
                    "ShiftRight", "AltRight", "MetaRight",
                ]))

    /// The name (`key`) of a key that types nothing, by its usage: each a name the page's
    /// tables have a keysym for (`KeyTable.named`), or a modifier's.
    public static let names: [Int: String] = Dictionary(
        uniqueKeysWithValues:
            run(from: 0x28, ["Enter", "Escape", "Backspace", "Tab"])
            + [(0x39, "CapsLock")]
            + run(from: 0x3A, (1...12).map { "F\($0)" })
            + run(
                from: 0x46,
                [
                    "PrintScreen", "ScrollLock", "Pause", "Insert", "Home", "PageUp", "Delete",
                    "End", "PageDown", "ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp",
                    "NumLock",
                ])
            + [(0x58, "Enter"), (0x65, "ContextMenu")]
            + run(from: 0x68, (13...24).map { "F\($0)" })
            + run(
                from: 0xE0,
                ["Control", "Shift", "Alt", "Meta", "Control", "Shift", "Alt", "Meta"]))

    /// What a keyboard event's `key` is for a key that is neither named nor types text.
    public static let unidentified = "Unidentified"

    /// Whether `text` is text a key types: at least a character, and none of them a
    /// control or one of the private characters Apple's frameworks name keys by (an arrow
    /// is U+F700).
    static func types(_ text: String) -> Bool {
        !text.isEmpty
            && text.unicodeScalars.allSatisfy {
                $0.properties.generalCategory != .control
                    && $0.properties.generalCategory != .privateUse
            }
    }

    /// A key's `key`: its name, if it types nothing; else the text it types as it was
    /// pressed, or, where that is no text (with Control held it is a control character),
    /// the text it types with no modifier.
    public static func key(usage: Int, typed: String, unmodified: String) -> String {
        if let name = names[usage] { return name }
        if types(typed) { return typed }
        if types(unmodified) { return unmodified }
        return unidentified
    }
}

/// A hardware keyboard: each press and release is one step, and what it says to the daemon
/// is what the step returns, in order: the key event it is, in the page's vocabulary,
/// through the page's keyboard (`Keyboard`).
///
/// A press's flags are the keyboard's word of the modifiers held as the key went down. A
/// release's are the modifier keys this keyboard holds, as the viewer saw them pressed:
/// what the system says of the modifiers at a release has not been seen, and a release
/// that named a modifier let go that is still held would let it go on the desktop.
///
/// The viewer has no clipboard it pastes from, so the paste shortcut is held back for
/// nothing: it is pressed as it comes, and pastes what the desktop's clipboard holds.
public struct HardwareKeyboard: Sendable {
    /// The keys held, by their usage, with the event each was pressed as.
    private var down: [(usage: Int, event: KeyEvent)] = []
    private var keyboard: Keyboard

    public init(shortcut: ShortcutKey) {
        keyboard = Keyboard(shortcut: shortcut)
    }

    /// The modifiers of the keys held.
    private var held: Set<Modifier> {
        Set(down.compactMap { modifier(of: $0.event) })
    }

    /// The key event a press is. A usage that is no key of the table's is none.
    mutating func press(
        usage: Int, typed: String, unmodified: String, flags: Set<Modifier>
    ) -> KeyEvent? {
        guard let code = HIDKey.codes[usage] else { return nil }
        let event = KeyEvent(
            code: code, key: HIDKey.key(usage: usage, typed: typed, unmodified: unmodified),
            flags: flags)
        down.removeAll { $0.usage == usage }
        down.append((usage, event))
        return event
    }

    /// The key event a release is. A key the viewer never saw pressed (it was held as the
    /// viewer's focus came) is named by its usage alone.
    mutating func release(usage: Int) -> KeyEvent? {
        guard let code = HIDKey.codes[usage] else { return nil }
        let pressed = down.first { $0.usage == usage }?.event
        down.removeAll { $0.usage == usage }
        return KeyEvent(
            code: code, key: pressed?.key ?? HIDKey.key(usage: usage, typed: "", unmodified: ""),
            flags: held)
    }

    /// The key of this usage went down, typing `typed` (`unmodified` with no modifier),
    /// with `flags` held.
    public mutating func pressed(
        usage: Int, typed: String, unmodified: String, flags: Set<Modifier>
    ) -> [Say] {
        guard let event = press(usage: usage, typed: typed, unmodified: unmodified, flags: flags)
        else { return [] }
        let (says, struck) = keyboard.keyDown(event)
        switch struck {
        case .pressed, .nothing: return says
        case .deferred: return says + keyboard.paste(.nothing)
        }
    }

    /// The key of this usage came up, or its press was taken away.
    public mutating func released(usage: Int) -> [Say] {
        guard let event = release(usage: usage) else { return [] }
        return keyboard.keyUp(event)
    }

    /// The keyboard's focus went elsewhere: its keys' releases will not be heard, so it
    /// holds nothing, and everything held on the desktop is let go, as the page lets go
    /// when its window loses its focus.
    public mutating func lost() -> [Say] {
        down = []
        return keyboard.releaseAll()
    }
}
