#if canImport(UIKit)
    import UIKit
    import Voxl

    @MainActor
    final class TextEntry: UIView, UITextInput {
        private final class Position: UITextPosition {
            let offset: Int
            init(_ offset: Int) { self.offset = offset }
        }

        private final class Span: UITextRange {
            let from: Int
            let to: Int
            init(_ from: Int, _ to: Int) {
                self.from = from
                self.to = to
            }
            override var start: UITextPosition { Position(from) }
            override var end: UITextPosition { Position(to) }
            override var isEmpty: Bool { from == to }
        }

        private var keyboard = OnScreenKeyboard()
        private let type: (Typed) -> Void
        private let firstResponder: (Bool) -> Void

        init(type: @escaping (Typed) -> Void, firstResponder: @escaping (Bool) -> Void) {
            self.type = type
            self.firstResponder = firstResponder
            super.init(frame: .zero)
            inputAssistantItem.leadingBarButtonGroups = []
            inputAssistantItem.trailingBarButtonGroups = []
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a text entry is made by its screen")
        }

        override var canBecomeFirstResponder: Bool { true }

        override var editingInteractionConfiguration: UIEditingInteractionConfiguration { .none }

        @discardableResult
        override func becomeFirstResponder() -> Bool {
            let became = super.becomeFirstResponder()
            if became { firstResponder(true) }
            return became
        }

        override func resignFirstResponder() -> Bool {
            let resigned = super.resignFirstResponder()
            if resigned {
                keyboard.dismissed()
                firstResponder(false)
            }
            return resigned
        }

        var hasText: Bool { true }

        func insertText(_ text: String) {
            if let typed = keyboard.insert(text) { type(typed) }
        }

        func deleteBackward() {
            if let typed = keyboard.deleteBackward() { type(typed) }
        }

        var autocorrectionType = UITextAutocorrectionType.no
        var autocapitalizationType = UITextAutocapitalizationType.none
        var spellCheckingType = UITextSpellCheckingType.no
        var smartQuotesType = UITextSmartQuotesType.no
        var smartDashesType = UITextSmartDashesType.no
        var smartInsertDeleteType = UITextSmartInsertDeleteType.no
        var inlinePredictionType = UITextInlinePredictionType.no

        private var length: Int { keyboard.composing.utf16.count }

        private func offset(of position: UITextPosition) -> Int {
            guard let position = position as? Position else {
                preconditionFailure("a position of another document: \(position)")
            }
            return position.offset
        }

        private func span(of range: UITextRange) -> Range<Int> {
            guard let span = range as? Span else {
                preconditionFailure("a range of another document: \(range)")
            }
            return span.from..<span.to
        }

        func text(in range: UITextRange) -> String? {
            let units = Array(keyboard.composing.utf16)
            let span = span(of: range)
            guard span.upperBound <= units.count else { return nil }
            return String(decoding: units[span], as: UTF16.self)
        }

        func replace(_ range: UITextRange, withText text: String) {
            let span = span(of: range)
            guard span.upperBound <= length else { return }
            if let typed = keyboard.replace(span, with: text) { type(typed) }
        }

        var selectedTextRange: UITextRange? {
            get { Span(length, length) }
            set {}
        }

        var markedTextRange: UITextRange? { length == 0 ? nil : Span(0, length) }
        var markedTextStyle: [NSAttributedString.Key: Any]?

        func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
            keyboard.compose(markedText ?? "")
        }

        func unmarkText() {
            if let typed = keyboard.settle() { type(typed) }
        }

        var beginningOfDocument: UITextPosition { Position(0) }
        var endOfDocument: UITextPosition { Position(length) }

        func textRange(from fromPosition: UITextPosition, to toPosition: UITextPosition)
            -> UITextRange?
        {
            let (from, to) = (offset(of: fromPosition), offset(of: toPosition))
            return Span(min(from, to), max(from, to))
        }

        func position(from position: UITextPosition, offset: Int) -> UITextPosition? {
            let at = self.offset(of: position) + offset
            return (0...length).contains(at) ? Position(at) : nil
        }

        private func forward(_ direction: UITextLayoutDirection) -> Bool {
            switch direction {
            case .right, .down: true
            case .left, .up: false
            @unknown default: true
            }
        }

        func position(
            from position: UITextPosition, in direction: UITextLayoutDirection, offset: Int
        ) -> UITextPosition? {
            self.position(from: position, offset: forward(direction) ? offset : -offset)
        }

        func compare(_ position: UITextPosition, to other: UITextPosition) -> ComparisonResult {
            let (one, two) = (offset(of: position), offset(of: other))
            return one < two ? .orderedAscending : one > two ? .orderedDescending : .orderedSame
        }

        func offset(from: UITextPosition, to toPosition: UITextPosition) -> Int {
            offset(of: toPosition) - offset(of: from)
        }

        weak var inputDelegate: (any UITextInputDelegate)?
        lazy var tokenizer: any UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)

        func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection)
            -> UITextPosition?
        {
            forward(direction) ? range.end : range.start
        }

        func characterRange(
            byExtending position: UITextPosition, in direction: UITextLayoutDirection
        ) -> UITextRange? {
            let at = offset(of: position)
            return forward(direction) ? Span(at, length) : Span(0, at)
        }

        func baseWritingDirection(
            for position: UITextPosition, in direction: UITextStorageDirection
        ) -> NSWritingDirection {
            .natural
        }

        func setBaseWritingDirection(
            _ writingDirection: NSWritingDirection, for range: UITextRange
        ) {}

        func firstRect(for range: UITextRange) -> CGRect { bounds }
        func caretRect(for position: UITextPosition) -> CGRect { bounds }
        func selectionRects(for range: UITextRange) -> [UITextSelectionRect] { [] }
        func closestPosition(to point: CGPoint) -> UITextPosition? { endOfDocument }

        func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? {
            range.end
        }

        func characterRange(at point: CGPoint) -> UITextRange? { nil }
    }
#endif
