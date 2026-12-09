#if canImport(UIKit)
    import GameController
    import UIKit
    import Voxl

    extension ScreenView {
        func see() {
            let next = Sight(
                inWindow: window != nil,
                inForeground: inForeground,
                size: WindowSize(width: room.layoutFrame.width, height: room.layoutFrame.height),
                scale: traitCollection.displayScale)
            let was = sight
            sight = next
            switch (running, next) {
            case (.unseen(let attachment), .shown(let wish)):
                begin(attachment, initialDisplay: wish)
            case (.running, _):
                tell(was.inputs(becoming: next))
            case (.unseen, .hidden), (.detached, _):
                break
            }
            switch (was, next) {
            case (.hidden, .shown):
                presenter.restoreIfNeeded()
            case (.shown, .hidden):
                rest()
                mark()
            case (.shown, .shown), (.hidden, .hidden):
                break
            }
            updatePace()
        }

        func configurePace(_ pace: Pace) {
            guard currentPace != pace || (pace == .full && paceLink == nil) else { return }
            currentPace = pace
            paceLink?.invalidate()
            paceLink = nil
            if pace == .full {
                let link = CADisplayLink(target: Beat(), selector: #selector(Beat.beat(_:)))
                link.isPaused = true
                link.add(to: .main, forMode: .common)
                paceLink = link
            }
            updatePace()
        }

        func updatePace() {
            guard let link = paceLink else { return }
            switch (running, sight, window?.windowScene?.screen) {
            case (.running, .shown, let screen?):
                let most = Float(screen.maximumFramesPerSecond)
                link.preferredFrameRateRange = CAFrameRateRange(
                    minimum: most, maximum: most, preferred: most)
                link.isPaused = false
            default:
                link.isPaused = true
            }
        }

        func configureMeasuring(_ diagnostics: Diagnostics) {
            if case .on(_, let readout, let witness) = measuring {
                readout.removeFromSuperview()
                removeGestureRecognizer(witness)
            }
            switch diagnostics {
            case .off:
                measuring = .off
            case .timings:
                let stopwatch = Stopwatch()
                let readout = UIButton(configuration: .glass())
                let witness = Witness()
                readout.configuration?.titleAlignment = .leading
                readout.configuration?.cornerStyle = .fixed
                readout.configuration?.background.cornerRadius = 16
                readout.configuration?.attributedTitle = AttributedString(
                    "timings: waiting for input",
                    attributes: AttributeContainer([
                        .font: UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
                    ]))
                readout.titleLabel?.numberOfLines = 0
                readout.isUserInteractionEnabled = false
                readout.translatesAutoresizingMaskIntoConstraints = false
                addSubview(readout)
                NSLayoutConstraint.activate([
                    readout.topAnchor.constraint(equalTo: layoutMarginsGuide.topAnchor),
                    readout.leadingAnchor.constraint(equalTo: layoutMarginsGuide.leadingAnchor),
                ])
                witness.cancelsTouchesInView = false
                witness.delaysTouchesEnded = false
                addGestureRecognizer(witness)
                measuring = .on(stopwatch, readout, witness)
            }
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if let scene = window?.windowScene {
                switch scene.activationState {
                case .foregroundActive, .foregroundInactive: inForeground = true
                case .background, .unattached: inForeground = false
                @unknown default: inForeground = false
                }
                takeKeys()
            }
            see()
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            see()
            lay()
        }

        func installNotifications() {
            let center = NotificationCenter.default
            for (name, action) in [
                (UIScene.didEnterBackgroundNotification, #selector(sceneLeft(_:))),
                (UIScene.willEnterForegroundNotification, #selector(sceneCame(_:))),
                (UIScene.didActivateNotification, #selector(sceneActive(_:))),
                (UIScene.willDeactivateNotification, #selector(sceneLostFocus(_:))),
            ] {
                center.addObserver(self, selector: action, name: name, object: nil)
            }
            center.addObserver(
                self, selector: #selector(pasteboardChanged(_:)),
                name: UIPasteboard.changedNotification, object: UIPasteboard.general)
            for name in [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect] {
                center.addObserver(
                    self, selector: #selector(keyboardsChanged), name: name, object: nil)
            }
            registerForTraitChanges([UITraitDisplayScale.self]) {
                (screen: ScreenView, _: UITraitCollection) in screen.setNeedsLayout()
            }
        }

        private func isOurs(_ notification: Notification) -> Bool {
            guard let scene = notification.object as? UIScene, let ours = window?.windowScene
            else { return false }
            return scene === ours
        }

        @objc private func sceneLeft(_ notification: Notification) {
            guard isOurs(notification) else { return }
            inForeground = false
            see()
        }

        @objc private func sceneCame(_ notification: Notification) {
            guard isOurs(notification) else { return }
            inForeground = true
            see()
        }

        @objc private func sceneActive(_ notification: Notification) {
            guard isOurs(notification) else { return }
            inForeground = true
            see()
            if case .shown = sight { presenter.restoreIfNeeded() }
            offerClipboard()
        }

        @objc private func sceneLostFocus(_ notification: Notification) {
            guard isOurs(notification) else { return }
            releaseFocus()
        }
    }
#endif
