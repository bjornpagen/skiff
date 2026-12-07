// What a keyboard that types text types into: the on-screen keyboard, the system's or one
// the person installed (a dictation keyboard), and an input method. It is a view of no
// size inside the screen that is the first responder while the person wants the keyboard,
// and it decides nothing: what its edits type is Voxl's (`OnScreenKeyboard`), and what that
// says is the screen's keyboard's (`DeviceKeyboard`).
//
// It is a `UITextInput` and not a `UIKeyInput` alone because Apple's documentation of
// `UIKeyInput` says a responder that adopts only it is offered "only a small subset of the
// available keyboards and languages". Its document is what is being composed and nothing
// else, as the page's hidden textarea is emptied after every edit: the viewer does not know
// what the desktop holds where the keyboard types, and says nothing of it. (The system
// keeps its own account of what a keyboard inserted: a keyboard extension that asked for
// the text before the insertion point was given what it had inserted itself.) The insertion
// point is the document's end, and stays there whatever it is set to.
//
// A hardware key never arrives here as text: the screen's key command for a held key takes
// the key before the system types it (`ScreenView.keyCommands`), and its presses pass
// through this view to the screen.
//
// **It has run in the simulator only.** The system's on-screen keyboard typed into it, and
// so did a keyboard extension made for the trial, through its text document proxy: a
// phrase with characters past ASCII and a newline, and deletions, all of which reached the
// desktop, and it was told the traits below. No dictation, no input method and no keyboard
// a person uses has typed into it; the on-screen delete key held was not seen to repeat,
// which a UI test's press does not make it do in any view.
#if canImport(UIKit)
    import UIKit
    import Voxl

    @MainActor
    final class TextEntry: UIView, UITextInput {
        /// A place in the document, in UTF-16 code units from its beginning.
        private final class Position: UITextPosition {
            let offset: Int

            init(_ offset: Int) {
                self.offset = offset
            }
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
        /// Told when this becomes the first responder, and when it no longer is.
        private let firstResponder: (Bool) -> Void

        init(type: @escaping (Typed) -> Void, firstResponder: @escaping (Bool) -> Void) {
            self.type = type
            self.firstResponder = firstResponder
            super.init(frame: .zero)
            // No bar of the system's shortcuts over the desktop when a hardware keyboard
            // is attached.
            inputAssistantItem.leadingBarButtonGroups = []
            inputAssistantItem.trailingBarButtonGroups = []
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a text entry is made by its screen")
        }

        override var canBecomeFirstResponder: Bool { true }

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

        // MARK: What is typed

        /// The desktop may hold text to delete, and the viewer cannot know: a keyboard
        /// that asks is told there is some, so its delete key is never dead.
        var hasText: Bool { true }

        func insertText(_ text: String) {
            type(keyboard.insert(text))
        }

        func deleteBackward() {
            if let typed = keyboard.deleteBackward() { type(typed) }
        }

        // A terminal gets exactly what was typed or said: the system corrects, completes
        // and replaces nothing.
        var autocorrectionType = UITextAutocorrectionType.no
        var autocapitalizationType = UITextAutocapitalizationType.none
        var spellCheckingType = UITextSpellCheckingType.no
        var smartQuotesType = UITextSmartQuotesType.no
        var smartDashesType = UITextSmartDashesType.no
        var smartInsertDeleteType = UITextSmartInsertDeleteType.no
        var inlinePredictionType = UITextInlinePredictionType.no

        // MARK: The document: what is being composed

        private var length: Int { keyboard.composing.utf16.count }

        /// A position's place in the document. The system gives back the positions this
        /// view gave it; one of another kind is not a place in this document.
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
            type(keyboard.replace(span, with: text))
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
            type(keyboard.settle())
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

        /// The document is one line, laid out from its beginning to its end.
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

        func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {}

        // The document is drawn nowhere: all of it is where this view is.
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
