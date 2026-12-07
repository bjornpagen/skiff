// What the remote desktop holds down, and how a viewer's key events change it: web/src/keys.ts,
// which is the page's, ported with its tables as data. Keys go to the daemon as X keysyms.
//
// A key event is said in the page's vocabulary, the `code` and `key` of a W3C UI Events
// keyboard event (`KeyA` and `a`, `ArrowLeft`, `MetaLeft` and `Meta`): the tables are keyed
// by those names, so they are checked against keys.ts name for name. Mapping a platform's
// own key codes to them is the host app's.
//
// A viewer can deliver a character with a modifier's flag set and no keydown of that
// modifier before it (focus arrived with it held), so each event's flags are reconciled with
// the modifiers held: the missing ones are pressed before the key (inferred) and let go
// after the chord; a modifier the flags say is up is let go.

/// What a viewer's keyboard event says.
public struct KeyEvent: Equatable, Sendable {
    /// The physical key (`KeyA`, `ShiftLeft`).
    public var code: String
    /// What the key types or is named (`a`, `Enter`, `Dead`).
    public var key: String
    public var isRepeat: Bool
    public var isComposing: Bool
    /// The modifiers the event says are held.
    public var flags: Set<Modifier>
    /// AltGraph is held: Control's and Alt's flags then mean AltGraph, not a shortcut.
    public var altGraph: Bool

    public init(
        code: String, key: String, isRepeat: Bool = false, isComposing: Bool = false,
        flags: Set<Modifier> = [], altGraph: Bool = false
    ) {
        self.code = code
        self.key = key
        self.isRepeat = isRepeat
        self.isComposing = isComposing
        self.flags = flags
        self.altGraph = altGraph
    }
}

/// A modifier a key event's flags name. Reconciling goes through them in this order.
public enum Modifier: CaseIterable, Sendable {
    case control
    case meta
    case shift
    case alt
}

/// Which of the viewer's keys is its shortcut key: Command on Apple's keyboards, which the
/// desktop (Linux) is sent as Control; Control elsewhere (`isMac` in web/src/client/main.ts).
public enum ShortcutKey: Sendable {
    case command
    case control
}

/// The page's tables (web/src/keys.ts), which a test reads that file to hold these to.
public enum KeyTable {
    /// The keysym of a key by its name (`NAMED`).
    public static let named: [String: UInt32] = [
        "Backspace": 0xff08,
        "Tab": 0xff09,
        "Enter": 0xff0d,
        "Escape": 0xff1b,
        "Delete": 0xffff,
        "Home": 0xff50,
        "ArrowLeft": 0xff51,
        "ArrowUp": 0xff52,
        "ArrowRight": 0xff53,
        "ArrowDown": 0xff54,
        "PageUp": 0xff55,
        "PageDown": 0xff56,
        "End": 0xff57,
        "Insert": 0xff63,
        "CapsLock": 0xffe5,
        "NumLock": 0xff7f,
        "ScrollLock": 0xff14,
        "Pause": 0xff13,
        "PrintScreen": 0xff61,
        "ContextMenu": 0xff67,
        "AltGraph": 0xfe03,
        " ": 0x20,
        "F1": 0xffbe, "F2": 0xffbf, "F3": 0xffc0, "F4": 0xffc1, "F5": 0xffc2, "F6": 0xffc3,
        "F7": 0xffc4, "F8": 0xffc5, "F9": 0xffc6, "F10": 0xffc7, "F11": 0xffc8, "F12": 0xffc9,
        "F13": 0xffca, "F14": 0xffcb, "F15": 0xffcc, "F16": 0xffcd, "F17": 0xffce,
        "F18": 0xffcf, "F19": 0xffd0, "F20": 0xffd1, "F21": 0xffd2, "F22": 0xffd3,
        "F23": 0xffd4, "F24": 0xffd5,
    ]

    /// The keysym of a key by its code, whatever it types (`BY_CODE`).
    public static let byCode: [String: UInt32] = [
        "ShiftLeft": 0xffe1,
        "ShiftRight": 0xffe2,
        "AltLeft": 0xffe9,
        "AltRight": 0xffea,
        "NumpadEnter": 0xff0d,
    ]

    /// What `AltRight` presses when it types AltGraph.
    public static let altGraph: (code: String, key: String, keysym: UInt32) =
        ("AltRight", "AltGraph", 0xfe03)

    /// The modifier a key is, by what its code begins with (`modOf`), in the order tried.
    public static let modifierByCode: [(prefix: String, modifier: Modifier)] = [
        ("Control", .control),
        ("Meta", .meta),
        ("OS", .meta),
        ("Shift", .shift),
        ("Alt", .alt),
    ]

    /// The keys that press Control or Super, by what their code begins with, and what
    /// each presses under either shortcut key (`modifierKeysym`): Command, which is
    /// `Meta`, is the desktop's Control for a viewer whose shortcut key it is.
    public static let shortcutByCode: [(prefix: String, presses: ByShortcut<Sided>)] = [
        ("Control", ByShortcut(command: control, control: control)),
        ("Meta", ByShortcut(command: control, control: superKey)),
        ("OS", ByShortcut(command: superKey, control: superKey)),
    ]

    /// A value for each shortcut key a viewer may have.
    public struct ByShortcut<Value: Sendable>: Sendable {
        public var command: Value
        public var control: Value

        public subscript(key: ShortcutKey) -> Value {
            switch key {
            case .command: command
            case .control: control
            }
        }
    }

    /// A modifier's two keysyms: its left key's, and its right's, which a code that ends
    /// in `Right` is.
    public struct Sided: Equatable, Sendable {
        public var left: UInt32
        public var right: UInt32
    }

    public static let control = Sided(left: 0xffe3, right: 0xffe4)
    public static let superKey = Sided(left: 0xffeb, right: 0xffec)

    /// The keysym a modifier is pressed with when only an event's flags say it is held:
    /// its left key (`modKeysym`).
    public static func inferred(_ modifier: Modifier) -> ByShortcut<UInt32> {
        switch modifier {
        case .control: ByShortcut(command: control.left, control: control.left)
        case .meta: ByShortcut(command: control.left, control: superKey.left)
        case .shift: ByShortcut(command: 0xffe1, control: 0xffe1)
        case .alt: ByShortcut(command: 0xffe9, control: 0xffe9)
        }
    }

    /// The keysym of a printable character: Latin-1 as it is, any other as Unicode
    /// (`charKeysym`).
    public static func character(_ scalar: Unicode.Scalar) -> Keysym {
        let latin1 = [0x20...0x7e, 0xa0...0xff].contains { $0.contains(scalar.value) }
        return Keysym(latin1 ? scalar.value : 0x0100_0000 + scalar.value)
    }

    public static let backspace = Keysym(0xff08)
    public static let enter = Keysym(0xff0d)
    public static let delete = Keysym(0xffff)
}

extension String {
    /// As JavaScript's `startsWith` and `endsWith` compare: by UTF-16 code units.
    fileprivate func begins(with prefix: String) -> Bool {
        utf16.starts(with: prefix.utf16)
    }

    fileprivate func ends(with suffix: String) -> Bool {
        utf16.reversed().starts(with: suffix.utf16.reversed())
    }
}

/// The modifier a key is, if it is one. AltGraph is a key of its own, not Alt.
func modifier(of event: KeyEvent) -> Modifier? {
    guard event.key != KeyTable.altGraph.key else { return nil }
    return KeyTable.modifierByCode.first { event.code.begins(with: $0.prefix) }?.modifier
}

/// How the remote holds a modifier: not at all; by a modifier key the viewer pressed; or
/// because an event's flags said so, with no such key.
enum Held {
    case up
    case explicit
    case inferred
}

/// What reconciling a key event's flags does to a modifier.
enum Move {
    case stay
    case up
    case inferred
}

/// What reconciling a key event's flags does to each modifier (`reconcile`). One pressed by
/// a key stays while its flag is set. The event's own modifier, if it is one, is left to its
/// own press, except an inferred one it replaces.
func reconcile(_ event: KeyEvent, held: [Modifier: Held], infer: Bool) -> [Modifier: Move] {
    // AltGraph often reports Ctrl+Alt, but those flags are not a shortcut.
    let shortcut =
        (event.flags.contains(.control) || event.flags.contains(.meta)) && !event.altGraph
    let named = KeyTable.named[event.key] != nil
    let own = modifier(of: event)
    var moves: [Modifier: Move] = [:]
    for modifier in Modifier.allCases {
        let isHeld = held[modifier, default: .up]
        let active =
            event.flags.contains(modifier)
            && !(event.altGraph && (modifier == .control || modifier == .alt))
        let needed = modifier == .control || modifier == .meta || shortcut || named
        switch (active, modifier == own, infer, isHeld, needed) {
        case (false, _, _, .explicit, _), (false, _, _, .inferred, _): moves[modifier] = .up
        case (false, _, _, .up, _): moves[modifier] = .stay
        case (true, true, _, .inferred, _): moves[modifier] = .up
        case (true, true, _, .up, _), (true, true, _, .explicit, _): moves[modifier] = .stay
        // A printable Shift or Option result is already in the key; only a shortcut or a
        // named key (an arrow selecting) needs the modifier.
        case (true, false, true, .up, true): moves[modifier] = .inferred
        case (true, false, true, .inferred, false): moves[modifier] = .up
        case (true, false, true, _, _), (true, false, false, _, _): moves[modifier] = .stay
        }
    }
    return moves
}

/// The keys the remote desktop holds for this viewer (`Keys` in web/src/keys.ts): each event
/// is one step, and what it says to the daemon is what the step returns.
public struct Keys: Sendable {
    /// Keys the viewer pressed, by code, in the order first pressed.
    private var down: [(code: String, keysym: Keysym, modifier: Modifier?)] = []
    /// Modifiers pressed from an event's flags, with their keysyms, in the order pressed.
    private var inferred: [(modifier: Modifier, keysym: Keysym)] = []
    private let shortcut: ShortcutKey

    public init(shortcut: ShortcutKey) {
        self.shortcut = shortcut
    }

    /// The keysym a key event presses; none for an event that presses no key (a dead key,
    /// a key with no keysym).
    public func keysym(_ event: KeyEvent) -> Keysym? {
        if let key = KeyTable.shortcutByCode.first(where: { event.code.begins(with: $0.prefix) }) {
            let sided = key.presses[shortcut]
            return Keysym(event.code.ends(with: "Right") ? sided.right : sided.left)
        }
        if let coded = KeyTable.byCode[event.code] {
            let altGraph = KeyTable.altGraph
            return Keysym(
                event.code == altGraph.code && event.key == altGraph.key ? altGraph.keysym : coded)
        }
        if let named = KeyTable.named[event.key] { return Keysym(named) }
        let scalars = event.key.unicodeScalars
        guard let only = scalars.first, scalars.count == 1 else { return nil }
        return KeyTable.character(only)
    }

    private var held: [Modifier: Held] {
        var held: [Modifier: Held] = [:]
        for (modifier, _) in inferred { held[modifier] = .inferred }
        for key in down {
            if let modifier = key.modifier { held[modifier] = .explicit }
        }
        return held
    }

    private mutating func apply(_ event: KeyEvent, infer: Bool) -> [Command] {
        let moves = reconcile(event, held: held, infer: infer)
        var says: [Command] = []
        for modifier in Modifier.allCases {
            let to = moves[modifier, default: .stay]
            if to == .stay { continue }
            if to == .up {
                for key in down where key.modifier == modifier {
                    says += release(key.code)
                }
            }
            if let at = inferred.firstIndex(where: { $0.modifier == modifier }) {
                says.append(.key(inferred.remove(at: at).keysym, .up))
            }
            if to == .inferred {
                let press = Keysym(KeyTable.inferred(modifier)[shortcut])
                inferred.append((modifier, press))
                says.append(.key(press, .down))
            }
        }
        return says
    }

    /// Presses a key that is not a modifier (a paste held back until the clipboard is on
    /// the desktop).
    public mutating func hold(code: String, keysym: Keysym) -> [Command] {
        set(code: code, keysym: keysym, modifier: nil)
        return [.key(keysym, .down)]
    }

    /// A key pressed again keeps its place among those held.
    private mutating func set(code: String, keysym: Keysym, modifier: Modifier?) {
        if let at = down.firstIndex(where: { $0.code == code }) {
            down[at] = (code, keysym, modifier)
        } else {
            down.append((code, keysym, modifier))
        }
    }

    /// Taps a keysym (text that arrives without usable keydowns).
    public func tap(_ keysym: Keysym) -> [Command] {
        [.key(keysym, .down), .key(keysym, .up)]
    }

    private mutating func release(_ code: String) -> [Command] {
        guard let at = down.firstIndex(where: { $0.code == code }) else { return [] }
        return [.key(down.remove(at: at).keysym, .up)]
    }

    /// What a keydown comes to, once the modifiers are in place.
    public enum Struck: Equatable, Sendable {
        /// The key is pressed: it is the remote's.
        case pressed
        /// The event presses no key (it composes, or has no keysym).
        case nothing
        /// The key is held back: `deferring` took it, and will press it with `hold`.
        case deferred
    }

    /// A keydown. `deferring` may take over pressing the key (it will call `hold`) once its
    /// modifiers are in place.
    public mutating func keyDown(
        _ event: KeyEvent, deferring: (KeyEvent, Keysym) -> Bool = { _, _ in false }
    ) -> (says: [Command], struck: Struck) {
        // A composing event presses no key; the flags still say which modifiers are up.
        guard !event.isComposing, let keysym = keysym(event) else {
            return (apply(event, infer: false), .nothing)
        }
        // A held key's repeats keep the modifiers as they are.
        if event.isRepeat, let held = down.first(where: { $0.code == event.code }) {
            return ([.key(held.keysym, .repeat)], .pressed)
        }
        var says = apply(event, infer: true)
        if deferring(event, keysym) { return (says, .deferred) }
        set(code: event.code, keysym: keysym, modifier: modifier(of: event))
        says.append(.key(keysym, .down))
        return (says, .pressed)
    }

    public mutating func keyUp(_ event: KeyEvent) -> [Command] {
        var says = release(event.code)
        // macOS swallows keyups of keys released while Command is held.
        if shortcut == .command, ["MetaLeft", "MetaRight"].contains(event.code) {
            for key in down where key.modifier == nil {
                says += release(key.code)
            }
        }
        says += apply(event, infer: false)
        // The chord is over: what the flags added goes.
        if modifier(of: event) == nil {
            says += inferred.map { .key($0.keysym, .up) }
            inferred = []
        }
        return says
    }

    public mutating func releaseAll() -> [Command] {
        down = []
        inferred = []
        return [.releaseAll]
    }
}
