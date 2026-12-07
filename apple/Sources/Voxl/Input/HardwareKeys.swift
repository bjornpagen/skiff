// A hardware keyboard, as a native viewer hears it: a key by its USB HID usage (the
// keyboard page's, which is what UIKit names a pressed key by, `UIKeyboardHIDUsage`), the
// text it types, and the modifiers held. `Keys` reads a key event in the page's vocabulary
// (a W3C keyboard event's `code` and `key`), and this is the way there: the usage is the
// `code`, by the table the W3C's UI Events code values give for USB, and the `key` is the
// key's name where it types nothing and the text it types where it types. The key bar's
// keys (`BarKey`) are a hardware keyboard's keys by their usages, pressed as its are.
//
// No hardware keyboard has been tried with it: its keys have come from a UI test's typing
// and from key events made inside the simulator.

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

/// The device's keyboards, as one: a hardware keyboard's keys, the key bar's (`BarKey`),
/// which are presses of a hardware keyboard's keys by their usages, and the text a keyboard
/// that types text typed (`Typed`). Each press and release is one step, and what it says to
/// the daemon is what the step returns, in order: the key event it is, in the page's
/// vocabulary, through the page's keyboard (`Keyboard`), the one behind them all, so that
/// Control latched (`control`) holds for the next key of any of them.
///
/// A press's flags are the keyboard's word of the modifiers held as the key went down. A
/// release's are the modifier keys this keyboard holds, as the viewer saw them pressed:
/// what the system says of the modifiers at a release has not been seen, and a release
/// that named a modifier let go that is still held would let it go on the desktop.
///
/// The paste shortcut is a key like any other: it is pressed as it comes, and pastes what
/// the desktop's clipboard holds, which is what the device's holds (`ClipboardRegister`).
///
/// A held key repeats when the system says so and not otherwise: nothing here counts time.
/// UIKit says nothing of a repeat in a press, so the screen asks it another way: it has a
/// key command for each key in `repeatable`, and the system performs a held key's command
/// once as the key goes down and once more for each repeat, at the delay and the rate the
/// person chose in Settings (`systemSaidDown`).
public struct DeviceKeyboard: Sendable {
    /// What the system has said, since a key's press, of the key being down.
    private enum SystemSaid: Sendable {
        case nothing
        /// Its first word, which is of the press itself: the press said it already.
        case thePress
    }

    /// A key held.
    private struct Held: Sendable {
        let usage: Int
        /// The event it was pressed as.
        let event: KeyEvent
        /// What it types with no modifier.
        let unmodified: String
        var systemSaid = SystemSaid.nothing
    }

    /// The keys held, in the order pressed.
    private var down: [Held] = []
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
        down.append(Held(usage: usage, event: event, unmodified: unmodified))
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

    /// A keydown goes through the page's keyboard.
    private mutating func strike(_ event: KeyEvent) -> [Say] {
        keyboard.keyDown(event).says
    }

    /// Control, as the key bar latches it: for the next key of any keyboard here, or for
    /// every key until it is let go.
    public var control: Latch {
        get { keyboard.control }
        set { keyboard.control = newValue }
    }

    /// A keyboard that types text typed `typed`.
    public mutating func type(_ typed: Typed) -> [Say] {
        switch typed {
        case .text(let text): keyboard.type(text)
        case .edit(let edit): keyboard.edit(edit)
        }
    }

    /// The key of this usage went down, typing `typed` (`unmodified` with no modifier),
    /// with `flags` held.
    public mutating func pressed(
        usage: Int, typed: String, unmodified: String, flags: Set<Modifier>
    ) -> [Say] {
        guard let event = press(usage: usage, typed: typed, unmodified: unmodified, flags: flags)
        else { return [] }
        return strike(event)
    }

    /// The key of this usage came up, or its press was taken away.
    public mutating func released(usage: Int) -> [Say] {
        guard let event = release(usage: usage) else { return [] }
        return keyboard.keyUp(event)
    }

    /// A held key the system may repeat, as the system knows it in a key command: by
    /// what it types with no modifier, and the modifiers held as it went down.
    public struct Repeatable: Equatable, Sendable {
        public let usage: Int
        public let input: String
        public let flags: Set<Modifier>
    }

    /// Whether a held key is one the system may repeat: it is no modifier, and it types
    /// something with no modifier, which is all the system can know it by.
    private func repeats(_ key: Held) -> Bool {
        modifier(of: key.event) == nil && !key.unmodified.isEmpty
    }

    /// The keys held that the system may repeat, in the order pressed.
    public var repeatable: [Repeatable] {
        down.filter(repeats).map {
            Repeatable(usage: $0.usage, input: $0.unmodified, flags: $0.event.flags)
        }
    }

    /// The system says the key of this usage is down: it performed the key's command. Its
    /// first word since the key's press is of the press, which the press said; each word
    /// after it is a repeat, and is said as the page says a keydown that repeats: the
    /// key's repeat, the modifiers as they are. Of a key not held, or one that does not
    /// repeat, it says nothing.
    public mutating func systemSaidDown(usage: Int) -> [Say] {
        guard let at = down.firstIndex(where: { $0.usage == usage }), repeats(down[at]) else {
            return []
        }
        switch down[at].systemSaid {
        case .nothing:
            down[at].systemSaid = .thePress
            return []
        case .thePress:
            var event = down[at].event
            event.isRepeat = true
            event.flags = held
            return strike(event)
        }
    }

    /// The key of this usage, held, repeats by a clock of the viewer's own (a key bar's
    /// key held, which the system repeats for no one): said as the page says a keydown
    /// that repeats, the modifiers as they are. Of a key not held it says nothing.
    public mutating func repeated(usage: Int) -> [Say] {
        guard var event = down.first(where: { $0.usage == usage })?.event else { return [] }
        event.isRepeat = true
        event.flags = held
        return strike(event)
    }

    /// The keyboard's focus went elsewhere: its keys' releases will not be heard, so it
    /// holds nothing, and everything held on the desktop is let go, as the page lets go
    /// when its window loses its focus.
    public mutating func lost() -> [Say] {
        down = []
        return keyboard.releaseAll()
    }
}

/// The key bar's keys, in its order: the keys a terminal needs that an on-screen keyboard
/// has none of, and Return, at hand while no keyboard is up. Each is a hardware keyboard's
/// key by its usage, but Control, which the bar latches (`Latch`) and never holds.
public enum BarKey: CaseIterable, Sendable {
    case escape
    case tab
    case control
    case left
    case up
    case down
    case right
    case enter

    /// What a press of it does.
    public enum Press: Equatable, Sendable {
        /// The key of this usage goes down, and up as the press ends.
        case key(usage: Int)
        /// The key of this usage goes down, repeats while the press is held, and comes up
        /// as it ends.
        case held(usage: Int)
        /// A tap latches Control (`Latch.tapped`).
        case latch
    }

    public var press: Press {
        switch self {
        case .escape: .key(usage: 0x29)
        case .tab: .key(usage: 0x2B)
        case .control: .latch
        case .right: .held(usage: 0x4F)
        case .left: .held(usage: 0x50)
        case .down: .held(usage: 0x51)
        case .up: .held(usage: 0x52)
        case .enter: .key(usage: 0x28)
        }
    }
}
