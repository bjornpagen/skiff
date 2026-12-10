#if canImport(UIKit)
    import Skiff
    import UIKit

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

        private func mutateDocument(_ body: () -> Void) {
            inputDelegate?.textWillChange(self)
            inputDelegate?.selectionWillChange(self)
            body()
            inputDelegate?.selectionDidChange(self)
            inputDelegate?.textDidChange(self)
        }

        func insertText(_ text: String) {
            var produced: Typed?
            mutateDocument {
                produced = keyboard.insert(text)
            }
            if let typed = produced { type(typed) }
        }

        func deleteBackward() {
            var produced: Typed?
            mutateDocument {
                produced = keyboard.deleteBackward()
            }
            if let typed = produced { type(typed) }
        }

        var autocorrectionType = UITextAutocorrectionType.no
        var autocapitalizationType = UITextAutocapitalizationType.none
        var spellCheckingType = UITextSpellCheckingType.no
        var smartQuotesType = UITextSmartQuotesType.no
        var smartDashesType = UITextSmartDashesType.no
        var smartInsertDeleteType = UITextSmartInsertDeleteType.no
        var inlinePredictionType = UITextInlinePredictionType.no

        private var length: Int { keyboard.documentUTF16Length }

        private func offset(of position: UITextPosition) -> Int? {
            (position as? Position)?.offset
        }

        private func span(of range: UITextRange) -> Range<Int>? {
            guard let span = range as? Span,
                span.from >= 0,
                span.to >= span.from,
                span.to <= length
            else { return nil }
            return span.from..<span.to
        }

        func text(in range: UITextRange) -> String? {
            guard let span = span(of: range) else { return nil }
            return keyboard.documentSubstring(in: span)
        }

        func replace(_ range: UITextRange, withText text: String) {
            guard let span = span(of: range) else { return }
            var produced: [Typed] = []
            mutateDocument {
                produced = keyboard.replaceDocumentRange(span, with: text)
            }
            for typed in produced {
                type(typed)
            }
        }

        var selectedTextRange: UITextRange? {
            get { Span(length, length) }
            set {}
        }

        var markedTextRange: UITextRange? {
            keyboard.markedUTF16Range.map { Span($0.lowerBound, $0.upperBound) }
        }
        var markedTextStyle: [NSAttributedString.Key: Any]?

        func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
            mutateDocument {
                keyboard.compose(markedText ?? "")
            }
        }

        func unmarkText() {
            var produced: Typed?
            mutateDocument {
                produced = keyboard.settle()
            }
            if let typed = produced { type(typed) }
        }

        var beginningOfDocument: UITextPosition { Position(0) }
        var endOfDocument: UITextPosition { Position(length) }

        func textRange(from fromPosition: UITextPosition, to toPosition: UITextPosition)
            -> UITextRange?
        {
            guard let from = offset(of: fromPosition), let to = offset(of: toPosition) else {
                return nil
            }
            return Span(min(from, to), max(from, to))
        }

        func position(from position: UITextPosition, offset: Int) -> UITextPosition? {
            guard let base = self.offset(of: position) else { return nil }
            let at = base + offset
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
            guard let one = offset(of: position), let two = offset(of: other) else {
                return .orderedSame
            }
            return one < two ? .orderedAscending : one > two ? .orderedDescending : .orderedSame
        }

        func offset(from: UITextPosition, to toPosition: UITextPosition) -> Int {
            guard let start = offset(of: from), let end = offset(of: toPosition) else { return 0 }
            return end - start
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
            guard let at = offset(of: position) else { return nil }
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
