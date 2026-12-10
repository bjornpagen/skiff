/// Settled output from a non-physical text input source (on-screen keyboard, dictation, IME).
public enum Typed: Equatable, Hashable, Sendable {
    case commit(String)
    case delete(before: UInt32, after: UInt32)
}

/// Rolling synthetic document model backing iOS `UITextInput` (`TextEntry`).
///
/// Exposes a mutating virtual document `cushion + history + composing` to UIKit /
/// `RTIInputSystemSession` and third-party keyboard extensions (e.g. Wispr Flow):
/// - `cushion` is `cushionCount` spaces (invariant `>= 1`, target `64`), so `hasText` is always
///   `true` and `documentContextBeforeInput` is never empty even across repeated Backspaces.
/// - `history` holds the current-line committed text (never containing newlines, which would
///   truncate `UITextDocumentProxy.documentContextBeforeInput`) so dictation and autocorrect
///   extensions can read recent context and perform `replaceDocumentRange` rewrites accurately.
/// - `composing` holds active IME marked text and is never disturbed by normalization.
/// - `Selection` can only represent a collapsed caret at the end of the document or a trailing
///   selection ending at `documentUTF16Length` (e.g. iPadOS selecting `(len-1)..<len` immediately
///   before `deleteBackward()`), making mid-document carets unrepresentable.
public struct OnScreenKeyboard: Sendable {
    public static let cushionCharacter: Character = " "
    public static let targetCushionCount = 64
    public static let idleCushionFloor = 48
    public static let lowWaterCushionCount = 16
    public static let maxIdleHistoryUTF16Length = 256
    public static let trimmedHistoryUTF16Length = 128
    public static let maxImmediateHistoryUTF16Length = 1024

    public enum Selection: Equatable, Sendable {
        case caretAtEnd
        case trailing(utf16Count: Int)
    }

    public enum NormalizationNeed: Equatable, Sendable {
        case none
        case whenIdle
        case immediate
    }

    public private(set) var cushionCount = targetCushionCount
    public private(set) var history = ""
    public private(set) var composing = ""
    public private(set) var selection = Selection.caretAtEnd
    private var needsProxySync = false

    public init() {}

    /// UTF-16 length of the settled prefix (`cushion + history`).
    public var settledUTF16Length: Int {
        cushionCount + history.utf16.count
    }

    /// Virtual document string exposed to `UITextInput`: `cushion + history + composing`.
    public var documentText: String {
        String(repeating: Self.cushionCharacter, count: cushionCount) + history + composing
    }

    /// Total UTF-16 code units in `documentText` (always `>= 1`).
    public var documentUTF16Length: Int {
        settledUTF16Length + composing.utf16.count
    }

    /// Active marked text UTF-16 range inside `documentText`, or `nil` when not composing.
    public var markedUTF16Range: Range<Int>? {
        let count = composing.utf16.count
        return count == 0 ? nil : settledUTF16Length..<(settledUTF16Length + count)
    }

    /// Current selected UTF-16 range inside `documentText`.
    public var selectedUTF16Range: Range<Int> {
        let end = documentUTF16Length
        switch selection {
        case .caretAtEnd:
            return end..<end
        case .trailing(let utf16Count):
            return max(0, end - utf16Count)..<end
        }
    }

    /// Whether `TextEntry` should asynchronously normalize via `inputDelegate` outside `UITextInput`
    /// callbacks. Always `.none` while IME composition is active.
    public var normalizationNeed: NormalizationNeed {
        guard composing.isEmpty else { return .none }
        if needsProxySync
            || cushionCount <= Self.lowWaterCushionCount
            || history.utf16.count > Self.maxImmediateHistoryUTF16Length
        {
            return .immediate
        }
        if cushionCount < Self.idleCushionFloor
            || history.utf16.count > Self.maxIdleHistoryUTF16Length
            || selection != .caretAtEnd
        {
            return .whenIdle
        }
        return .none
    }

    /// Extracts UTF-16 slice `range` from `documentText`, returning `nil` if out of bounds.
    public func documentSubstring(in range: Range<Int>) -> String? {
        let units = Array(documentText.utf16)
        guard range.lowerBound >= 0,
            range.lowerBound <= range.upperBound,
            range.upperBound <= units.count
        else { return nil }
        return String(decoding: units[range], as: UTF16.self)
    }

    /// Records a selection requested by UIKit / the keyboard system.
    ///
    /// Preserves `.caretAtEnd` and trailing selections ending at `documentUTF16Length` (such as
    /// iPadOS selecting `(len-1)..<len` immediately before `deleteBackward()`); clamps any
    /// mid-document or out-of-bounds selection back to `.caretAtEnd` and flags async proxy sync.
    public mutating func selectDocumentRange(_ range: Range<Int>?) {
        guard let range else {
            selection = .caretAtEnd
            return
        }
        let end = documentUTF16Length
        guard range.lowerBound >= 0,
            range.lowerBound <= range.upperBound,
            range.upperBound <= end
        else {
            selection = .caretAtEnd
            needsProxySync = true
            return
        }
        if range.isEmpty {
            selection = .caretAtEnd
            if range.lowerBound != end {
                needsProxySync = true
            }
        } else if range.upperBound == end {
            selection = .trailing(utf16Count: range.count)
        } else {
            selection = .caretAtEnd
            needsProxySync = true
        }
    }

    /// Refills `cushionCount` to `targetCushionCount`, trims oversized `history`, and resets
    /// `selection` to `.caretAtEnd`. Must only be called asynchronously outside `UITextInput`
    /// callbacks wrapped in `inputDelegate` change notifications.
    @discardableResult
    public mutating func normalize() -> Bool {
        guard normalizationNeed != .none else { return false }
        cushionCount = Self.targetCushionCount
        if history.utf16.count > Self.maxIdleHistoryUTF16Length {
            history = Self.trimHistorySuffix(
                history, maxUTF16Length: Self.trimmedHistoryUTF16Length)
        }
        selection = .caretAtEnd
        needsProxySync = false
        return true
    }

    public mutating func insert(_ text: String) -> [Typed] {
        if !composing.isEmpty {
            composing = ""
            selection = .caretAtEnd
            guard !text.isEmpty else { return [] }
            appendHistory(text)
            return [.commit(text)]
        }
        switch selection {
        case .caretAtEnd:
            guard !text.isEmpty else { return [] }
            appendHistory(text)
            return [.commit(text)]
        case .trailing(let utf16Count):
            let end = documentUTF16Length
            return replaceDocumentRange(max(0, end - utf16Count)..<end, with: text)
        }
    }

    public mutating func deleteBackward() -> [Typed] {
        if !composing.isEmpty {
            composing.removeLast()
            selection = .caretAtEnd
            return []
        }
        switch selection {
        case .caretAtEnd:
            if !history.isEmpty {
                history.removeLast()
            } else if cushionCount > 1 {
                cushionCount -= 1
            }
            return [.delete(before: 1, after: 0)]
        case .trailing(let utf16Count):
            let end = documentUTF16Length
            return replaceDocumentRange(max(0, end - utf16Count)..<end, with: "")
        }
    }

    public mutating func compose(_ text: String) {
        composing = text
        selection = .caretAtEnd
    }

    public mutating func settle() -> [Typed] {
        let text = composing
        composing = ""
        selection = .caretAtEnd
        guard !text.isEmpty else { return [] }
        appendHistory(text)
        return [.commit(text)]
    }

    /// Replaces UTF-16 range `range` inside `composing` (0-based in `composing`) with `text`.
    public mutating func replace(_ range: Range<Int>, with text: String) -> [Typed] {
        var units = Array(composing.utf16)
        guard range.lowerBound >= 0,
            range.lowerBound <= range.upperBound,
            range.upperBound <= units.count
        else { return [] }
        units.replaceSubrange(range, with: text.utf16)
        let combined = String(decoding: units, as: UTF16.self)
        composing = ""
        selection = .caretAtEnd
        guard !combined.isEmpty else { return [] }
        appendHistory(combined)
        return [.commit(combined)]
    }

    /// Replaces UTF-16 range `range` inside `documentText` (`cushion + history + composing`),
    /// preserving any common prefix against `history`/`cushion` and clamping pure virtual-cushion
    /// deletions (such as OS hold-to-delete acceleration over synthetic spaces) to 1 remote delete.
    public mutating func replaceDocumentRange(_ range: Range<Int>, with text: String) -> [Typed] {
        guard range.lowerBound >= 0,
            range.lowerBound <= range.upperBound,
            range.upperBound <= documentUTF16Length
        else { return [] }

        selection = .caretAtEnd
        let cushionEnd = cushionCount
        let settledEnd = settledUTF16Length

        if range.isEmpty {
            guard !text.isEmpty else { return [] }
            if range.lowerBound >= settledEnd {
                let composingOffset = range.lowerBound - settledEnd
                return replace(composingOffset..<composingOffset, with: text)
            }
            let combined = text + composing
            composing = ""
            needsProxySync = true
            guard !combined.isEmpty else { return [] }
            appendHistory(combined)
            return [.commit(combined)]
        }

        if range.lowerBound >= settledEnd {
            let composingRange = (range.lowerBound - settledEnd)..<(range.upperBound - settledEnd)
            return replace(composingRange, with: text)
        }

        let composingUnits = Array(composing.utf16)
        let composingEnd = min(composingUnits.count, max(0, range.upperBound - settledEnd))
        let trailingComposing = String(
            decoding: composingUnits[composingEnd...],
            as: UTF16.self)
        composing = ""

        let cushionFrom = min(cushionEnd, range.lowerBound)
        let cushionTo = min(cushionEnd, range.upperBound)
        let cushionDeleted = cushionTo - cushionFrom

        let historyUnits = Array(history.utf16)
        let historyFrom = max(0, range.lowerBound - cushionEnd)
        let historyTo = min(historyUnits.count, max(0, range.upperBound - cushionEnd))
        let historyPrefix = String(decoding: historyUnits[0..<historyFrom], as: UTF16.self)
        let historyReplaced = String(
            decoding: historyUnits[historyFrom..<historyTo], as: UTF16.self)
        let historySuffix = String(
            decoding: historyUnits[historyTo..<historyUnits.count], as: UTF16.self)

        let cushionReplaced = String(repeating: Self.cushionCharacter, count: cushionDeleted)
        let oldTail = cushionReplaced + historyReplaced + historySuffix
        let newTail = text + historySuffix + trailingComposing

        let commonPrefix = Self.commonCharacterPrefixCount(oldTail, newTail)
        let preservedCushion = min(commonPrefix, cushionDeleted)
        let unmatchedCushion = cushionDeleted - preservedCushion
        let oldHistoryChars = historyReplaced.count + historySuffix.count
        let preservedHistory = max(0, commonPrefix - cushionDeleted)
        let unmatchedHistory = oldHistoryChars - preservedHistory
        let textToCommit = String(newTail.dropFirst(commonPrefix))

        let remoteDeletes: Int
        if unmatchedHistory > 0 {
            remoteDeletes = unmatchedHistory
        } else if unmatchedCushion > 0 {
            // Pure synthetic-cushion deletion (e.g. Backspace when history is empty, or OS
            // word-delete spanning fake spaces): emit at most 1 remote backward delete.
            remoteDeletes = 1
        } else {
            remoteDeletes = 0
        }

        if unmatchedCushion > 0 {
            if unmatchedHistory == 0 {
                if cushionCount > 1 {
                    cushionCount -= 1
                }
                if unmatchedCushion > 1 {
                    needsProxySync = true
                }
            } else {
                cushionCount = max(1, cushionCount - unmatchedCushion)
                needsProxySync = true
            }
        }

        let newHistoryTail = String(newTail.dropFirst(preservedCushion))
        setHistory(historyPrefix + newHistoryTail)

        var out: [Typed] = []
        if remoteDeletes > 0 {
            out.append(.delete(before: UInt32(remoteDeletes), after: 0))
        }
        if !textToCommit.isEmpty {
            out.append(.commit(textToCommit))
        }
        return out
    }

    public mutating func dismissed() {
        cushionCount = Self.targetCushionCount
        history = ""
        composing = ""
        selection = .caretAtEnd
        needsProxySync = false
    }

    private mutating func appendHistory(_ text: String) {
        setHistory(history + text)
    }

    private mutating func setHistory(_ raw: String) {
        if let lastBreak = raw.lastIndex(where: \.isNewline) {
            history = String(raw[raw.index(after: lastBreak)...])
            needsProxySync = true
        } else {
            history = raw
        }
    }

    private static func commonCharacterPrefixCount(_ lhs: String, _ rhs: String) -> Int {
        var count = 0
        var li = lhs.startIndex
        var ri = rhs.startIndex
        while li < lhs.endIndex, ri < rhs.endIndex, lhs[li] == rhs[ri] {
            count += 1
            li = lhs.index(after: li)
            ri = rhs.index(after: ri)
        }
        return count
    }

    private static func trimHistorySuffix(_ text: String, maxUTF16Length: Int) -> String {
        guard text.utf16.count > maxUTF16Length else { return text }
        var keptUTF16 = 0
        var startIndex = text.endIndex
        while startIndex > text.startIndex {
            let prev = text.index(before: startIndex)
            let charLen = text[prev..<startIndex].utf16.count
            if keptUTF16 + charLen > maxUTF16Length {
                break
            }
            keptUTF16 += charLen
            startIndex = prev
        }
        return String(text[startIndex...])
    }
}
