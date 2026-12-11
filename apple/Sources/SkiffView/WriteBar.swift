// Compact floating Liquid-Glass prompt bar for native Apple Pencil Scribble (and optional
// finger editing / dictation) aimed at terminal sessions such as Claude Code CLI.
//
// Deliberately avoids calling `becomeFirstResponder()` when opened so Apple Pencil Scribble
// engages directly on the `UITextView` without popping up the full-width iPadOS software keyboard.
#if canImport(UIKit)
    import UIKit

    @MainActor
    final class WriteBar: UIVisualEffectView, UITextViewDelegate {
        static let maxWidth: CGFloat = 640
        private static let minTextHeight: CGFloat = 42
        private static let maxTextHeight: CGFloat = 120
        private static let cornerRadius: CGFloat = 24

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

        private let textView = PromptTextView()
        private let placeholderLabel = UILabel()
        private let sendButton = UIButton(configuration: .plain())
        private let dismissButton = UIButton(configuration: .plain())
        private var textHeightConstraint: NSLayoutConstraint?

        private let onSend: (String) -> Void
        private let onDismiss: () -> Void

        var isEditing: Bool {
            textView.isFirstResponder
        }

        private var hasSendableText: Bool {
            !(textView.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }

        init(
            onSend: @escaping (String) -> Void,
            onDismiss: @escaping () -> Void
        ) {
            self.onSend = onSend
            self.onDismiss = onDismiss
            let glass = UIGlassEffect()
            glass.isInteractive = true
            super.init(effect: glass)

            layer.cornerRadius = Self.cornerRadius
            layer.cornerCurve = .continuous
            clipsToBounds = true

            configureTextView()
            configureButtons()
            installLayout()
            updateHeightAndButtons()
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("WriteBar is constructed programmatically")
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            updateTextHeight()
        }

        /// Ends any active first-responder editing while preserving draft text.
        func finishEditing() {
            if textView.isFirstResponder {
                textView.resignFirstResponder()
            }
        }

        // MARK: Configuration

        private func configureTextView() {
            let bodyFont = UIFont.preferredFont(forTextStyle: .body)
            textView.backgroundColor = .clear
            textView.isEditable = true
            textView.isSelectable = true
            textView.isScrollEnabled = false
            textView.font = bodyFont
            textView.adjustsFontForContentSizeCategory = true
            textView.textColor = .label
            textView.textContainerInset = UIEdgeInsets(top: 10, left: 4, bottom: 10, right: 4)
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
            textView.onSendShortcut = { [weak self] in self?.submitIfNonEmpty() }
            textView.onDismissShortcut = { [weak self] in self?.dismissTapped() }

            placeholderLabel.text = "Write with Apple Pencil…"
            placeholderLabel.font = bodyFont
            placeholderLabel.adjustsFontForContentSizeCategory = true
            placeholderLabel.textColor = .placeholderText
            placeholderLabel.isUserInteractionEnabled = false
            placeholderLabel.translatesAutoresizingMaskIntoConstraints = false
        }

        private func configureButtons() {
            var sendConfig = UIButton.Configuration.plain()
            sendConfig.image = UIImage(
                systemName: "arrow.up.circle.fill",
                withConfiguration: UIImage.SymbolConfiguration(pointSize: 28, weight: .semibold))
            sendConfig.baseForegroundColor = .tintColor
            sendConfig.contentInsets = .zero
            sendButton.configuration = sendConfig
            sendButton.accessibilityLabel = "Send to terminal"
            sendButton.translatesAutoresizingMaskIntoConstraints = false
            sendButton.addAction(
                UIAction { [weak self] _ in self?.submitIfNonEmpty() },
                for: .touchUpInside)

            var dismissConfig = UIButton.Configuration.plain()
            dismissConfig.image = UIImage(
                systemName: "xmark",
                withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
            dismissConfig.baseForegroundColor = .secondaryLabel
            dismissConfig.contentInsets = .zero
            dismissButton.configuration = dismissConfig
            dismissButton.accessibilityLabel = "Close write bar"
            dismissButton.translatesAutoresizingMaskIntoConstraints = false
            dismissButton.addAction(
                UIAction { [weak self] _ in self?.dismissTapped() },
                for: .touchUpInside)
        }

        private func installLayout() {
            contentView.addSubview(textView)
            contentView.addSubview(placeholderLabel)
            contentView.addSubview(sendButton)
            contentView.addSubview(dismissButton)

            let heightConstraint = textView.heightAnchor.constraint(
                equalToConstant: Self.minTextHeight)
            textHeightConstraint = heightConstraint

            NSLayoutConstraint.activate([
                textView.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 6),
                textView.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -6),
                textView.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 14),
                heightConstraint,

                placeholderLabel.topAnchor.constraint(equalTo: textView.topAnchor, constant: 10),
                placeholderLabel.leadingAnchor.constraint(
                    equalTo: textView.leadingAnchor, constant: 4),
                placeholderLabel.trailingAnchor.constraint(
                    lessThanOrEqualTo: textView.trailingAnchor, constant: -4),

                sendButton.leadingAnchor.constraint(
                    equalTo: textView.trailingAnchor, constant: 6),
                sendButton.bottomAnchor.constraint(
                    equalTo: contentView.bottomAnchor, constant: -6),
                sendButton.widthAnchor.constraint(equalToConstant: 40),
                sendButton.heightAnchor.constraint(equalToConstant: Self.minTextHeight),

                dismissButton.leadingAnchor.constraint(
                    equalTo: sendButton.trailingAnchor, constant: 2),
                dismissButton.trailingAnchor.constraint(
                    equalTo: contentView.trailingAnchor, constant: -8),
                dismissButton.bottomAnchor.constraint(
                    equalTo: contentView.bottomAnchor, constant: -6),
                dismissButton.widthAnchor.constraint(equalToConstant: 36),
                dismissButton.heightAnchor.constraint(equalToConstant: Self.minTextHeight),
            ])
        }

        // MARK: UITextViewDelegate & actions

        func textViewDidChange(_ textView: UITextView) {
            updateHeightAndButtons()
        }

        private func updateHeightAndButtons() {
            placeholderLabel.isHidden = !(textView.text ?? "").isEmpty
            sendButton.isEnabled = hasSendableText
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

        private func submitIfNonEmpty() {
            if textView.isFirstResponder {
                textView.resignFirstResponder()
            }
            let raw = textView.text ?? ""
            guard !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
            textView.text = ""
            updateHeightAndButtons()
            onSend(raw)
        }

        private func dismissTapped() {
            finishEditing()
            onDismiss()
        }
    }
#endif
