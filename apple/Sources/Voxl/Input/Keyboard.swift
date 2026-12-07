// The viewer's keyboard and text input, as the page has them (web/src/client/keyboard.ts):
// key events through `Keys`, and text that arrives without usable keydowns typed as keysyms.
// The page holds its paste shortcut back for the browser's paste; a native viewer has no
// paste, for its clipboard is the desktop's already (`ClipboardRegister`), and its paste
// shortcut is a key like any other. And the desktop's clipboard text on its way to the
// viewer's (web/src/client/clipboard.ts).

/// An edit that arrives as no key (an on-screen keyboard's), by the name the page reads it
/// by (an input event's `inputType`), and the key it taps.
public enum Edit: String, CaseIterable, Sendable {
    case deleteContentBackward
    case deleteContentForward
    case insertLineBreak
    case insertParagraph

    public var taps: Keysym {
        switch self {
        case .deleteContentBackward: KeyTable.backspace
        case .deleteContentForward: KeyTable.delete
        case .insertLineBreak, .insertParagraph: KeyTable.enter
        }
    }

    /// The name (`key`) of the key it taps.
    var key: String {
        switch self {
        case .deleteContentBackward: "Backspace"
        case .deleteContentForward: "Delete"
        case .insertLineBreak, .insertParagraph: "Enter"
        }
    }
}

/// Control as a keyboard with no Control key of its own latches it (the key bar's): for
/// the next key only, or for every key until it is let go.
public enum Latch: Equatable, Sendable {
    case off
    /// For the next key, which lets it go.
    case next
    /// For every key, until it is tapped again.
    case locked

    /// Tapped, the tap the `count`th in quick succession as the system counts them: a
    /// tap latches it or lets it go, and a second in succession locks it.
    public func tapped(count: Int) -> Latch {
        switch (self, count) {
        case (_, 2): .locked
        case (.off, _): .next
        case (.next, _), (.locked, _): .off
        }
    }

    /// The modifiers it holds for a key.
    var flags: Set<Modifier> {
        switch self {
        case .off: []
        case .next, .locked: [.control]
        }
    }

    /// As a key it held for leaves it.
    var struck: Latch {
        switch self {
        case .next: .off
        case .off, .locked: self
        }
    }
}

/// The viewer's keyboard: each event is one step, and what it says to the daemon is what
/// the step returns, in order.
///
/// Control latched (`control`) holds for the next key struck, of whatever keyboard: a key
/// pressed that is no modifier, a character typed, an edit. A key's flags then say Control
/// is held, as a hardware keyboard's say it of its own Control, and the desktop is pressed
/// Control around the key, as for any flag no key of the viewer's pressed.
public struct Keyboard: Sendable {
    private var keys: Keys
    /// Control, as the key bar latches it.
    public var control = Latch.off

    public init(shortcut: ShortcutKey) {
        keys = Keys(shortcut: shortcut)
    }

    /// The `code` of a key typed as text: a key of no keyboard's, as a W3C keyboard
    /// event names one whose physical key it cannot identify.
    static let typedCode = "Unidentified"

    private func said(_ commands: [Command]) -> [Say] {
        commands.map(Say.command)
    }

    public mutating func keyDown(_ event: KeyEvent) -> (says: [Say], struck: Keys.Struck) {
        var event = event
        let latched = !event.isRepeat && modifier(of: event) == nil
        if latched { event.flags.formUnion(control.flags) }
        let (says, struck) = keys.keyDown(event)
        if latched, struck == .pressed { control = control.struck }
        return (said(says), struck)
    }

    public mutating func keyUp(_ event: KeyEvent) -> [Say] {
        said(keys.keyUp(event))
    }

    /// Text that arrives without usable keydowns (an input method, a dead key's
    /// composition, an on-screen keyboard), typed as keysyms, a newline as Enter.
    public mutating func type(_ text: String) -> [Say] {
        text.unicodeScalars.flatMap { scalar in
            scalar == "\n"
                ? strike("Enter", tapping: KeyTable.enter)
                : strike(String(scalar), tapping: KeyTable.character(scalar))
        }
    }

    public mutating func edit(_ edit: Edit) -> [Say] {
        strike(edit.key, tapping: edit.taps)
    }

    /// A key typed as text, named `key`: a tap of its keysym, which holds no modifier; or,
    /// with Control latched, the key down and up with Control held.
    private mutating func strike(_ key: String, tapping keysym: Keysym) -> [Say] {
        switch control {
        case .off: return said(keys.tap(keysym))
        case .next, .locked:
            let down = keyDown(KeyEvent(code: Keyboard.typedCode, key: key)).says
            return down + keyUp(KeyEvent(code: Keyboard.typedCode, key: key))
        }
    }

    /// Everything held is let go (the viewer's window lost its focus).
    public mutating func releaseAll() -> [Say] {
        said(keys.releaseAll())
    }
}

/// The desktop's clipboard text, on its way to the viewer's: text the desktop reports is
/// the viewer's to take unless it is the text taken or sent last, so what the viewer sent
/// is not echoed back (`last` in web/src/client/clipboard.ts).
public struct ClipboardEcho: Sendable {
    private var last: String?

    public init() {}

    /// The desktop's clipboard holds `text`: whether it is news to the viewer.
    public mutating func remote(_ text: String) -> Bool {
        // As JavaScript compares strings: by their code units.
        if let last, last.utf16.elementsEqual(text.utf16) { return false }
        last = text
        return true
    }

    /// The viewer sent `text` to the desktop's clipboard.
    public mutating func local(_ text: String) {
        last = text
    }
}
