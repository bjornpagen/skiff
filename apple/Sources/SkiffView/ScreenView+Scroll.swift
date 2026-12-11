#if canImport(UIKit)
    import Skiff
    import SkiffWire
    import UIKit

    extension ScreenView {
        func makeScrollRecognizers() -> [UIGestureRecognizer] {
            let continuous = UIPanGestureRecognizer(
                target: self, action: #selector(continuousScrolled(_:)))
            continuous.allowedScrollTypesMask = .continuous
            continuous.allowedTouchTypes = []

            let discrete = UIPanGestureRecognizer(
                target: self, action: #selector(discreteScrolled(_:)))
            discrete.allowedScrollTypesMask = .discrete
            discrete.allowedTouchTypes = []

            return [continuous, discrete]
        }

        private func consumeTranslation(of pan: UIPanGestureRecognizer) -> CGPoint {
            let delta = pan.translation(in: self)
            pan.setTranslation(.zero, in: self)
            return delta
        }

        private func sendContinuousScroll(
            state: UIGestureRecognizer.State,
            dx: Double,
            dy: Double,
            at place: Place?,
            on surface: Surface,
            of desk: Desk
        ) -> [Up] {
            switch state {
            case .began:
                pointer.continuousScroll(
                    dx: dx, dy: dy, phase: .began, at: place, on: surface, of: desk)
            case .changed:
                pointer.continuousScroll(
                    dx: dx, dy: dy, phase: .changed, at: place, on: surface, of: desk)
            case .ended:
                pointer.continuousScroll(
                    dx: dx, dy: dy, phase: .ended, at: place, on: surface, of: desk)
            case .cancelled, .failed:
                pointer.continuousScroll(
                    dx: dx, dy: dy, phase: .cancelled, at: place, on: surface, of: desk)
            case .possible:
                []
            @unknown default:
                []
            }
        }

        func handleFingerPan(_ pan: UIPanGestureRecognizer) {
            let state = pan.state
            switch state {
            case .began:
                fingerPanAnchor = pan.location(in: self)
            case .changed, .ended, .cancelled, .failed:
                break
            case .possible:
                return
            @unknown default:
                return
            }
            guard let anchor = fingerPanAnchor else { return }
            let delta = consumeTranslation(of: pan)
            if state == .ended || state == .cancelled || state == .failed {
                fingerPanAnchor = nil
            }
            withPoint(at: anchor, .event(.scroll, Stopwatch.began())) { place, surface, desk in
                sendContinuousScroll(
                    state: state,
                    dx: -delta.x,
                    dy: -delta.y,
                    at: place,
                    on: surface,
                    of: desk)
            }
        }

        @objc private func continuousScrolled(_ pan: UIPanGestureRecognizer) {
            let state = pan.state
            guard state == .began || state == .changed || state == .ended || state == .cancelled
                || state == .failed
            else { return }
            let delta = consumeTranslation(of: pan)
            withLiveDesktop(.event(.scroll, Stopwatch.began())) { surface, desk in
                sendContinuousScroll(
                    state: state,
                    dx: -delta.x,
                    dy: -delta.y,
                    at: nil,
                    on: surface,
                    of: desk)
            }
        }

        @objc private func discreteScrolled(_ pan: UIPanGestureRecognizer) {
            guard pan.state == .began || pan.state == .changed || pan.state == .ended
                || pan.state == .cancelled
            else { return }
            let delta = consumeTranslation(of: pan)
            let ended = pan.state == .ended || pan.state == .cancelled
            withLiveDesktop(.event(.scroll, Stopwatch.began())) { surface, desk in
                pointer.discreteScrollPoints(
                    dx: -Double(delta.x),
                    dy: -Double(delta.y),
                    ended: ended,
                    at: nil,
                    on: surface,
                    of: desk)
            }
        }
    }
#endif
