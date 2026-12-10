/// Settled output from a non-physical text input source (on-screen keyboard, dictation, IME).
public enum Typed: Equatable, Hashable, Sendable {
    case commit(String)
    case delete(before: UInt32, after: UInt32)
}

/// Composing document model backing iOS `UITextInput` (`TextEntry`).
///
/// Prefixes `composing` with a 1-code-unit virtual anchor (`" "`) in the `UITextInput`
/// coordinate space (`0..<1`) so `selectedTextRange` never sits at `beginningOfDocument` (`0`)
/// and iPadOS's out-of-process keyboard (`RTIInputSystemSession`) and third-party keyboard
/// extensions (e.g. Wispr Flow) always see non-empty `documentContextBeforeInput` / `hasText`,
/// allowing Backspace taps and hold-to-delete to reach `deleteBackward()` / `replace(_:withText:)`.
public struct OnScreenKeyboard: Sendable {
    public static let anchor = " "
    public static let anchorUTF16Length = 1

    public private(set) var composing = ""

    public init() {}

    /// Virtual document string exposed to `UITextInput`: `[0..<1)` is the anchor, `[1..<end)`
    /// is active IME/marked `composing` text.
    public var documentText: String {
        Self.anchor + composing
    }

    /// Total UTF-16 code units in `documentText` (always `>= 1`).
    public var documentUTF16Length: Int {
        Self.anchorUTF16Length + composing.utf16.count
    }

    /// Active marked text UTF-16 range inside `documentText`, or `nil` when not composing.
    public var markedUTF16Range: Range<Int>? {
        let count = composing.utf16.count
        return count == 0 ? nil : Self.anchorUTF16Length..<(Self.anchorUTF16Length + count)
    }

    /// Extracts UTF-16 slice `range` from `documentText`, returning `nil` if out of bounds.
    public func documentSubstring(in range: Range<Int>) -> String? {
        let units = Array(documentText.utf16)
        guard range.lowerBound >= 0, range.upperBound <= units.count else { return nil }
        return String(decoding: units[range], as: UTF16.self)
    }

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

    /// Replaces UTF-16 range `range` inside `composing` (0-based in `composing`) with `text`.
    public mutating func replace(_ range: Range<Int>, with text: String) -> Typed? {
        var units = Array(composing.utf16)
        guard range.lowerBound >= 0, range.upperBound <= units.count else { return nil }
        units.replaceSubrange(range, with: text.utf16)
        return insert(String(decoding: units, as: UTF16.self))
    }

    /// Replaces UTF-16 range `range` inside `documentText` (including the virtual anchor at
    /// `0..<1`), translating anchor deletion into `.delete(before: 1, after: 0)`.
    public mutating func replaceDocumentRange(_ range: Range<Int>, with text: String) -> [Typed] {
        guard range.lowerBound >= 0, range.upperBound <= documentUTF16Length else { return [] }
        let anchorLen = Self.anchorUTF16Length
        if range.isEmpty {
            // Pure insertion with zero deleted characters: never emit a spurious delete!
            guard !text.isEmpty else { return [] }
            if range.lowerBound < anchorLen {
                let combined = text + composing
                composing = ""
                return combined.isEmpty ? [] : [.commit(combined)]
            }
            let composingOffset = range.lowerBound - anchorLen
            return replace(composingOffset..<composingOffset, with: text).map { [$0] } ?? []
        }
        if range.lowerBound >= anchorLen {
            let composingRange = (range.lowerBound - anchorLen)..<(range.upperBound - anchorLen)
            return replace(composingRange, with: text).map { [$0] } ?? []
        }

        // Non-empty range overlaps the virtual anchor at `0..<anchorLen`.
        let composingEnd = max(0, range.upperBound - anchorLen)
        let composingUnits = Array(composing.utf16)
        let trailingComposing = String(
            decoding: composingUnits[min(composingEnd, composingUnits.count)...],
            as: UTF16.self)
        composing = ""

        if text.hasPrefix(Self.anchor) {
            let remainder = String(text.dropFirst(Self.anchor.count)) + trailingComposing
            return remainder.isEmpty ? [] : [.commit(remainder)]
        }

        var out: [Typed] = [.delete(before: 1, after: 0)]
        let combined = text + trailingComposing
        if !combined.isEmpty {
            out.append(.commit(combined))
        }
        return out
    }

    public mutating func dismissed() {
        composing = ""
    }
}
