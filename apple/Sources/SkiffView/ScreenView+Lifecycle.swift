#if canImport(UIKit)
    import AVFoundation
    import GameController
    import Skiff
    import UIKit

    extension ScreenView {
        func see() {
            let next = sight.updatingViewport(
                inWindow: window != nil,
                activity: sceneActivity,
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
                reconcileDisplay()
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
            appliedFrameRate = 0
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
                sceneActivity == .foregroundActive,
                let screen = window?.windowScene?.screen,
                screen.maximumFramesPerSecond > 60,
                !ProcessInfo.processInfo.isLowPowerModeEnabled,
                ProcessInfo.processInfo.thermalState.rawValue < ProcessInfo.ThermalState.serious.rawValue,
                running.activeSession != nil,
                case .shown = sight
            else { return false }
            return true
        }

        func boostPace() {
            if cadence.recordInput() { updatePace() }
        }

        func suspendPace() {
            cooldownTimer?.invalidate()
            cooldownTimer = nil
            cadence.setEnabled(false)
            paceLink?.isPaused = true
        }

        func updatePace() {
            guard canBoostPace else {
                suspendPace()
                return
            }
            cadence.setEnabled(true)
            if cadence.isBoosted {
                applyBoostedPace()
            } else {
                paceLink?.isPaused = true
            }
        }

        private func applyBoostedPace() {
            guard let link = paceLink, let screen = window?.windowScene?.screen else { return }
            let most = Float(screen.maximumFramesPerSecond)
            if most != appliedFrameRate {
                link.preferredFrameRateRange = CAFrameRateRange(
                    minimum: most, maximum: most, preferred: most)
                appliedFrameRate = most
            }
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
                    sceneActivity = .foregroundActive
                case .foregroundInactive:
                    sceneActivity = .foregroundInactive
                case .background, .unattached:
                    sceneActivity = .background
                @unknown default:
                    sceneActivity = .background
                }
                takeKeys()
            } else {
                sceneActivity = .background
            }
            see()
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            updateWriteBarPosition()
            see()
            lay()
        }

        @objc private nonisolated func powerChanged(_ notification: Notification) {
            Task { @MainActor [weak self] in self?.updatePace() }
        }

        @objc private nonisolated func layerReadinessChanged(_ notification: Notification) {
            // The renderer can notify synchronously during enqueue under the presenter lock.
            Task { @MainActor [weak self] in self?.reconcileDisplay() }
        }

        func installNotifications() {
            let center = NotificationCenter.default
            center.addObserver(
                self, selector: #selector(layerReadinessChanged(_:)),
                name: .AVSampleBufferDisplayLayerReadyForDisplayDidChange, object: pictureLayer)
            for (name, action) in [
                (Notification.Name.NSProcessInfoPowerStateDidChange, #selector(powerChanged(_:))),
                (ProcessInfo.thermalStateDidChangeNotification, #selector(powerChanged(_:))),
                (UIScene.didEnterBackgroundNotification, #selector(sceneLeft(_:))),
                (UIScene.willEnterForegroundNotification, #selector(sceneCame(_:))),
                (UIScene.didActivateNotification, #selector(sceneActive(_:))),
                (UIScene.willDeactivateNotification, #selector(sceneLostFocus(_:))),
            ] {
                center.addObserver(self, selector: action, name: name, object: nil)
            }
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
            sceneActivity = .background
            // Immediately stop microphone & desktop audio on background entry (no hot mic in grace).
            silenceAudioForBackground()
            keyBar.stopRepeating(releaseHeld: true)
            releaseFocus()
            see()
        }

        @objc private func sceneCame(_ notification: Notification) {
            guard isOurs(notification) else { return }
            sceneActivity = .foregroundInactive
            see()
        }

        @objc private func sceneActive(_ notification: Notification) {
            guard isOurs(notification) else { return }
            sceneActivity = .foregroundActive
            takeKeys()
            see()
            resumeAudioForForeground()
            reconcileMicrophone()
            reconcileDisplay()
            // Unified clipboard on foreground return (e.g. switching back from Safari):
            // `.automatic` reads an unseen `changeCount` at most once and never resets `.denied`,
            // so declining an iOS paste prompt can never trigger an infinite alert loop.
            offerClipboard(trigger: .automatic, allowAsyncImage: true)
        }

        @objc private func sceneLostFocus(_ notification: Notification) {
            guard isOurs(notification) else { return }
            if sceneActivity == .foregroundActive {
                sceneActivity = .foregroundInactive
            }
            suspendPace()
            keyBar.stopRepeating(releaseHeld: true)
            releaseFocus()
        }
    }
#endif
