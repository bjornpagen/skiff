#if canImport(UIKit)
    import UIKit
    import Voxl
    import VoxlVideoToolbox
    import VoxlWire

    extension ScreenView {
        func handleFrameNotice(_ notice: SampleBufferPresenter.FrameNotice) {
            guard let active = running.activeSession,
                active.id == notice.sessionID
            else { return }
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
            showing.receiveFrame(notice.desk)
            lay()
            if notice.isFirstFrame {
                mark()
                active.onLive()
            } else if case .stale = was {
                mark()
            }
        }

        func sessionOpened(_ open: Open, sessionID: UInt64) {
            guard case .connecting(let session) = running, session.id == sessionID else { return }
            running = .open(session)
            let was = showing
            showing.opened()
            if showing != was {
                mark()
            }
            if micWanted {
                say([.mic(.on)])
            }
            offerClipboard(allowAsyncImage: true)
        }

        func notifyEvent(_ event: ViewerEvent, sessionID: UInt64) {
            guard let active = running.activeSession, active.id == sessionID else { return }
            active.onEvent(event)
        }

        func rest() {
            showing.sessionStopped()
        }

        func mark() {
            switch (showing, running) {
            case (.nothing(let awaits), .unseen), (.nothing(let awaits), .connecting),
                (.nothing(let awaits), .open):
                waiting.configuration?.title =
                    awaits == .open ? "Connecting to the desktop" : "Waiting for the picture"
                waiting.isHidden = false
            case (.stale, .unseen), (.stale, .connecting), (.stale, .open):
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
                CATransaction.begin()
                CATransaction.setDisableActions(true)
                pictureLayer.opacity = 1
                CATransaction.commit()
            }
        }

        func lay() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            showing.lay { place($0) }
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

        func receiveSelection(_ selection: Selection, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            Self.clipboardRegister.take(selection, into: DevicePasteboard())
        }

        func offerClipboard(allowAsyncImage: Bool = false) {
            guard sceneActivity == .foregroundActive,
                window?.windowScene?.activationState == .foregroundActive,
                case .open(let active) = running
            else { return }
            let board = DevicePasteboard()
            let count = board.changeCount
            if let selection = Self.clipboardRegister.offer(
                board, session: running.clipboardSessionState)
            {
                say([.selection(selection)])
                return
            }
            guard allowAsyncImage, !board.isConcealed, board.needsAsyncImageTranscode,
                let image = board.snapshotImage()
            else { return }
            let sessionID = active.id
            Task.detached(priority: .userInitiated) { [weak self] in
                guard let png = image.pngData(), !png.isEmpty,
                    let selection = ClipboardMIME.buildSelection(from: [("image/png", .bytes(png))])
                else { return }
                await MainActor.run { [weak self] in
                    guard let self,
                        case .open(let current) = self.running,
                        current.id == sessionID,
                        DevicePasteboard().changeCount == count
                    else { return }
                    if Self.clipboardRegister.recordLocal(
                        selection, changeCount: count, sessionID: sessionID)
                    {
                        self.say([.selection(selection)])
                    }
                }
            }
        }

        @objc func pasteboardChanged(_ notification: Notification) {
            Task { [weak self] in self?.offerClipboard(allowAsyncImage: true) }
        }
    }
#endif
