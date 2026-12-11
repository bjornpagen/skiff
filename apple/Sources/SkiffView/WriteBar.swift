// Ergonomic floating Liquid-Glass Write Pad for native Apple Pencil Scribble aimed at terminal
// sessions such as Claude Code CLI.
//
// Zero Send button: Squeeze Pencil Pro to open, write & scratch-out naturally with Apple Pencil
// Scribble, then Squeeze again to send (+ Enter) and close (or Squeeze while empty / tap ✕ to
// close without sending). Floats comfortably up from the bottom edge leaving palm-resting room
// below, and drags vertically via its top grab handle.
#if canImport(UIKit)
    import UIKit

    @MainActor
    final class WriteBar: UIVisualEffectView, UITextViewDelegate, UIScribbleInteractionDelegate {
        static let maxWidth: CGFloat = 640
        private static let headerHeight: CGFloat = 44
        private static let minTextHeight: CGFloat = 112
        private static let maxTextHeight: CGFloat = 180
        private static let cornerRadius: CGFloat = 24
        private static let scribbleFlushGrace: Duration = .milliseconds(350)

        private final class NoScribbleView: UIView, UIScribbleInteractionDelegate {
            override init(frame: CGRect) {
                super.init(frame: frame)
                addInteraction(UIScribbleInteraction(delegate: self))
            }

            @available(*, unavailable)
            required init?(coder: NSCoder) {
                fatalError("NoScribbleView is constructed programmatically")
            }

            func scribbleInteraction(
                _ interaction: UIScribbleInteraction,
                shouldBeginAt location: CGPoint
            ) -> Bool {
                false
            }
        }

        private final class NoScribbleButton: UIButton, UIScribbleInteractionDelegate {
            override init(frame: CGRect) {
                super.init(frame: frame)
                addInteraction(UIScribbleInteraction(delegate: self))
            }

            @available(*, unavailable)
            required init?(coder: NSCoder) {
                fatalError("NoScribbleButton is constructed programmatically")
            }

            func scribbleInteraction(
                _ interaction: UIScribbleInteraction,
                shouldBeginAt location: CGPoint
            ) -> Bool {
                false
            }
        }

        private final class PromptTextView: UITextView {
            var onSendShortcut: (() -> Void)?
            var onDismissShortcut: (() -> Void)?

            override var keyCommands: [UIKeyCommand]? {
                let send = UIKeyCommand(
                    input: "\r",
                    modifierFlags: .command,
                    action: #selector(handleSendCommand))
                send.wantsPriorityOverSystemBehavior = true
                return [send]
            }

            @objc private func handleSendCommand() {
                onSendShortcut?()
            }

            override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
                for press in presses {
                    guard let key = press.key else { continue }
                    if key.keyCode == .keyboardReturnOrEnter,
                        key.modifierFlags.intersection([.shift, .control, .alternate, .command])
                            .isEmpty
                    {
                        onSendShortcut?()
                        return
                    }
                    if key.keyCode == .keyboardEscape, key.modifierFlags.isEmpty {
                        onDismissShortcut?()
                        return
                    }
                }
                super.pressesBegan(presses, with: event)
            }
        }

        private let headerView = NoScribbleView()
        private let hintLabel = UILabel()
        private let grabHandle = UIView()
        private let separator = UIView()
        private let textView = PromptTextView()
        private let placeholderLabel = UILabel()
        private let dismissButton = NoScribbleButton(configuration: .plain())
        private var textHeightConstraint: NSLayoutConstraint?

        private var isScribbleWriting = false
        private var lastScribbleFinish: ContinuousClock.Instant?
        private var pendingFlushTask: Task<Void, Never>?

        private enum FlushOutcome {
            case empty
            case delivered
            case deferred
        }

        private let onSend: (String) -> Bool
        private let onDismiss: () -> Void
        private let onDragDelta: (CGFloat) -> Void

        var isEditing: Bool {
            textView.isFirstResponder
        }

        private var hasSendableText: Bool {
            !(textView.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }

        init(
            onSend: @escaping (String) -> Bool,
            onDismiss: @escaping () -> Void,
            onDragDelta: @escaping (CGFloat) -> Void = { _ in }
        ) {
            self.onSend = onSend
            self.onDismiss = onDismiss
            self.onDragDelta = onDragDelta
            let glass = UIGlassEffect()
            glass.isInteractive = true
            super.init(effect: glass)

            layer.cornerRadius = Self.cornerRadius
            layer.cornerCurve = .continuous
            clipsToBounds = true

            configureHeader()
            configureTextView()
            configureDismissButton()
            installLayout()
            updateHeightAndHints()
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("WriteBar is constructed programmatically")
        }

        isolated deinit {
            pendingFlushTask?.cancel()
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            updateTextHeight()
        }

        /// Ends any active first-responder editing while preserving draft text.
        func finishEditing() {
            pendingFlushTask?.cancel()
            pendingFlushTask = nil
            if textView.isFirstResponder {
                textView.resignFirstResponder()
            }
        }

        /// Apple Pencil Pro Squeeze while the Write Pad is visible:
        /// - If text is present (or Scribble just finished a stroke): flush & send (+ Enter) and close.
        /// - If the buffer is empty: close cleanly.
        func handleSqueeze() {
            pendingFlushTask?.cancel()
            pendingFlushTask = nil

            let mayHavePendingScribble = hasRecentScribbleActivity()
            if textView.markedTextRange != nil {
                textView.unmarkText()
            }
            if textView.isFirstResponder {
                textView.resignFirstResponder()
            }

            switch flushAndDeliverIfNonEmpty() {
            case .delivered, .deferred:
                return
            case .empty:
                break
            }

            if mayHavePendingScribble {
                // User squeezed immediately after lifting the Pencil from the last word; give
                // iPadOS Scribble one short async turn to commit recognized text before deciding.
                pendingFlushTask = Task { @MainActor [weak self] in
                    try? await Task.sleep(for: .milliseconds(100))
                    guard !Task.isCancelled, let self else { return }
                    self.pendingFlushTask = nil
                    if case .empty = self.flushAndDeliverIfNonEmpty() {
                        self.dismissTapped()
                    }
                }
                return
            }

            dismissTapped()
        }

        // MARK: Configuration

        private func configureHeader() {
            headerView.backgroundColor = .clear
            headerView.translatesAutoresizingMaskIntoConstraints = false

            let pan = UIPanGestureRecognizer(target: self, action: #selector(headerDragged(_:)))
            pan.allowedTouchTypes = [
                NSNumber(value: UITouch.TouchType.direct.rawValue),
                NSNumber(value: UITouch.TouchType.pencil.rawValue),
            ]
            headerView.addGestureRecognizer(pan)

            hintLabel.font = .systemFont(ofSize: 13, weight: .medium)
            hintLabel.isUserInteractionEnabled = false
            hintLabel.translatesAutoresizingMaskIntoConstraints = false

            grabHandle.backgroundColor = .tertiaryLabel
            grabHandle.layer.cornerRadius = 2.25
            grabHandle.isUserInteractionEnabled = false
            grabHandle.translatesAutoresizingMaskIntoConstraints = false

            separator.backgroundColor = .separator.withAlphaComponent(0.35)
            separator.isUserInteractionEnabled = false
            separator.translatesAutoresizingMaskIntoConstraints = false
        }

        private func configureTextView() {
            let bodyFont = UIFont.preferredFont(forTextStyle: .body)
            textView.backgroundColor = .clear
            textView.isEditable = true
            textView.isSelectable = true
            textView.isScrollEnabled = false
            textView.font = bodyFont
            textView.adjustsFontForContentSizeCategory = true
            textView.textColor = .label
            textView.textContainerInset = UIEdgeInsets(top: 12, left: 16, bottom: 16, right: 16)
            textView.textContainer.lineFragmentPadding = 0
            textView.autocorrectionType = .no
            textView.autocapitalizationType = .none
            textView.spellCheckingType = .no
            textView.smartQuotesType = .no
            textView.smartDashesType = .no
            textView.smartInsertDeleteType = .no
            textView.inlinePredictionType = .no
            textView.returnKeyType = .default
            textView.delegate = self
            textView.accessibilityLabel = "Write terminal prompt"
            textView.translatesAutoresizingMaskIntoConstraints = false
            textView.addInteraction(UIScribbleInteraction(delegate: self))
            textView.onSendShortcut = { [weak self] in self?.submitIfNonEmpty() }
            textView.onDismissShortcut = { [weak self] in self?.dismissTapped() }

            placeholderLabel.text = "Write with Apple Pencil…"
            placeholderLabel.font = bodyFont
            placeholderLabel.adjustsFontForContentSizeCategory = true
            placeholderLabel.textColor = .placeholderText
            placeholderLabel.isUserInteractionEnabled = false
            placeholderLabel.translatesAutoresizingMaskIntoConstraints = false
        }

        private func configureDismissButton() {
            var dismissConfig = UIButton.Configuration.plain()
            dismissConfig.image = UIImage(
                systemName: "xmark",
                withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
            dismissConfig.baseForegroundColor = .secondaryLabel
            dismissConfig.contentInsets = .zero
            dismissButton.configuration = dismissConfig
            dismissButton.accessibilityLabel = "Close write pad"
            dismissButton.translatesAutoresizingMaskIntoConstraints = false
            dismissButton.addAction(
                UIAction { [weak self] _ in self?.dismissTapped() },
                for: .touchUpInside)
        }

        private func installLayout() {
            contentView.addSubview(headerView)
            contentView.addSubview(separator)
            contentView.addSubview(textView)
            contentView.addSubview(placeholderLabel)

            headerView.addSubview(hintLabel)
            headerView.addSubview(grabHandle)
            headerView.addSubview(dismissButton)

            let heightConstraint = textView.heightAnchor.constraint(
                equalToConstant: Self.minTextHeight)
            textHeightConstraint = heightConstraint

            NSLayoutConstraint.activate([
                headerView.topAnchor.constraint(equalTo: contentView.topAnchor),
                headerView.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
                headerView.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
                headerView.heightAnchor.constraint(equalToConstant: Self.headerHeight),

                hintLabel.leadingAnchor.constraint(equalTo: headerView.leadingAnchor, constant: 16),
                hintLabel.centerYAnchor.constraint(equalTo: headerView.centerYAnchor),
                hintLabel.trailingAnchor.constraint(
                    lessThanOrEqualTo: grabHandle.leadingAnchor, constant: -10),

                grabHandle.centerXAnchor.constraint(equalTo: headerView.centerXAnchor),
                grabHandle.centerYAnchor.constraint(equalTo: headerView.centerYAnchor),
                grabHandle.widthAnchor.constraint(equalToConstant: 36),
                grabHandle.heightAnchor.constraint(equalToConstant: 4.5),

                dismissButton.trailingAnchor.constraint(
                    equalTo: headerView.trailingAnchor, constant: -4),
                dismissButton.centerYAnchor.constraint(equalTo: headerView.centerYAnchor),
                dismissButton.widthAnchor.constraint(equalToConstant: 44),
                dismissButton.heightAnchor.constraint(equalToConstant: 44),

                separator.topAnchor.constraint(equalTo: headerView.bottomAnchor),
                separator.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
                separator.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
                separator.heightAnchor.constraint(equalToConstant: 0.5),

                textView.topAnchor.constraint(equalTo: separator.bottomAnchor),
                textView.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
                textView.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
                textView.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
                heightConstraint,

                placeholderLabel.topAnchor.constraint(equalTo: textView.topAnchor, constant: 12),
                placeholderLabel.leadingAnchor.constraint(
                    equalTo: textView.leadingAnchor, constant: 16),
                placeholderLabel.trailingAnchor.constraint(
                    lessThanOrEqualTo: textView.trailingAnchor, constant: -16),
            ])
        }

        // MARK: Header drag

        @objc private func headerDragged(_ pan: UIPanGestureRecognizer) {
            guard pan.state == .changed || pan.state == .ended else { return }
            let delta = pan.translation(in: superview)
            pan.setTranslation(.zero, in: superview)
            if delta.y != 0 {
                onDragDelta(delta.y)
            }
        }

        // MARK: UIScribbleInteractionDelegate (on textView)

        func scribbleInteractionWillBeginWriting(_ interaction: UIScribbleInteraction) {
            isScribbleWriting = true
            updateHeightAndHints()
        }

        func scribbleInteractionDidFinishWriting(_ interaction: UIScribbleInteraction) {
            isScribbleWriting = false
            lastScribbleFinish = ContinuousClock.now
            updateHeightAndHints()
        }

        // MARK: UITextViewDelegate & actions

        func textViewDidChange(_ textView: UITextView) {
            updateHeightAndHints()
        }

        private func updateHeightAndHints() {
            let empty = (textView.text ?? "").isEmpty
            let readyToSend = hasSendableText || isScribbleWriting
            placeholderLabel.isHidden = !empty || isScribbleWriting
            hintLabel.text = readyToSend ? "Squeeze to send ↵" : "Squeeze to close"
            hintLabel.textColor = readyToSend ? .tintColor : .secondaryLabel
            updateTextHeight()
        }

        private func updateTextHeight() {
            let width = textView.bounds.width
            guard width > 0 else { return }
            let fitting = textView.sizeThatFits(
                CGSize(width: width, height: .greatestFiniteMagnitude)
            ).height
            let target = min(Self.maxTextHeight, max(Self.minTextHeight, ceil(fitting)))
            if let constraint = textHeightConstraint, abs(constraint.constant - target) > 0.5 {
                constraint.constant = target
            }
            let shouldScroll = fitting > Self.maxTextHeight
            if textView.isScrollEnabled != shouldScroll {
                textView.isScrollEnabled = shouldScroll
            }
        }

        private func hasRecentScribbleActivity() -> Bool {
            if isScribbleWriting { return true }
            if let last = lastScribbleFinish,
                ContinuousClock.now - last < Self.scribbleFlushGrace
            {
                return true
            }
            return false
        }

        private func submitIfNonEmpty() {
            pendingFlushTask?.cancel()
            pendingFlushTask = nil
            if textView.markedTextRange != nil {
                textView.unmarkText()
            }
            if textView.isFirstResponder {
                textView.resignFirstResponder()
            }
            _ = flushAndDeliverIfNonEmpty()
        }

        @discardableResult
        private func flushAndDeliverIfNonEmpty() -> FlushOutcome {
            let raw = textView.text ?? ""
            guard !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                updateHeightAndHints()
                return .empty
            }
            guard onSend(raw) else {
                updateHeightAndHints()
                return .deferred
            }
            textView.text = ""
            isScribbleWriting = false
            lastScribbleFinish = nil
            updateHeightAndHints()
            return .delivered
        }

        private func dismissTapped() {
            finishEditing()
            onDismiss()
        }
    }
#endif
