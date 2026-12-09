#if canImport(UIKit)
    import UIKit
    import Voxl
    import VoxlWire

    @MainActor
    final class KeyBar: UIVisualEffectView {
        enum Struck {
            case down(KeyUsage)
            case repeated(KeyUsage)
            case up(KeyUsage)
            case latch(taps: Int)
        }

        private static let repeatDelay: TimeInterval = 0.66
        private static let repeatInterval: TimeInterval = 0.04

        private let struck: (Struck) -> Void
        private let control = UIButton(configuration: .glass())
        private var repeating: [KeyUsage: Timer] = [:]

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
                switch key.behavior {
                case .key(let usage):
                    button = UIButton(configuration: .glass())
                    button.addAction(
                        UIAction { [weak self] _ in self?.struck(.down(usage)) }, for: .touchDown)
                    button.addAction(
                        UIAction { [weak self] _ in self?.struck(.up(usage)) }, for: Self.ends)
                case .repeating(let usage):
                    button = UIButton(configuration: .glass())
                    button.addAction(
                        UIAction { [weak self] _ in self?.hold(usage) }, for: .touchDown)
                    button.addAction(
                        UIAction { [weak self] _ in self?.letGo(usage) }, for: Self.ends)
                case .latch:
                    button = control
                    button.addTarget(self, action: #selector(tapped(_:event:)), for: .touchUpInside)
                }
                Self.label(button, key)
                Self.size(button, key)
                row.addArrangedSubview(button)
            }
            show(control: .off)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a key bar is made by its screen")
        }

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

        private static let ends: UIControl.Event = [.touchUpInside, .touchUpOutside, .touchCancel]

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

        func stopRepeating() {
            for timer in repeating.values { timer.invalidate() }
            repeating.removeAll()
        }

        private func hold(_ usage: KeyUsage) {
            struck(.down(usage))
            let timer = Timer(
                fire: Date(timeIntervalSinceNow: Self.repeatDelay),
                interval: Self.repeatInterval,
                repeats: true
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.struck(.repeated(usage)) }
            }
            RunLoop.main.add(timer, forMode: .common)
            repeating.removeValue(forKey: usage)?.invalidate()
            repeating[usage] = timer
        }

        private func letGo(_ usage: KeyUsage) {
            repeating.removeValue(forKey: usage)?.invalidate()
            struck(.up(usage))
        }

        @objc private func tapped(_ button: UIButton, event: UIEvent) {
            for touch in event.allTouches ?? [] where touch.view === button {
                struck(.latch(taps: touch.tapCount))
            }
        }
    }
#endif
