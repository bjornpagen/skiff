#if canImport(UIKit)
    import Skiff
    import SkiffWire
    import UIKit

    extension ScreenView {
        /// Single derived cursor visibility & layer geometry from `(look, showing, indirectMouse)`.
        var cursorPresentation: CursorPresentation {
            switch (look, showing) {
            case (.image(_, let image), .live(_, .at(let fit))):
                if let point = indirectMouse.location {
                    let drawn = image.drawn(atScale: fit.scale)
                    let frame = CGRect(
                        x: point.x - drawn.hotX,
                        y: point.y - drawn.hotY,
                        width: drawn.width,
                        height: drawn.height)
                    return .customImage(frame: frame)
                }
                return .customImage(frame: nil)
            case (.hidden, _):
                return .hidden
            case (.system, _), (.image, .nothing), (.image, .stale), (.image, .live(_, .nowhere)):
                return .systemPointer
            }
        }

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
            let next = cursorPresentation
            guard next != appliedCursorPresentation else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            switch next {
            case .customImage(let frame?):
                cursorLayer.frame = frame
                cursorLayer.isHidden = false
            case .systemPointer, .hidden, .customImage(nil):
                cursorLayer.isHidden = true
            }
            CATransaction.commit()
            if next.hidesSystemPointer != appliedCursorPresentation.hidesSystemPointer {
                pointerInteraction.invalidate()
            }
            appliedCursorPresentation = next
        }

        func pointerInteraction(
            _ interaction: UIPointerInteraction, styleFor region: UIPointerRegion
        ) -> UIPointerStyle? {
            cursorPresentation.hidesSystemPointer ? .hidden() : nil
        }
    }
#endif
