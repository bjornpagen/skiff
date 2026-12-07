// The viewer's keyboard, text input and paste, as the page has them
// (web/src/client/keyboard.ts): key events through `Keys`, text that arrives without usable
// keydowns typed as keysyms, and the paste shortcut held back until the viewer's clipboard is
// on the desktop. And the desktop's clipboard text on its way to the viewer's
// (web/src/client/clipboard.ts).

/// What a paste in the viewer carries.
public enum Pasted: Equatable, Sendable {
    /// Text. Text of no characters pastes nothing, as the page has it.
    case text(ClipboardText)
    /// An image, as a PNG.
    case image(Payload)
    /// Nothing the desktop's clipboard takes.
    case nothing
}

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
    private let shortcut: ShortcutKey
    /// The paste shortcut held back until the paste (or the key's release) has put the
    /// viewer's clipboard on the desktop.
    private var pendingPaste: Held = .nothing

    private enum Held: Sendable {
        case nothing
        case paste(code: String, keysym: Keysym)
    }

    public init(shortcut: ShortcutKey) {
        keys = Keys(shortcut: shortcut)
        self.shortcut = shortcut
    }

    private func said(_ commands: [Command]) -> [Say] {
        commands.map(Say.command)
    }

    /// The `code` of the paste shortcut's key while it is held back for the viewer's
    /// clipboard; none while no paste is held back.
    public var pasteHeld: String? {
        switch pendingPaste {
        case .nothing: nil
        case .paste(let code, _): code
        }
    }

    /// The paste, if one is held back, lands: its key is pressed.
    private mutating func flushPaste() -> [Say] {
        switch pendingPaste {
        case .nothing: return []
        case .paste(let code, let keysym):
            pendingPaste = .nothing
            return said(keys.hold(code: code, keysym: keysym))
        }
    }

    /// A keydown. The paste shortcut (the shortcut key and V, no Alt, no repeat) is held
    /// back: the host delivers what its clipboard holds with `paste`, so the desktop's
    /// clipboard holds it before the shortcut lands.
    public mutating func keyDown(_ event: KeyEvent) -> (says: [Say], struck: Keys.Struck) {
        var held = pendingPaste
        let accelerator: Modifier = shortcut == .command ? .meta : .control
        let (says, struck) = keys.keyDown(event) { event, keysym in
            guard event.flags.contains(accelerator), !event.flags.contains(.alt),
                ["v", "V"].contains(event.key), !event.isRepeat
            else { return false }
            held = .paste(code: event.code, keysym: keysym)
            return true
        }
        pendingPaste = held
        return (said(says), struck)
    }

    public mutating func keyUp(_ event: KeyEvent) -> [Say] {
        var says: [Say] = []
        if case .paste(event.code, _) = pendingPaste { says += flushPaste() }
        return says + said(keys.keyUp(event))
    }

    /// The viewer pasted: what it carries goes to the desktop's clipboard, and then the
    /// shortcut held back for it, if one is, is pressed.
    public mutating func paste(_ pasted: Pasted) -> [Say] {
        switch pasted {
        case .text(let text) where !text.text.isEmpty:
            return [.command(.clipboard(text))] + flushPaste()
        case .image(let png):
            return [.clipImage(png)] + flushPaste()
        case .text, .nothing:
            return flushPaste()
        }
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

    /// Everything held is let go (the viewer's window lost its focus): a paste that lands
    /// after it presses no key.
    public mutating func releaseAll() -> [Say] {
        pendingPaste = .nothing
        return said(keys.releaseAll())
    }
}

/// The desktop's clipboard text, on its way to the viewer's: text the desktop reports is
/// the viewer's to take unless it is the text taken or pasted last, so a paste is not
/// echoed back (`last` in web/src/client/clipboard.ts).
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

    /// The viewer pasted `text` on the desktop.
    public mutating func local(_ text: String) {
        last = text
    }
}
