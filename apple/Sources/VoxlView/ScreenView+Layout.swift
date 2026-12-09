#if canImport(UIKit)
    import UIKit
    import Voxl
    import VoxlVideoToolbox
    import VoxlWire

    extension ScreenView {
        func handleFrameNotice(_ notice: SampleBufferPresenter.FrameNotice) {
            if case .on(let stopwatch, let readout, _) = measuring,
                stopwatch.showed(pipeUs: notice.pipeUs)
            {
                readout.configuration?.attributedTitle = AttributedString(
                    stopwatch.report,
                    attributes: AttributeContainer([
                        .font: UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
                    ]))
            }
            let was = showing
            showing = .live(notice.desk, .nowhere)
            lay()
            if notice.isFirstFrame {
                mark()
                if case .running(_, _, let onLive, _, _) = running {
                    onLive()
                }
            } else if case .stale = was {
                mark()
            }
        }

        func sessionOpened(_ open: Open) {
            if case .nothing(.open) = showing {
                showing = .nothing(.picture)
                mark()
            }
            if micWanted {
                say([.mic(.on)])
            }
        }

        func notifyEvent(_ event: ViewerEvent) {
            if case .running(_, _, _, let onEvent, _) = running {
                onEvent(event)
            }
        }

        func rest() {
            if case .live(let desk, let drawn) = showing {
                showing = .stale(desk, drawn)
            }
        }

        func mark() {
            switch (showing, running) {
            case (.nothing(let awaits), .unseen), (.nothing(let awaits), .running):
                waiting.configuration?.title =
                    awaits == .open ? "Connecting to the desktop" : "Waiting for the picture"
                waiting.isHidden = false
            case (.stale, .unseen), (.stale, .running):
                waiting.configuration?.title = nil
                waiting.isHidden = false
            case (.nothing, .detached), (.stale, .detached), (.live, _):
                waiting.isHidden = true
            }
            switch showing {
            case .nothing:
                break
            case .stale:
                CATransaction.begin()
                CATransaction.setDisableActions(true)
                pictureLayer.opacity = Self.dimmedOpacity
                CATransaction.commit()
            case .live:
                pictureLayer.opacity = 1
            }
        }

        func lay() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            switch showing {
            case .nothing: break
            case .stale(let desk, _): showing = .stale(desk, place(desk))
            case .live(let desk, _): showing = .live(desk, place(desk))
            }
            CATransaction.commit()
            drawCursor()
        }

        private func place(_ desk: Desk) -> Drawn {
            let left = room.layoutFrame.size
            let size = WindowSize(width: left.width, height: left.height)
            do throws(NotASize) {
                let fit = try Fit(desk, in: size, pixelsPerPoint: traitCollection.displayScale)
                let surface = fit.surface
                pictureLayer.frame = CGRect(
                    x: surface.left, y: surface.top, width: surface.width, height: surface.height)
                pictureLayer.isHidden = false
                return .at(fit)
            } catch {
                pictureLayer.isHidden = true
                return .nowhere
            }
        }

        // MARK: Clipboard

        func receiveSelection(_ selection: Selection) {
            Self.clipboardRegister.take(selection, into: DevicePasteboard())
        }

        func offerClipboard() {
            guard case .running = running,
                window?.windowScene?.activationState == .foregroundActive
            else { return }
            if let selection = Self.clipboardRegister.offer(DevicePasteboard()) {
                say([.selection(selection)])
            }
        }

        @objc func pasteboardChanged(_ notification: Notification) {
            Task { [weak self] in self?.offerClipboard() }
        }
    }
#endif
