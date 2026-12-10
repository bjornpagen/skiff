#if canImport(UIKit)
    import Skiff
    import SkiffWire
    import UIKit

    extension ScreenView {
        func updateCursor(_ cursor: SkiffWire.Cursor, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            switch cursor {
            case .hidden:
                look = .hidden
            case .image(let image):
                look = image.cgImage().map { .image($0, image) } ?? .system
            }
            switch look {
            case .system, .hidden:
                cursorLayer.contents = nil
            case .image(let cgImage, _):
                cursorLayer.contents = cgImage
            }
            drawCursor()
        }

        func drawCursor() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            let hides: Bool
            switch (look, showing) {
            case (.image(_, let image), .live(_, .at(let fit))):
                hides = true
                let place: Pointing
                switch pressing {
                case .at: place = pressing
                case .away: place = hovering
                }
                switch place {
                case .away:
                    cursorLayer.isHidden = true
                case .at(let point):
                    let drawn = image.drawn(atScale: fit.scale)
                    cursorLayer.frame = CGRect(
                        x: point.x - drawn.hotX,
                        y: point.y - drawn.hotY,
                        width: drawn.width,
                        height: drawn.height)
                    cursorLayer.isHidden = false
                }
            case (.hidden, _):
                hides = true
                cursorLayer.isHidden = true
            case (.system, _), (.image, .nothing), (.image, .stale), (.image, .live(_, .nowhere)):
                hides = false
                cursorLayer.isHidden = true
            }
            CATransaction.commit()
            if hides != hidesPointer {
                hidesPointer = hides
                pointerInteraction.invalidate()
            }
        }

        func pointerInteraction(
            _ interaction: UIPointerInteraction, styleFor region: UIPointerRegion
        ) -> UIPointerStyle? {
            hidesPointer ? .hidden() : nil
        }
    }
#endif
