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
            case (.connecting, _), (.open, _):
                tell(was.inputs(becoming: next))
            case (.unseen, .hidden), (.detached, _):
                break
            }
            showing.sightChanged(from: was, to: next)
            if case (.hidden, .shown) = (was, next) {
                presenter.restoreIfNeeded()
            }
            updatePace()
        }

        func configurePace(_ pace: Pace) {
            guard currentPace != pace || (pace == .full && paceLink == nil) else { return }
            currentPace = pace
            cooldownTimer?.invalidate()
            cooldownTimer = nil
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

        private var canBoostPace: Bool {
            guard paceLink != nil,
                currentPace == .full,
                isWindowActive,
                window?.windowScene?.screen != nil,
                running.activeSession != nil,
                case .shown = sight
            else { return false }
            return true
        }

        func boostPace() {
            guard canBoostPace else { return }
            _ = cadence.recordActivity()
            applyBoostedPace()
        }

        func syncPaceFromActivity() {
            guard canBoostPace else {
                suspendPace()
                return
            }
            if cadence.isBoosted {
                applyBoostedPace()
            } else {
                paceLink?.isPaused = true
            }
        }

        func suspendPace() {
            cooldownTimer?.invalidate()
            cooldownTimer = nil
            cadence.suspend()
            paceLink?.isPaused = true
        }

        func updatePace() {
            guard canBoostPace else {
                suspendPace()
                return
            }
            if cadence.isBoosted {
                applyBoostedPace()
            } else {
                paceLink?.isPaused = true
            }
        }

        private func applyBoostedPace() {
            guard let link = paceLink, let screen = window?.windowScene?.screen else { return }
            let most = Float(screen.maximumFramesPerSecond)
            link.preferredFrameRateRange = CAFrameRateRange(
                minimum: most, maximum: most, preferred: most)
            if link.isPaused {
                link.isPaused = false
            }
            if cooldownTimer == nil {
                armCooldownTimer(afterNs: DisplayCadence.holdDurationNs)
            }
        }

        private func armCooldownTimer(afterNs delayNs: UInt64) {
            cooldownTimer?.invalidate()
            let seconds = Double(delayNs) / 1_000_000_000.0
            let timer = Timer(timeInterval: seconds, repeats: false) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.checkPaceCooldown()
                }
            }
            RunLoop.main.add(timer, forMode: .common)
            cooldownTimer = timer
        }

        private func checkPaceCooldown() {
            cooldownTimer = nil
            guard canBoostPace else {
                suspendPace()
                return
            }
            switch cadence.checkCooldown() {
            case .fellIdle:
                paceLink?.isPaused = true
            case .continueWaiting(let remainingNs):
                armCooldownTimer(afterNs: remainingNs)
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
                case .foregroundActive:
                    inForeground = true
                    isWindowActive = true
                case .foregroundInactive:
                    inForeground = true
                    isWindowActive = false
                case .background, .unattached:
                    inForeground = false
                    isWindowActive = false
                @unknown default:
                    inForeground = false
                    isWindowActive = false
                }
                takeKeys()
            } else {
                isWindowActive = false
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
            isWindowActive = false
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
            isWindowActive = true
            see()
            if case .shown = sight {
                presenter.restoreIfNeeded()
                boostPace()
            }
            offerClipboard()
        }

        @objc private func sceneLostFocus(_ notification: Notification) {
            guard isOurs(notification) else { return }
            isWindowActive = false
            suspendPace()
            keyBar.stopRepeating()
            releaseFocus()
        }
    }
#endif
