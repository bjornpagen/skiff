// The screen's own controls, as they float over the picture: each a square of the system's
// glass with one symbol on it, all of one size (`Control.side`), which the key bar's keys
// are as tall as. A control is made only here, so no two of them can be drawn at two sizes,
// and what it shows is one value (`Control.Face`): its symbol, what it says it does, and
// whether it is lit.
#if canImport(UIKit)
    import UIKit

    @MainActor
    final class Control: UIButton, UIScribbleInteractionDelegate {
        /// The side of every control, and the height of every key of the key bar: the least
        /// Apple's Human Interface Guidelines give a control that is touched on iOS and
        /// iPadOS, 44 by 44 points.
        static let side: CGFloat = 44

        /// The size a symbol is drawn at on a control or a key: the text style the system
        /// draws a bar's symbols in, held to its size at the default text size, so that the
        /// widest symbol (`arrowkeys`) stays inside the square whatever text size the person
        /// chose.
        static let symbol = UIImage.SymbolConfiguration(
            font: UIFont.preferredFont(
                forTextStyle: .body,
                compatibleWith: UITraitCollection(preferredContentSizeCategory: .large)),
            scale: .medium)

        /// What a control shows.
        struct Face {
            /// The SF Symbol drawn on it.
            let symbol: String
            /// What it says it does, to VoiceOver.
            let says: String
            /// Whether it is lit: the system's prominent glass, for what is on.
            let lit: Bool
        }

        var face: Face {
            didSet { show(face) }
        }

        init(_ face: Face) {
            self.face = face
            super.init(frame: .zero)
            translatesAutoresizingMaskIntoConstraints = false
            NSLayoutConstraint.activate([
                widthAnchor.constraint(equalToConstant: Control.side),
                heightAnchor.constraint(equalToConstant: Control.side),
            ])
            show(face)
            addInteraction(UIScribbleInteraction(delegate: self))
        }

        func scribbleInteraction(
            _ interaction: UIScribbleInteraction,
            shouldBeginAt location: CGPoint
        ) -> Bool {
            false
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a control is made by its screen")
        }

        private func show(_ face: Face) {
            var configuration: UIButton.Configuration = face.lit ? .prominentGlass() : .glass()
            configuration.image = UIImage(systemName: face.symbol)
            configuration.preferredSymbolConfigurationForImage = Control.symbol
            // The square is the control's size, not its content's: the symbol sits in its
            // middle.
            configuration.contentInsets = .zero
            self.configuration = configuration
            accessibilityLabel = face.says
        }
    }
#endif
