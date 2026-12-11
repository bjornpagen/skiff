import SkiffWire

extension Keyboard {
    /// Emits settled non-physical text (`TextCommit`), stripping NUL bytes and chunking to
    /// 4096 UTF-8 bytes; respects `KeyBar` Control latch.
    public mutating func commitText(_ raw: String) -> [Up] {
        let clean = String(raw.unicodeScalars.filter { $0.value != 0 })
        guard !clean.isEmpty else { return [] }

        if controlLatch.isActive {
            controlLatch = controlLatch.consumed
            if let usage = Self.controlChordUsage(for: clean) {
                return tapWithControl(usage: usage)
            }
            var ups: [Up] = []
            let pressedCtrl = pressTemporaryControl(into: &ups)
            ups += Self.chunkedCommits(clean)
            if pressedCtrl { releaseTemporaryControl(into: &ups) }
            return ups
        }

        return Self.chunkedCommits(clean)
    }

    /// Emits editing deletion (`TextDelete`), splitting counts > 1024 into bounded steps.
    public mutating func deleteText(before: UInt32, after: UInt32) -> [Up] {
        guard before > 0 || after > 0 else { return [] }
        var ups: [Up] = []
        var pressedCtrl = false
        if controlLatch.isActive {
            controlLatch = controlLatch.consumed
            pressedCtrl = pressTemporaryControl(into: &ups)
        }
        var remBefore = before
        var remAfter = after
        while remBefore > 0 || remAfter > 0 {
            let b = min(remBefore, TextDelete.maxSide)
            let a = min(remAfter, TextDelete.maxSide)
            if let del = try? TextDelete.make(before: b, after: a) {
                ups.append(.textDelete(del))
            }
            remBefore -= b
            remAfter -= a
        }
        if pressedCtrl { releaseTemporaryControl(into: &ups) }
        return ups
    }

    /// Handles a `Typed` result from `OnScreenKeyboard`.
    public mutating func type(_ typed: Typed) -> [Up] {
        switch typed {
        case .commit(let text): commitText(text)
        case .delete(let before, let after): deleteText(before: before, after: after)
        }
    }

    private mutating func pressTemporaryControl(into ups: inout [Up]) -> Bool {
        ensureEntered(modifiers: [], locks: [], excluding: .controlLeft, into: &ups)
        guard !held.contains(.controlLeft), !held.contains(.controlRight) else { return false }
        held.insert(.controlLeft)
        ups.append(.key(Key(usage: .controlLeft, state: .pressed)))
        return true
    }

    private mutating func releaseTemporaryControl(into ups: inout [Up]) {
        if held.remove(.controlLeft) != nil {
            ups.append(.key(Key(usage: .controlLeft, state: .released)))
        }
    }

    /// Synthesizes a single `Control + usage` chord (ensuring keyboard focus first and
    /// releasing any temporary Control modifier afterward).
    public mutating func tapWithControl(usage: KeyUsage) -> [Up] {
        var ups: [Up] = []
        let pressedCtrl = pressTemporaryControl(into: &ups)
        if held.contains(usage) {
            held.remove(usage)
            ups.append(.key(Key(usage: usage, state: .released)))
        }
        ups.append(.key(Key(usage: usage, state: .pressed)))
        ups.append(.key(Key(usage: usage, state: .released)))
        if pressedCtrl { releaseTemporaryControl(into: &ups) }
        return ups
    }

    private static func chunkedCommits(_ text: String) -> [Up] {
        var ups: [Up] = []
        var chunk = String.UnicodeScalarView()
        var chunkBytes = 0
        for scalar in text.unicodeScalars {
            let size = scalar.utf8.count
            if chunkBytes + size > TextCommit.maxBytes, !chunk.isEmpty {
                if let commit = try? TextCommit(String(chunk)) {
                    ups.append(.textCommit(commit))
                }
                chunk.removeAll(keepingCapacity: true)
                chunkBytes = 0
            }
            chunk.append(scalar)
            chunkBytes += size
        }
        if !chunk.isEmpty, let commit = try? TextCommit(String(chunk)) {
            ups.append(.textCommit(commit))
        }
        return ups
    }

    private static func controlChordUsage(for text: String) -> KeyUsage? {
        guard text.unicodeScalars.count == 1, let scalar = text.unicodeScalars.first else {
            return nil
        }
        switch scalar.value {
        case 0x61...0x7A: return KeyUsage.fromHID(0x04 + (scalar.value - 0x61))  // a-z
        case 0x41...0x5A: return KeyUsage.fromHID(0x04 + (scalar.value - 0x41))  // A-Z
        case 0x31...0x39: return KeyUsage.fromHID(0x1E + (scalar.value - 0x31))  // 1-9
        case 0x30: return .digit0
        case 0x0A: return .enter
        case 0x09: return .tab
        case 0x20: return .space
        case 0x2D: return .minus
        case 0x3D: return .equal
        case 0x5B: return .bracketLeft
        case 0x5D: return .bracketRight
        case 0x5C: return .backslash
        case 0x2F: return .slash
        default: return nil
        }
    }
}
