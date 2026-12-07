// The key bar: the keys a terminal needs that an on-screen keyboard has none of, and Return
// (`BarKey`), each a key in the system's glass as tall as the screen's controls
// (`Control.side`), an arrow or Return as square as one, together on a glass of their own
// that floats over the picture, whether or not a keyboard is up. It decides nothing: a
// key's touch is a press of the key it is, and what that says is the screen's keyboard's
// (`DeviceKeyboard`); Control is the keyboard's latch, which the bar draws as it is.
//
// An arrow held repeats by the bar's own clock, for the system repeats a touch for no one,
// and the desktop's own autorepeat is off while voxl holds its keys (src/input.rs).
#if canImport(UIKit)
    import UIKit
    import Voxl

    @MainActor
    final class KeyBar: UIVisualEffectView {
        /// What a touch of the bar does to a key.
        enum Struck {
            case down(usage: Int)
            /// A key held repeats.
            case repeated(usage: Int)
            case up(usage: Int)
            /// Control is tapped, the tap the `taps`th in quick succession.
            case latch(taps: Int)
        }

        /// How long an arrow is held before it repeats, and how often it repeats after: the
        /// X server's own autorepeat's, which the desktop's keys would have from it.
        ///
        /// @limitKind published
        /// @evidence Xserver(1), `-ardelay`: "Default is 660"; `-arinterval`: "Default is 40"
        /// (milliseconds)
        private static let repeatDelay: TimeInterval = 0.66
        private static let repeatInterval: TimeInterval = 0.04

        private let struck: (Struck) -> Void
        /// Control's key, which the latch is drawn on.
        private let control = UIButton(configuration: .glass())
        /// The arrows held, by usage, each with what repeats it.
        private var repeating: [Int: Timer] = [:]

        init(struck: @escaping (Struck) -> Void) {
            self.struck = struck
            super.init(effect: UIGlassContainerEffect())
            let row = UIStackView()
            row.axis = .horizontal
            row.spacing = UIStackView.spacingUseSystem
            row.translatesAutoresizingMaskIntoConstraints = false
            contentView.addSubview(row)
            NSLayoutConstraint.activate([
                row.topAnchor.constraint(equalTo: contentView.topAnchor),
                row.bottomAnchor.constraint(equalTo: contentView.bottomAnchor),
                row.leadingAnchor.constraint(equalTo: contentView.leadingAnchor),
                row.trailingAnchor.constraint(equalTo: contentView.trailingAnchor),
            ])
            for key in BarKey.allCases {
                let button: UIButton
                switch key.press {
                case .key(let usage):
                    button = UIButton(configuration: .glass())
                    button.addAction(
                        UIAction { [weak self] _ in self?.struck(.down(usage: usage)) }, for: .touchDown)
                    button.addAction(
                        UIAction { [weak self] _ in self?.struck(.up(usage: usage)) }, for: KeyBar.ends)
                case .held(let usage):
                    button = UIButton(configuration: .glass())
                    button.addAction(
                        UIAction { [weak self] _ in self?.hold(usage) }, for: .touchDown)
                    button.addAction(
                        UIAction { [weak self] _ in self?.letGo(usage) }, for: KeyBar.ends)
                case .latch:
                    button = control
                    button.addTarget(self, action: #selector(tapped(_:event:)), for: .touchUpInside)
                }
                KeyBar.label(button, key)
                KeyBar.size(button, key)
                row.addArrangedSubview(button)
            }
            show(control: .off)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a key bar is made by its screen")
        }

        /// What a key says it is, and is drawn as.
        private static func label(_ button: UIButton, _ key: BarKey) {
            let (title, symbol, says): (String?, String?, String) =
                switch key {
                case .escape: ("esc", nil, "Escape")
                case .tab: ("tab", nil, "Tab")
                case .control: ("ctrl", nil, "Control")
                case .left: (nil, "arrow.left", "Left arrow")
                case .up: (nil, "arrow.up", "Up arrow")
                case .down: (nil, "arrow.down", "Down arrow")
                case .right: (nil, "arrow.right", "Right arrow")
                case .enter: (nil, "return", "Return")
                }
            button.configuration?.title = title
            button.configuration?.image = symbol.flatMap { UIImage(systemName: $0) }
            button.accessibilityLabel = says
        }

        /// A key is as tall as a control, and an arrow or Return, whose symbol is all it
        /// shows, as wide: a key of a word is as wide as its word, and no narrower than an
        /// arrow. Where
        /// the bar has less room than that beside its control (a phone held upright), its
        /// keys give up width, never height.
        private static func size(_ button: UIButton, _ key: BarKey) {
            button.configuration?.preferredSymbolConfigurationForImage = Control.symbol
            let width: NSLayoutConstraint
            switch key {
            case .escape, .tab, .control:
                width = button.widthAnchor.constraint(greaterThanOrEqualToConstant: Control.side)
            case .left, .up, .down, .right, .enter:
                button.configuration?.contentInsets = .zero
                width = button.widthAnchor.constraint(equalToConstant: Control.side)
            }
            width.priority = .defaultHigh
            NSLayoutConstraint.activate([
                button.heightAnchor.constraint(equalToConstant: Control.side), width,
            ])
        }

        /// Every way a touch of a key ends: lifted on it or off it, or taken by the system.
        private static let ends: UIControl.Event = [.touchUpInside, .touchUpOutside, .touchCancel]

        /// Control's key drawn as the latch is: plain glass while it is off; the system's
        /// prominent glass while it is latched; and that with a lock while it is locked.
        func show(control latch: Latch) {
            var configuration: UIButton.Configuration
            switch latch {
            case .off:
                configuration = .glass()
                control.accessibilityValue = "off"
            case .next:
                configuration = .prominentGlass()
                control.accessibilityValue = "held for the next key"
            case .locked:
                configuration = .prominentGlass()
                configuration.image = UIImage(systemName: "lock.fill")
                configuration.imagePlacement = .trailing
                configuration.preferredSymbolConfigurationForImage = UIImage.SymbolConfiguration(
                    textStyle: .caption2)
                control.accessibilityValue = "held until it is tapped again"
            }
            configuration.title = "ctrl"
            control.configuration = configuration
        }

        /// An arrow goes down, and repeats while it is held.
        private func hold(_ usage: Int) {
            struck(.down(usage: usage))
            let timer = Timer(
                fire: Date(timeIntervalSinceNow: KeyBar.repeatDelay), interval: KeyBar.repeatInterval,
                repeats: true
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.struck(.repeated(usage: usage)) }
            }
            RunLoop.main.add(timer, forMode: .common)
            repeating.removeValue(forKey: usage)?.invalidate()
            repeating[usage] = timer
        }

        private func letGo(_ usage: Int) {
            repeating.removeValue(forKey: usage)?.invalidate()
            struck(.up(usage: usage))
        }

        /// Control is tapped: the touch that lifted on it says which tap in quick
        /// succession it is.
        @objc private func tapped(_ button: UIButton, event: UIEvent) {
            for touch in event.allTouches ?? [] where touch.view === button {
                struck(.latch(taps: touch.tapCount))
            }
        }
    }
#endif
