#if canImport(UIKit)
    import UIKit
    import Voxl
    import VoxlWire

    extension ScreenView {
        func gestureRecognizer(
            _ recognizer: UIGestureRecognizer, shouldReceive touch: UITouch
        ) -> Bool {
            !(touch.view is UIControl)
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
            let hoverTouchTypes = [
                NSNumber(value: UITouch.TouchType.indirectPointer.rawValue),
                NSNumber(value: UITouch.TouchType.pencil.rawValue),
            ]
            let hover = UIHoverGestureRecognizer(target: self, action: #selector(hovered(_:)))
            hover.allowedTouchTypes = hoverTouchTypes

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

            for rec in [hover] + scrollRecognizers + touches {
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

        // MARK: Hover, indirect mouse/trackpad & Apple Pencil

        @objc private func hovered(_ hover: UIHoverGestureRecognizer) {
            switch hover.state {
            case .began, .changed:
                let at = hover.location(in: self)
                hovering = .at(at)
                withPoint(at: at) { place, surface, desk in
                    pointer.move(to: place, on: surface, of: desk)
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

        private func indirectTouch(in touches: Set<UITouch>) -> UITouch? {
            touches.first { $0.type == .indirectPointer }
        }

        private func pencilTouch(in touches: Set<UITouch>) -> UITouch? {
            touches.first { $0.type == .pencil }
        }

        private func handleIndirectMouse(
            _ touches: Set<UITouch>, _ event: UIEvent?, _ stamp: Stamp = .untimed
        ) {
            guard let touch = indirectTouch(in: touches), let event else { return }
            let at = touch.location(in: self)
            pressing = .at(at)
            let held = Button.down(inMouseMask: event.buttonMask.rawValue)
            let newlyPressed = held.subtracting(pointer.heldButtons)
            if newlyPressed.contains(.secondary) || newlyPressed.contains(.tertiary) {
                offerClipboard()
            }
            withPoint(at: at, stamp) { place, surface, desk in
                pointer.mouse(at: place, holding: held, on: surface, of: desk)
            }
            drawCursor()
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
            takeKeys()
            boostPace()
            // O(1) changeCount check catches Split View / Stage Manager / Universal Clipboard
            // copies from Safari the instant the user touches Voxl.
            offerClipboard()
            let stamp: Stamp = event.map { .event(.pointer, $0.timestamp) } ?? .untimed
            if indirectTouch(in: touches) != nil {
                handleIndirectMouse(touches, event, stamp)
            } else if let pencil = pencilTouch(in: touches) {
                let at = pencil.location(in: self)
                pressing = .at(at)
                withPoint(at: at, stamp) { place, surface, desk in
                    pointer.pencilBegan(at: place, on: surface, of: desk)
                }
                drawCursor()
            }
        }

        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
            if indirectTouch(in: touches) != nil {
                handleIndirectMouse(touches, event)
            } else if let pencil = pencilTouch(in: touches) {
                let at = pencil.location(in: self)
                pressing = .at(at)
                withPoint(at: at) { place, surface, desk in
                    pointer.pencilMoved(to: place, on: surface, of: desk)
                }
                drawCursor()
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
                withPoint(at: at) { place, surface, desk in
                    pointer.mouse(at: place, holding: remaining, on: surface, of: desk)
                }
                drawCursor()
            } else if let pencil = pencilTouch(in: touches) {
                let at = pencil.location(in: self)
                pressing = .away
                withPoint(at: at) { place, surface, desk in
                    pointer.pencilEnded(at: place, on: surface, of: desk)
                }
                drawCursor()
            }
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
            guard case .open = running else {
                pressing = .away
                drawCursor()
                return
            }
            if indirectTouch(in: touches) != nil {
                pressing = .away
                say(pointer.releaseAllButtons())
                drawCursor()
            } else if pencilTouch(in: touches) != nil {
                pressing = .away
                say(pointer.releaseAllButtons())
                drawCursor()
            }
        }

        // MARK: Direct finger tap, long-press, and 1-finger drag

        @objc private func fingerPressed(_ recognizer: UIGestureRecognizer) {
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
            if button == .secondary || button == .tertiary {
                offerClipboard()
            }
            withPoint(at: recognizer.location(in: self), stamp) { place, surface, desk in
                pointer.click(button, at: place, on: surface, of: desk)
            }
        }

        @objc private func fingerSlid(_ pan: UIPanGestureRecognizer) {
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
