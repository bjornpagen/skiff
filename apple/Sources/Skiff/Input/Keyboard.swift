import SkiffWire

/// Unified physical keyboard + `KeyBar` + `TextCommit`/`TextDelete` state machine.
///
/// Funnels hardware keys (HID `UIKey.keyCode` / Quartz `KeyUsage.fromMacVirtualKey`),
/// `KeyBar` touches, and `KeyBar` Control latch into ONE `held` set that guarantees every
/// emitted `Up` sequence satisfies the daemon's strict `InputState` invariants.
public struct Keyboard: Sendable {
    private enum RepeatWord: Sendable {
        case none
        case sawInitialPress
    }

    private struct TrackedRepeat: Sendable {
        let usage: KeyUsage
        let input: String
        let modifiers: Set<ModifierFamily>
        var word: RepeatWord = .none
    }

    /// Repeatable hardware key entry exported for UIKit `UIKeyCommand` registration.
    public struct Repeatable: Equatable, Sendable {
        public let usage: KeyUsage
        public let input: String
        public let modifiers: Set<ModifierFamily>
    }

    var entered = false
    /// Unified held physical keys across hardware keyboard and `KeyBar`.
    public internal(set) var held: Set<KeyUsage> = []
    /// Modifiers synthesized in `KeyboardEnter` rather than explicitly pressed.
    private var enteredMods: Set<KeyUsage> = []
    /// Whether the `KeyBar` Control latch pressed `.controlLeft` for the active chord.
    private var latchedControlPressed = false
    /// Hardware keys eligible for system-driven `UIKeyCommand` repeat delivery.
    private var trackedRepeats: [TrackedRepeat] = []

    /// Control latch state controlled by the floating `KeyBar`.
    public var controlLatch: Latch = .off

    public init() {}

    /// Hardware keys currently held that UIKit can repeat via `UIKeyCommand`.
    public var repeatable: [Repeatable] {
        trackedRepeats.map {
            Repeatable(usage: $0.usage, input: $0.input, modifiers: $0.modifiers)
        }
    }

    /// Presses a hardware or `KeyBar` key by USB HID usage (`UIKey.keyCode`).
    public mutating func pressHID(
        _ hid: UInt32,
        modifiers: Set<ModifierFamily> = [],
        locks: Set<Lock> = [],
        unmodified: String = ""
    ) -> [Up] {
        guard let usage = KeyUsage.fromHID(hid) else { return [] }
        return press(usage: usage, modifiers: modifiers, locks: locks, unmodified: unmodified)
    }

    /// Presses a macOS Quartz virtual key (`kVK_*`, noting `0x00` is `KeyA`).
    public mutating func pressMacVirtualKey(
        _ virtualKey: UInt16,
        modifiers: Set<ModifierFamily> = [],
        locks: Set<Lock> = [],
        unmodified: String = ""
    ) -> [Up] {
        guard let usage = KeyUsage.fromMacVirtualKey(virtualKey) else { return [] }
        return press(usage: usage, modifiers: modifiers, locks: locks, unmodified: unmodified)
    }

    /// Presses a physical `KeyUsage` (unified entry point for hardware keys and `KeyBar`).
    public mutating func press(
        usage: KeyUsage,
        modifiers: Set<ModifierFamily> = [],
        locks: Set<Lock> = [],
        unmodified: String = ""
    ) -> [Up] {
        var ups: [Up] = []
        ensureEntered(modifiers: modifiers, locks: locks, excluding: usage, into: &ups)
        reconcileEnteredMods(against: modifiers, excluding: usage, into: &ups)

        if held.contains(usage) {
            held.remove(usage)
            enteredMods.remove(usage)
            trackedRepeats.removeAll { $0.usage == usage }
            ups.append(.key(Key(usage: usage, state: .released)))
        }

        if controlLatch.isActive, usage.modifierFamily == nil {
            if !held.contains(.controlLeft), !held.contains(.controlRight) {
                held.insert(.controlLeft)
                latchedControlPressed = true
                ups.append(.key(Key(usage: .controlLeft, state: .pressed)))
            }
            controlLatch = controlLatch.consumed
        }

        held.insert(usage)
        ups.append(.key(Key(usage: usage, state: .pressed)))

        if usage.modifierFamily == nil, !unmodified.isEmpty {
            trackedRepeats.removeAll { $0.usage == usage }
            trackedRepeats.append(
                TrackedRepeat(usage: usage, input: unmodified, modifiers: modifiers))
        }
        return ups
    }

    /// Repeats a held key; presses it first if it is not currently held.
    public mutating func repeatKey(
        usage: KeyUsage,
        modifiers: Set<ModifierFamily> = [],
        locks: Set<Lock> = []
    ) -> [Up] {
        if !entered || !held.contains(usage) {
            return press(usage: usage, modifiers: modifiers, locks: locks)
        }
        return [.key(Key(usage: usage, state: .repeated))]
    }

    /// Handles UIKit's `UIKeyCommand` callback: ignores the first word (initial press)
    /// and emits repeats for every subsequent word while the key remains held.
    public mutating func systemSaidDown(usage: KeyUsage) -> [Up] {
        guard let index = trackedRepeats.firstIndex(where: { $0.usage == usage }) else {
            return []
        }
        switch trackedRepeats[index].word {
        case .none:
            trackedRepeats[index].word = .sawInitialPress
            return []
        case .sawInitialPress:
            return repeatKey(usage: usage)
        }
    }

    /// Releases a hardware key by USB HID usage.
    public mutating func releaseHID(
        _ hid: UInt32,
        modifiers: Set<ModifierFamily>? = nil,
        releaseNonModifiersOnMetaUp: Bool = true
    ) -> [Up] {
        guard let usage = KeyUsage.fromHID(hid) else { return [] }
        return release(
            usage: usage,
            modifiers: modifiers,
            releaseNonModifiersOnMetaUp: releaseNonModifiersOnMetaUp)
    }

    /// Releases a macOS Quartz virtual key (`kVK_*`).
    public mutating func releaseMacVirtualKey(
        _ virtualKey: UInt16,
        modifiers: Set<ModifierFamily>? = nil,
        releaseNonModifiersOnMetaUp: Bool = true
    ) -> [Up] {
        guard let usage = KeyUsage.fromMacVirtualKey(virtualKey) else { return [] }
        return release(
            usage: usage,
            modifiers: modifiers,
            releaseNonModifiersOnMetaUp: releaseNonModifiersOnMetaUp)
    }

    /// Releases a physical `KeyUsage` (unified entry point for hardware keys and `KeyBar`).
    public mutating func release(
        usage: KeyUsage,
        modifiers: Set<ModifierFamily>? = nil,
        releaseNonModifiersOnMetaUp: Bool = true
    ) -> [Up] {
        guard entered else { return [] }
        var ups: [Up] = []

        if releaseNonModifiersOnMetaUp, usage == .metaLeft || usage == .metaRight {
            let stranded = held.filter { $0.modifierFamily == nil }.sorted()
            for key in stranded {
                held.remove(key)
                trackedRepeats.removeAll { $0.usage == key }
                ups.append(.key(Key(usage: key, state: .released)))
            }
        }

        if held.contains(usage) {
            held.remove(usage)
            enteredMods.remove(usage)
            trackedRepeats.removeAll { $0.usage == usage }
            ups.append(.key(Key(usage: usage, state: .released)))
        } else if let family = usage.modifierFamily,
            let synth = enteredMods.first(where: { $0.modifierFamily == family }),
            held.contains(synth)
        {
            held.remove(synth)
            enteredMods.remove(synth)
            ups.append(.key(Key(usage: synth, state: .released)))
        }

        if latchedControlPressed, !held.contains(where: { $0.modifierFamily == nil }) {
            latchedControlPressed = false
            if held.remove(.controlLeft) != nil {
                ups.append(.key(Key(usage: .controlLeft, state: .released)))
            }
        }

        if let modifiers {
            reconcileEnteredMods(against: modifiers, excluding: nil, into: &ups)
        }
        return ups
    }

    /// Loses keyboard focus: resets all held state and emits `Up.leave`.
    public mutating func leave() -> [Up] {
        entered = false
        held.removeAll()
        enteredMods.removeAll()
        trackedRepeats.removeAll()
        latchedControlPressed = false
        return [.leave]
    }

    mutating func ensureEntered(
        modifiers: Set<ModifierFamily>,
        locks: Set<Lock>,
        excluding: KeyUsage?,
        into ups: inout [Up]
    ) {
        guard !entered else { return }
        entered = true
        let excludedFamily = excluding?.modifierFamily
        let pressed: [KeyUsage] = ModifierFamily.allCases.compactMap { family in
            guard modifiers.contains(family), family != excludedFamily else { return nil }
            let usage = family.leftUsage
            guard usage != excluding else { return nil }
            return usage
        }
        let locked = Lock.allCases.filter { locks.contains($0) }
        for usage in pressed {
            held.insert(usage)
            enteredMods.insert(usage)
        }
        if let enter = try? KeyboardEnter(pressed: pressed, locked: locked) {
            ups.append(.keyboardEnter(enter))
        }
    }

    private mutating func reconcileEnteredMods(
        against modifiers: Set<ModifierFamily>,
        excluding: KeyUsage?,
        into ups: inout [Up]
    ) {
        let stale = enteredMods.filter { usage in
            guard usage != excluding, let family = usage.modifierFamily else { return false }
            return !modifiers.contains(family)
        }.sorted()
        for usage in stale {
            enteredMods.remove(usage)
            if held.remove(usage) != nil {
                ups.append(.key(Key(usage: usage, state: .released)))
            }
        }
    }
}
