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

        private static func scrollPhase(for state: UIGestureRecognizer.State) -> ScrollPhase? {
            switch state {
            case .began: .began
            case .changed: .changed
            case .ended: .ended
            case .cancelled, .failed: .cancelled
            case .possible: nil
            @unknown default: nil
            }
        }

        private func consumeTranslation(of pan: UIPanGestureRecognizer) -> CGPoint {
            let delta = pan.translation(in: self)
            pan.setTranslation(.zero, in: self)
            return delta
        }

        func handleFingerPan(_ pan: UIPanGestureRecognizer) {
            if pan.state == .began {
                fingersPanAt = .at(pan.location(in: self))
            }
            guard let phase = Self.scrollPhase(for: pan.state),
                case .at(let anchor) = fingersPanAt
            else { return }
            let delta = consumeTranslation(of: pan)
            if phase == .ended || phase == .cancelled {
                fingersPanAt = .away
            }
            withPoint(at: anchor, .event(.scroll, Stopwatch.began())) { place, surface, desk in
                pointer.continuousScroll(
                    dx: -delta.x, dy: -delta.y, phase: phase, at: place, on: surface, of: desk)
            }
        }

        @objc private func continuousScrolled(_ pan: UIPanGestureRecognizer) {
            guard let phase = Self.scrollPhase(for: pan.state) else { return }
            let delta = consumeTranslation(of: pan)
            withLiveDesktop(.event(.scroll, Stopwatch.began())) { surface, desk in
                pointer.continuousScroll(
                    dx: -delta.x, dy: -delta.y, phase: phase, at: nil, on: surface, of: desk)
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
