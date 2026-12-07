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
}

/// The viewer's keyboard: each event is one step, and what it says to the daemon is what
/// the step returns, in order.
public struct Keyboard: Sendable {
    private var keys: Keys

    public init(shortcut: ShortcutKey) {
        keys = Keys(shortcut: shortcut)
    }

    private func said(_ commands: [Command]) -> [Say] {
        commands.map(Say.command)
    }

    public mutating func keyDown(_ event: KeyEvent) -> (says: [Say], struck: Keys.Struck) {
        let (says, struck) = keys.keyDown(event)
        return (said(says), struck)
    }

    public mutating func keyUp(_ event: KeyEvent) -> [Say] {
        said(keys.keyUp(event))
    }

    /// Text that arrives without usable keydowns (an input method, a dead key's
    /// composition, an on-screen keyboard), typed as keysyms, a newline as Enter.
    public func type(_ text: String) -> [Say] {
        said(
            text.unicodeScalars.flatMap { scalar in
                keys.tap(scalar == "\n" ? KeyTable.enter : KeyTable.character(scalar))
            })
    }

    public func edit(_ edit: Edit) -> [Say] {
        said(keys.tap(edit.taps))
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
