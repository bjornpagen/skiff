#if canImport(UIKit)
    import Skiff
    import SkiffWire
    import UIKit

    extension ScreenView {
        // MARK: Chrome hit-testing & Palm Isolation

        private func isOverChrome(_ point: CGPoint) -> Bool {
            if !controlStack.isHidden, controlStack.frame.contains(point) {
                return true
            }
            if !keyBar.isHidden, keyBar.frame.contains(point) {
                return true
            }
            return false
        }

        private func isChromeView(_ view: UIView?) -> Bool {
            guard let view else { return false }
            if view is UIControl { return true }
            if view.isDescendant(of: controlStack) { return true }
            if !keyBar.isHidden, view.isDescendant(of: keyBar) { return true }
            return false
        }

        /// True strictly while a live Apple Pencil touch is in progress (self-healing if
        /// UIKit ended or cancelled the touch without notifying `touchesEnded`).
        var isPencilTouching: Bool {
            guard let touch = activePencilTouch else { return false }
            if touch.phase == .ended || touch.phase == .cancelled {
                activePencilTouch = nil
                return false
            }
            return true
        }

        /// True strictly while UIKit's Pencil hover recognizer is actively hovering (`began`/`changed`).
        /// Never depends on `tablet.isInProximity`, making stuck palm isolation unrepresentable.
        var isPencilHovering: Bool {
            guard let rec = pencilHoverRecognizer else { return false }
            return rec.state == .began || rec.state == .changed
        }

        /// Leaves tablet proximity cleanly whenever neither Pencil contact nor Pencil hover is active.
        private func releaseStaleTabletProximityIfNeeded() {
            guard !isPencilTouching, !isPencilHovering, tablet.isInProximity else { return }
            let ups = tablet.leave()
            if case .open = running, !ups.isEmpty {
                say(ups)
            }
        }

        func gestureRecognizer(
            _ recognizer: UIGestureRecognizer, shouldReceive touch: UITouch
        ) -> Bool {
            if isChromeView(touch.view) || isOverChrome(touch.location(in: self)) {
                return false
            }
            // Palm isolation: reject direct finger touches ONLY while Apple Pencil is
            // genuinely touching or actively hovering right now.
            if touch.type == .direct, isPencilTouching || isPencilHovering {
                return false
            }
            return true
        }

        override func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            if let pan = recognizer as? UIPanGestureRecognizer, case .drag = slides[pan] {
                return !longPressRecognizers.contains {
                    $0.state == .began || $0.state == .changed
                }
            }
            return super.gestureRecognizerShouldBegin(recognizer)
        }

        func withLiveDesktop(
            _ stamp: Stamp = .untimed,
            _ action: (Surface, Desk) -> [Up]
        ) {
            guard case .open = running, case .live(let desk, .at(let fit)) = showing else { return }
            boostPace()
            say(action(fit.surface, desk), stamp)
        }

        func withPoint(
            at point: CGPoint,
            _ stamp: Stamp = .untimed,
            _ action: (Place, Surface, Desk) -> [Up]
        ) {
            guard let place = try? Place(x: point.x, y: point.y) else { return }
            withLiveDesktop(stamp) { surface, desk in action(place, surface, desk) }
        }

        func installRecognizers() {
            // Separate hover recognizers for indirect mouse/trackpad vs Apple Pencil Pro
            // so Pencil hover streams full 3D zOffset + spherical tilt + barrel roll into Tablet.
            let mouseHover = UIHoverGestureRecognizer(
                target: self, action: #selector(mouseHovered(_:)))
            mouseHover.allowedTouchTypes = [
                NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)
            ]

            let pencilHover = UIHoverGestureRecognizer(
                target: self, action: #selector(pencilHovered(_:)))
            pencilHover.allowedTouchTypes = [
                NSNumber(value: UITouch.TouchType.pencil.rawValue)
            ]
            pencilHoverRecognizer = pencilHover

            let scrollRecognizers = makeScrollRecognizers()

            let directOnly = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
            let touches = FingerGesture.all.map { gesture -> UIGestureRecognizer in
                let rec = makeFingerRecognizer(for: gesture)
                rec.allowedTouchTypes = directOnly
                if let hold = rec as? UILongPressGestureRecognizer {
                    longPressRecognizers.append(hold)
                }
                return rec
            }

            for rec in [mouseHover, pencilHover] + scrollRecognizers + touches {
                rec.delegate = self
                addGestureRecognizer(rec)
            }
        }

        private func makeFingerRecognizer(for gesture: FingerGesture) -> UIGestureRecognizer {
            switch gesture {
            case .press(let fingers, .tap, let button):
                let tap = UITapGestureRecognizer(target: self, action: #selector(fingerPressed(_:)))
                tap.numberOfTouchesRequired = fingers
                presses[tap] = (.tap, button)
                return tap
            case .press(let fingers, .hold, let button):
                let hold = UILongPressGestureRecognizer(
                    target: self, action: #selector(fingerPressed(_:)))
                hold.numberOfTouchesRequired = fingers
                presses[hold] = (.hold, button)
                return hold
            case .slide(let fingers, let slide):
                let pan = UIPanGestureRecognizer(target: self, action: #selector(fingerSlid(_:)))
                pan.minimumNumberOfTouches = fingers
                pan.maximumNumberOfTouches = fingers
                slides[pan] = slide
                return pan
            }
        }

        // MARK: Indirect Mouse / Trackpad Hover

        @objc private func mouseHovered(_ hover: UIHoverGestureRecognizer) {
            switch hover.state {
            case .began, .changed:
                let at = hover.location(in: self)
                if isOverChrome(at) {
                    hovering = .away
                } else {
                    hovering = .at(at)
                    withPoint(at: at) { place, surface, desk in
                        pointer.move(to: place, on: surface, of: desk)
                    }
                }
            case .ended, .cancelled, .failed:
                hovering = .away
            case .possible:
                break
            @unknown default:
                break
            }
            drawCursor()
        }

        // MARK: Apple Pencil Pro Hover (zOffset + Spherical Tilt + Barrel Roll)

        @objc private func pencilHovered(_ hover: UIHoverGestureRecognizer) {
            switch hover.state {
            case .began, .changed:
                let at = hover.location(in: self)
                if isOverChrome(at) {
                    withLiveDesktop { _, _ in tablet.hoverEnded() }
                    return
                }
                let az = hover.azimuthUnitVector(in: self)
                let zOffset = Double(hover.zOffset)
                let altitude = Double(hover.altitudeAngle)
                let roll = Double(hover.rollAngle)
                withPoint(at: at) { place, surface, desk in
                    let sample = Tablet.sampleFromPencil(
                        at: place,
                        force: 0,
                        maximumPossibleForce: 0,
                        zOffset: zOffset,
                        altitudeAngle: altitude,
                        azimuthX: Double(az.dx),
                        azimuthY: Double(az.dy),
                        rollAngle: roll,
                        dtUs: 0,
                        tipDown: false,
                        on: surface,
                        of: desk)
                    return tablet.hover(sample: sample)
                }
            case .ended, .cancelled, .failed:
                withLiveDesktop { _, _ in tablet.hoverEnded() }
            case .possible:
                break
            @unknown default:
                break
            }
        }

        // MARK: Apple Pencil Pro Squeeze & Double-Tap (UIPencilInteractionDelegate)

        func pencilInteraction(
            _ interaction: UIPencilInteraction,
            didReceiveSqueeze squeeze: UIPencilInteraction.Squeeze
        ) {
            guard UIPencilInteraction.preferredSqueezeAction != .ignore else { return }
            let phase: Tablet.SqueezePhase =
                switch squeeze.phase {
                case .began: .began
                case .changed: .changed
                case .ended: .ended
                case .cancelled: .cancelled
                @unknown default: .cancelled
                }
            let hoverPose = squeeze.hoverPose
            // Never fire UICanvasFeedbackGenerator on Squeeze: Apple Pencil Pro already fires
            // its native hardware squeeze haptic automatically.
            withLiveDesktop { surface, desk in
                let sample = hoverPose.flatMap { Self.sample(from: $0, on: surface, of: desk) }
                var ups = tablet.squeeze(phase: phase, hoverSample: sample)
                if (phase == .ended || phase == .cancelled), !isPencilTouching, !isPencilHovering {
                    ups += tablet.leave()
                }
                return ups
            }
        }

        func pencilInteraction(
            _ interaction: UIPencilInteraction,
            didReceiveTap tap: UIPencilInteraction.Tap
        ) {
            guard UIPencilInteraction.preferredTapAction != .ignore else { return }
            let hoverPose = tap.hoverPose
            let feedbackLocation = hoverPose?.location ?? CGPoint(x: bounds.midX, y: bounds.midY)
            withLiveDesktop { surface, desk in
                let sample = hoverPose.flatMap { Self.sample(from: $0, on: surface, of: desk) }
                let (ups, _) = tablet.doubleTap(hoverSample: sample)
                return ups
            }
            // Subtle tactile confirmation ONLY on Double-Tap tool toggle (.pen <-> .eraser).
            canvasFeedback.alignmentOccurred(at: feedbackLocation)
        }

        private static func sample(
            from pose: UIPencilHoverPose,
            on surface: Surface,
            of desk: Desk
        ) -> TabletSample? {
            guard let place = try? Place(x: pose.location.x, y: pose.location.y) else { return nil }
            let az = pose.azimuthUnitVector
            return Tablet.sampleFromPencil(
                at: place,
                force: 0,
                maximumPossibleForce: 0,
                zOffset: Double(pose.zOffset),
                altitudeAngle: Double(pose.altitudeAngle),
                azimuthX: Double(az.dx),
                azimuthY: Double(az.dy),
                rollAngle: Double(pose.rollAngle),
                dtUs: 0,
                tipDown: false,
                on: surface,
                of: desk)
        }

        // MARK: 240 Hz Coalesced Pencil & Indirect Mouse Touches

        private func indirectTouch(in touches: Set<UITouch>) -> UITouch? {
            touches.first { $0.type == .indirectPointer }
        }

        private func pencilTouch(in touches: Set<UITouch>) -> UITouch? {
            touches.first { $0.type == .pencil }
        }

        private func buildPencilSamples(
            for pencil: UITouch,
            event: UIEvent?,
            on surface: Surface,
            of desk: Desk
        ) -> [TabletSample] {
            let coalesced = event?.coalescedTouches(for: pencil) ?? [pencil]
            var samples: [TabletSample] = []
            samples.reserveCapacity(coalesced.count)
            var previousTimestamp: TimeInterval?
            for touch in coalesced {
                let loc = touch.preciseLocation(in: self)
                guard let place = try? Place(x: loc.x, y: loc.y) else { continue }
                let dtUs: UInt32
                if let prev = previousTimestamp {
                    dtUs = Tablet.quantizeDeltaUs(seconds: touch.timestamp - prev)
                } else {
                    dtUs = 0
                }
                previousTimestamp = touch.timestamp
                let az = touch.azimuthUnitVector(in: self)
                samples.append(
                    Tablet.sampleFromPencil(
                        at: place,
                        force: Double(touch.force),
                        maximumPossibleForce: Double(touch.maximumPossibleForce),
                        zOffset: 0,
                        altitudeAngle: Double(touch.altitudeAngle),
                        azimuthX: Double(az.dx),
                        azimuthY: Double(az.dy),
                        rollAngle: Double(touch.rollAngle),
                        dtUs: dtUs,
                        tipDown: true,
                        on: surface,
                        of: desk))
            }
            return samples
        }

        private func handleIndirectMouse(
            _ touches: Set<UITouch>, _ event: UIEvent?, _ stamp: Stamp = .untimed
        ) {
            guard let touch = indirectTouch(in: touches), let event else { return }
            let at = touch.location(in: self)
            pressing = .at(at)
            let held = Button.down(inMouseMask: event.buttonMask.rawValue)
            if case .awaitingClipboard(let button, _, let pendingStamp, let released) = mousePasteGate {
                mousePasteGate = .awaitingClipboard(
                    button: button, at: at, stamp: pendingStamp, released: released)
                drawCursor()
                return
            }
            let newlyPressed = held.subtracting(pointer.heldButtons)
            if pointer.heldButtons.isEmpty,
                held == [.tertiary] || held == [.secondary],
                let button = newlyPressed.first
            {
                let trigger: ClipboardTrigger = button == .tertiary ? .explicitPaste : .automatic
                let deferred = offerClipboard(
                    trigger: trigger,
                    allowAsyncImage: true,
                    onAsync: { [weak self] in
                        self?.mousePasteGate = .awaitingClipboard(
                            button: button, at: at, stamp: stamp, released: false)
                    },
                    then: { [weak self] _ in
                        guard let self,
                            case .awaitingClipboard(let gatedButton, let gatedAt, let gatedStamp, let released) =
                                self.mousePasteGate
                        else { return }
                        self.mousePasteGate = .idle
                        if released {
                            self.withPoint(at: gatedAt, gatedStamp) { place, surface, desk in
                                self.pointer.click(gatedButton, at: place, on: surface, of: desk)
                            }
                        } else {
                            self.withPoint(at: gatedAt, gatedStamp) { place, surface, desk in
                                self.pointer.mouse(
                                    at: place, holding: [gatedButton], on: surface, of: desk)
                            }
                        }
                        self.drawCursor()
                    })
                if deferred {
                    drawCursor()
                    return
                }
            } else if newlyPressed.contains(.tertiary) {
                offerClipboard(trigger: .explicitPaste, allowAsyncImage: true)
            } else if newlyPressed.contains(.secondary) {
                offerClipboard(trigger: .automatic, allowAsyncImage: true)
            }
            withPoint(at: at, stamp) { place, surface, desk in
                pointer.mouse(at: place, holding: held, on: surface, of: desk)
            }
            drawCursor()
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
            takeKeys()
            boostPace()
            let stamp: Stamp = event.map { .event(.pointer, $0.timestamp) } ?? .untimed

            // Independent `if` checks so simultaneous indirect mouse + Pencil both work cleanly.
            if indirectTouch(in: touches) != nil {
                handleIndirectMouse(touches, event, stamp)
            }
            if let pencil = pencilTouch(in: touches), !isOverChrome(pencil.location(in: self)) {
                activePencilTouch = pencil
                withLiveDesktop(stamp) { surface, desk in
                    let samples = buildPencilSamples(
                        for: pencil, event: event, on: surface, of: desk)
                    return tablet.touchBegan(samples: samples)
                }
            }
        }

        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
            if indirectTouch(in: touches) != nil {
                handleIndirectMouse(touches, event)
            }
            if let pencil = pencilTouch(in: touches) {
                activePencilTouch = pencil
                withLiveDesktop { surface, desk in
                    let samples = buildPencilSamples(
                        for: pencil, event: event, on: surface, of: desk)
                    return tablet.touchMoved(samples: samples)
                }
            }
        }

        override func touchesEstimatedPropertiesUpdated(_ touches: Set<UITouch>) {
            guard let pencil = pencilTouch(in: touches), pencil === activePencilTouch else { return }
            let loc = pencil.preciseLocation(in: self)
            let az = pencil.azimuthUnitVector(in: self)
            let force = Double(pencil.force)
            let maxForce = Double(pencil.maximumPossibleForce)
            let altitude = Double(pencil.altitudeAngle)
            let roll = Double(pencil.rollAngle)
            withPoint(at: loc) { place, surface, desk in
                let sample = Tablet.sampleFromPencil(
                    at: place,
                    force: force,
                    maximumPossibleForce: maxForce,
                    zOffset: 0,
                    altitudeAngle: altitude,
                    azimuthX: Double(az.dx),
                    azimuthY: Double(az.dy),
                    rollAngle: roll,
                    dtUs: 0,
                    tipDown: true,
                    on: surface,
                    of: desk)
                return tablet.touchEstimatedUpdate(sample: sample)
            }
        }

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
            if let touch = indirectTouch(in: touches) {
                let at = touch.location(in: self)
                let remaining = Button.down(inMouseMask: event?.buttonMask.rawValue ?? 0)
                if remaining.isEmpty {
                    pressing = .away
                    hovering = .at(at)
                } else {
                    pressing = .at(at)
                }
                if case .awaitingClipboard(let button, _, let pendingStamp, _) = mousePasteGate {
                    mousePasteGate = .awaitingClipboard(
                        button: button, at: at, stamp: pendingStamp, released: true)
                    drawCursor()
                } else {
                    withPoint(at: at) { place, surface, desk in
                        pointer.mouse(at: place, holding: remaining, on: surface, of: desk)
                    }
                    drawCursor()
                }
            }
            if let pencil = pencilTouch(in: touches) {
                activePencilTouch = nil
                withLiveDesktop { surface, desk in
                    let samples = buildPencilSamples(
                        for: pencil, event: event, on: surface, of: desk)
                    var ups = tablet.touchEnded(samples: samples)
                    if !isPencilHovering {
                        ups += tablet.leave()
                    }
                    return ups
                }
            }
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
            guard case .open = running else {
                pressing = .away
                activePencilTouch = nil
                tablet.reset()
                drawCursor()
                return
            }
            if indirectTouch(in: touches) != nil {
                pressing = .away
                if case .awaitingClipboard(let button, let at, let pendingStamp, _) = mousePasteGate {
                    mousePasteGate = .awaitingClipboard(
                        button: button, at: at, stamp: pendingStamp, released: true)
                }
                say(pointer.releaseAllButtons())
                drawCursor()
            }
            if pencilTouch(in: touches) != nil {
                activePencilTouch = nil
                var ups = tablet.touchCancelled()
                if !isPencilHovering {
                    ups += tablet.leave()
                }
                say(ups)
            }
        }

        // MARK: Direct finger tap, long-press, and 1-finger drag

        @objc private func fingerPressed(_ recognizer: UIGestureRecognizer) {
            guard !isPencilTouching, !isPencilHovering else { return }
            releaseStaleTabletProximityIfNeeded()
            guard case let (press, button)? = presses[recognizer] else { return }
            let stamp: Stamp
            switch (press, recognizer.state) {
            case (.tap, .ended):
                switch measuring {
                case .off: stamp = .untimed
                case .on(_, _, let witness): stamp = .event(.pointer, witness.lifted)
                }
            case (.hold, .began):
                stamp = .untimed
            case (.tap, _), (.hold, _):
                return
            }
            let location = recognizer.location(in: self)
            switch button {
            case .tertiary:
                offerClipboard(
                    trigger: .explicitPaste,
                    allowAsyncImage: true,
                    then: { [weak self] _ in
                        guard let self else { return }
                        self.withPoint(at: location, stamp) { place, surface, desk in
                            self.pointer.click(.tertiary, at: place, on: surface, of: desk)
                        }
                    })
            case .secondary:
                offerClipboard(
                    trigger: .automatic,
                    allowAsyncImage: true,
                    then: { [weak self] _ in
                        guard let self else { return }
                        self.withPoint(at: location, stamp) { place, surface, desk in
                            self.pointer.click(.secondary, at: place, on: surface, of: desk)
                        }
                    })
            case .primary, .back, .forward:
                withPoint(at: location, stamp) { place, surface, desk in
                    pointer.click(button, at: place, on: surface, of: desk)
                }
            }
        }

        @objc private func fingerSlid(_ pan: UIPanGestureRecognizer) {
            guard !isPencilTouching, !isPencilHovering else { return }
            releaseStaleTabletProximityIfNeeded()
            switch slides[pan] {
            case .drag(let button)?: handleDrag(button, pan)
            case .pan?: handleFingerPan(pan)
            case nil: break
            }
        }

        private func handleDrag(_ button: Button, _ pan: UIPanGestureRecognizer) {
            if longPressRecognizers.contains(where: { $0.state == .began || $0.state == .changed }) {
                return
            }
            let at = pan.location(in: self)
            switch pan.state {
            case .began:
                let moved = pan.translation(in: self)
                withPoint(at: at) { place, surface, desk in
                    guard let start = try? place.before(dx: moved.x, dy: moved.y) else { return [] }
                    return pointer.slideBegan(button, from: start, to: place, on: surface, of: desk)
                }
            case .changed:
                withPoint(at: at) { place, surface, desk in
                    pointer.move(to: place, on: surface, of: desk)
                }
            case .ended:
                withPoint(at: at) { place, surface, desk in
                    pointer.release(button, at: place, on: surface, of: desk)
                }
            case .cancelled, .failed:
                say(pointer.releaseAllButtons())
            case .possible:
                break
            @unknown default:
                break
            }
        }
    }
#endif
