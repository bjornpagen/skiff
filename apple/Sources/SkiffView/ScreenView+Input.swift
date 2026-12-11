#if canImport(UIKit)
    import GameController
    import Skiff
    import SkiffWire
    import UIKit

    extension ScreenView {
        static let keyboardUp = Control.Face(
            symbol: "keyboard.chevron.compact.down", says: "Hide keyboard", lit: false)
        static let keyboardDown = Control.Face(
            symbol: "keyboard", says: "Show keyboard", lit: false)
        static let writeBarOpen = Control.Face(
            symbol: "keyboard", says: "Hide write bar", lit: true)
        static let keyBarShown = Control.Face(
            symbol: "arrowkeys", says: "Hide keys", lit: true)
        static let keyBarHidden = Control.Face(
            symbol: "arrowkeys", says: "Show keys", lit: false)

        private var hasHardwareKeyboard: Bool {
            GCKeyboard.coalesced != nil
        }

        override var canBecomeFirstResponder: Bool { true }

        /// Disables iPadOS's system 3-finger Undo/Copy/Paste HUD so 3-finger taps reach
        /// `FingerGesture`'s middle-click recognizer cleanly.
        override var editingInteractionConfiguration: UIEditingInteractionConfiguration { .none }

        override func resignFirstResponder() -> Bool {
            let resigned = super.resignFirstResponder()
            if resigned { releaseFocus() }
            return resigned
        }

        func releaseFocus() {
            pasteGate.focusLost()
            if case .awaitingClipboard(let button, let at, let stamp, _) = mousePasteGate {
                mousePasteGate = .awaitingClipboard(
                    button: button, at: at, stamp: stamp, released: true)
            }
            if let cancelScroll = pencilScrollClutch.cancel() {
                emitPencilClutchScroll(cancelScroll)
            }
            lastPencilHoverLocation = nil
            let hadPointer = !pointer.heldButtons.isEmpty
            let tabletUps = tablet.leave()
            indirectMouse.releasePress()
            pencilTracking.reset()
            fingerPanAnchor = nil
            _ = pointer.leave()
            let ups = keyboard.leave()
            drawCursor()
            if case .open = running {
                if !tabletUps.isEmpty {
                    say(tabletUps)
                }
                if hadPointer || !ups.isEmpty {
                    say(ups)
                }
            }
        }

        func takeKeys() {
            if !entry.isFirstResponder, !writeBar.isEditing {
                becomeFirstResponder()
            }
        }

        @objc func keyboardsChanged() {
            let hardware = hasHardwareKeyboard
            keyboardControl.isHidden = hardware
            keyBarControl.isHidden = hardware
            if hardware {
                showKeyBar(false)
                if entry.isFirstResponder { becomeFirstResponder() }
            }
            updateWriteBarDocking()
        }

        // MARK: Floating controls layout

        func installControls() {
            keyboardLayoutGuide.usesBottomSafeArea = false
            addLayoutGuide(room)

            waiting.configuration?.showsActivityIndicator = true
            waiting.configuration?.imagePadding = 10
            waiting.isUserInteractionEnabled = false
            waiting.translatesAutoresizingMaskIntoConstraints = false
            addSubview(waiting)

            keyboardControl.addTarget(
                self, action: #selector(toggleKeyboard(_:forEvent:)), for: .touchUpInside)
            let keyboardLongPress = UILongPressGestureRecognizer(
                target: self, action: #selector(keyboardControlLongPressed(_:)))
            keyboardLongPress.minimumPressDuration = 0.4
            keyboardControl.addGestureRecognizer(keyboardLongPress)

            keyBarControl.addTarget(
                self, action: #selector(toggleKeyBar), for: .primaryActionTriggered)

            controlStack.axis = .horizontal
            controlStack.spacing = UIStackView.spacingUseSystem
            controlStack.translatesAutoresizingMaskIntoConstraints = false
            addSubview(controlStack)

            keyBar.translatesAutoresizingMaskIntoConstraints = false
            addSubview(keyBar)
            showKeyBar(false)

            writeBar.translatesAutoresizingMaskIntoConstraints = false
            writeBar.isHidden = true
            addSubview(writeBar)

            let resting = controlStack.bottomAnchor.constraint(
                equalTo: layoutMarginsGuide.bottomAnchor)
            resting.priority = .defaultHigh

            let writeBarPreferredWidth = writeBar.widthAnchor.constraint(
                equalToConstant: WriteBar.maxWidth)
            writeBarPreferredWidth.priority = .defaultHigh

            let writeBarRestingBottom = writeBar.bottomAnchor.constraint(
                equalTo: layoutMarginsGuide.bottomAnchor)
            writeBarRestingBottom.priority = .defaultHigh
            let writeBarMaxBottom = writeBar.bottomAnchor.constraint(
                lessThanOrEqualTo: layoutMarginsGuide.bottomAnchor)
            let writeBarAboveKeyboard = keyboardLayoutGuide.topAnchor.constraint(
                greaterThanOrEqualToSystemSpacingBelow: writeBar.bottomAnchor,
                multiplier: 1)
            writeBarBottomConstraints = [
                writeBarRestingBottom, writeBarMaxBottom, writeBarAboveKeyboard,
            ]
            writeBarAboveControlsConstraint = controlStack.topAnchor.constraint(
                equalToSystemSpacingBelow: writeBar.bottomAnchor, multiplier: 1)

            NSLayoutConstraint.activate([
                waiting.centerXAnchor.constraint(equalTo: room.centerXAnchor),
                waiting.centerYAnchor.constraint(equalTo: room.centerYAnchor),
                room.topAnchor.constraint(equalTo: topAnchor),
                room.leadingAnchor.constraint(equalTo: leadingAnchor),
                room.trailingAnchor.constraint(equalTo: trailingAnchor),
                room.bottomAnchor.constraint(equalTo: keyboardLayoutGuide.topAnchor),
                controlStack.trailingAnchor.constraint(equalTo: layoutMarginsGuide.trailingAnchor),
                controlStack.bottomAnchor.constraint(
                    lessThanOrEqualTo: layoutMarginsGuide.bottomAnchor),
                keyboardLayoutGuide.topAnchor.constraint(
                    greaterThanOrEqualToSystemSpacingBelow: controlStack.bottomAnchor,
                    multiplier: 1),
                resting,
                controlStack.topAnchor.constraint(
                    equalToSystemSpacingBelow: keyBar.bottomAnchor, multiplier: 1),
                keyBar.trailingAnchor.constraint(equalTo: controlStack.trailingAnchor),
                keyBar.leadingAnchor.constraint(
                    greaterThanOrEqualTo: layoutMarginsGuide.leadingAnchor),
                writeBar.centerXAnchor.constraint(equalTo: centerXAnchor),
                writeBar.leadingAnchor.constraint(
                    greaterThanOrEqualTo: layoutMarginsGuide.leadingAnchor),
                writeBar.trailingAnchor.constraint(
                    lessThanOrEqualTo: layoutMarginsGuide.trailingAnchor),
                writeBar.widthAnchor.constraint(lessThanOrEqualToConstant: WriteBar.maxWidth),
                writeBarPreferredWidth,
            ])

            keyboardsChanged()
        }

        func updateWriteBarDocking() {
            let controlsVisible = !keyboardControl.isHidden || !keyBarControl.isHidden
            let clearancePerSide = Control.side * 2 + 44
            let fitsBesideControls = bounds.width >= WriteBar.maxWidth + 2 * clearancePerSide
            let dockAboveControls = controlsVisible && !fitsBesideControls

            if dockAboveControls {
                if writeBarAboveControlsConstraint?.isActive != true {
                    NSLayoutConstraint.deactivate(writeBarBottomConstraints)
                    writeBarAboveControlsConstraint?.isActive = true
                }
            } else if writeBarBottomConstraints.first?.isActive != true
                || writeBarAboveControlsConstraint?.isActive == true
            {
                writeBarAboveControlsConstraint?.isActive = false
                NSLayoutConstraint.activate(writeBarBottomConstraints)
            }
        }

        @objc private func toggleKeyboard(_ sender: UIControl, forEvent event: UIEvent?) {
            let isPencilTap = event?.allTouches?.contains(where: { $0.type == .pencil }) == true
            if isPencilTap {
                toggleWriteBar()
                return
            }
            if !writeBar.isHidden {
                showWriteBar(false)
            }
            if !hasHardwareKeyboard, !entry.isFirstResponder {
                entry.becomeFirstResponder()
            } else {
                becomeFirstResponder()
            }
        }

        @objc private func keyboardControlLongPressed(_ recognizer: UILongPressGestureRecognizer) {
            guard recognizer.state == .began else { return }
            toggleWriteBar()
        }

        private func toggleWriteBar() {
            showWriteBar(writeBar.isHidden)
        }

        func showWriteBar(_ shown: Bool) {
            if shown {
                if entry.isFirstResponder {
                    becomeFirstResponder()
                }
                if !keyBar.isHidden {
                    showKeyBar(false)
                }
                writeBar.isHidden = false
                updateWriteBarDocking()
                keyboardControl.face = Self.writeBarOpen
            } else {
                let wasEditing = writeBar.isEditing
                writeBar.finishEditing()
                writeBar.isHidden = true
                keyboardControl.face = entry.isFirstResponder ? Self.keyboardUp : Self.keyboardDown
                if wasEditing, !entry.isFirstResponder {
                    becomeFirstResponder()
                }
            }
        }

        func sendWriteBarText(_ raw: String) {
            boostPace()
            if case .open = running {
                let ups = keyboard.submitTerminalText(raw)
                if !ups.isEmpty {
                    say(ups, .event(.typed, Stopwatch.began()))
                }
            }
            showWriteBar(false)
        }

        @objc private func toggleKeyBar() {
            showKeyBar(keyBar.isHidden)
        }

        func showKeyBar(_ shown: Bool) {
            if shown, !writeBar.isHidden {
                showWriteBar(false)
            }
            keyBar.isHidden = !shown
            if !shown {
                keyboard.controlLatch = .off
                keyBar.stopRepeating(releaseHeld: true)
            }
            keyBarControl.face = shown ? Self.keyBarShown : Self.keyBarHidden
        }

        func struck(_ struck: KeyBar.Struck) {
            boostPace()
            guard case .open = running else { return }
            switch struck {
            case .down(let usage):
                say(keyboard.press(usage: usage))
            case .repeated(let usage):
                say(keyboard.repeatKey(usage: usage))
            case .up(let usage):
                say(keyboard.release(usage: usage))
            case .latch(let taps):
                keyboard.controlLatch = keyboard.controlLatch.tapped(count: taps)
            }
        }

        func type(_ typed: Typed) {
            boostPace()
            guard case .open = running else { return }
            if keyboard.controlLatch.isActive,
                case .commit(let text) = typed,
                text == "v" || text == "V"
            {
                keyboard.controlLatch = keyboard.controlLatch.consumed
                offerClipboard(
                    trigger: .explicitPaste,
                    allowAsyncImage: true,
                    then: { [weak self] _ in
                        guard let self else { return }
                        self.say(
                            self.keyboard.tapWithControl(usage: .keyV),
                            .event(.typed, Stopwatch.began()))
                    })
                return
            }
            say(keyboard.type(typed), .event(.typed, Stopwatch.began()))
        }

        func entryFocused(_ active: Bool) {
            if active, !writeBar.isHidden {
                showWriteBar(false)
            }
            keyboardControl.face =
                active ? Self.keyboardUp : (writeBar.isHidden ? Self.keyboardDown : Self.writeBarOpen)
            if !active { releaseFocus() }
        }

        // MARK: Hardware keyboard (UIKey.keyCode -> USB HID KeyUsage)

        private static let uiModifiers: [(UIKeyModifierFlags, ModifierFamily)] = [
            (.control, .control), (.shift, .shift), (.alternate, .alt), (.command, .meta),
        ]

        private static func modifierFamilies(_ flags: UIKeyModifierFlags) -> Set<ModifierFamily> {
            Set(uiModifiers.filter { flags.contains($0.0) }.map(\.1))
        }

        private static func locks(_ flags: UIKeyModifierFlags) -> Set<Lock> {
            flags.contains(.alphaShift) ? [.caps] : []
        }

        private func sortedKeys(in presses: Set<UIPress>) -> [(key: UIKey, at: TimeInterval)] {
            presses.sorted { $0.timestamp < $1.timestamp }.compactMap { press in
                press.key.map { ($0, press.timestamp) }
            }
        }

        private static func isPasteShortcut(
            usage: KeyUsage,
            modifiers: Set<ModifierFamily>
        ) -> Bool {
            (usage == .keyV && !modifiers.isDisjoint(with: [.control, .meta]))
                || (usage == .insert && modifiers.contains(.shift))
        }

        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            boostPace()
            if case .open = running {
                for (key, at) in sortedKeys(in: presses) {
                    guard let hid = UInt32(exactly: key.keyCode.rawValue) else { continue }
                    let modifiers = Self.modifierFamilies(key.modifierFlags)
                    let locks = Self.locks(key.modifierFlags)
                    let unmodified = key.charactersIgnoringModifiers
                    let queued = HardwarePasteGate.QueuedEvent.press(
                        hid: hid, modifiers: modifiers, locks: locks, unmodified: unmodified)
                    if pasteGate.enqueue(queued) {
                        continue
                    }
                    if let usage = KeyUsage.fromHID(hid),
                        Self.isPasteShortcut(usage: usage, modifiers: modifiers)
                    {
                        let deferred = offerClipboard(
                            trigger: .explicitPaste,
                            allowAsyncImage: true,
                            onAsync: { [weak self] in
                                self?.pasteGate.begin(
                                    triggerUsage: usage,
                                    triggerModifiers: modifiers,
                                    triggerLocks: locks,
                                    initialEvent: queued)
                            },
                            then: { [weak self] outcome in
                                guard let self else { return }
                                let ups = self.pasteGate.finish(
                                    outcome: outcome, into: &self.keyboard)
                                if !ups.isEmpty {
                                    self.say(ups, .event(.key, at))
                                }
                            })
                        if deferred {
                            continue
                        }
                    }
                    let ups = keyboard.pressHID(
                        hid,
                        modifiers: modifiers,
                        locks: locks,
                        unmodified: unmodified)
                    say(ups, .event(.key, at))
                }
            }
            switch measuring {
            case .off:
                super.pressesBegan(presses, with: event)
            case .on(let stopwatch, _, _):
                let began = Stopwatch.began()
                super.pressesBegan(presses, with: event)
                stopwatch.passedOn(since: began)
            }
        }

        override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            boostPace()
            if case .open = running {
                for (key, _) in sortedKeys(in: presses) {
                    guard let hid = UInt32(exactly: key.keyCode.rawValue) else { continue }
                    let modifiers = Self.modifierFamilies(key.modifierFlags)
                    if pasteGate.enqueue(.release(hid: hid, modifiers: modifiers)) {
                        continue
                    }
                    say(keyboard.releaseHID(hid, modifiers: modifiers))
                }
            }
            super.pressesEnded(presses, with: event)
        }

        override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            if case .open = running {
                for (key, _) in sortedKeys(in: presses) {
                    guard let hid = UInt32(exactly: key.keyCode.rawValue) else { continue }
                    if pasteGate.enqueue(.release(hid: hid, modifiers: nil)) {
                        continue
                    }
                    say(keyboard.releaseHID(hid))
                }
            }
            super.pressesCancelled(presses, with: event)
        }

        override var keyCommands: [UIKeyCommand]? {
            keyboard.repeatable.map { key in
                let flags = Self.uiModifiers.filter { key.modifiers.contains($0.1) }.map(\.0)
                let command = UIKeyCommand(
                    title: "",
                    image: nil,
                    action: #selector(systemSaidDown(_:)),
                    input: key.input,
                    modifierFlags: UIKeyModifierFlags(flags),
                    propertyList: Int(key.usage.hid))
                command.wantsPriorityOverSystemBehavior = true
                command.repeatBehavior = .repeatable
                return command
            }
        }

        @objc private func systemSaidDown(_ command: UIKeyCommand) {
            guard case .open = running,
                let raw = command.propertyList as? Int,
                let hid = UInt32(exactly: raw),
                let usage = KeyUsage.fromHID(hid)
            else { return }
            boostPace()
            say(keyboard.systemSaidDown(usage: usage))
        }
    }
#endif
