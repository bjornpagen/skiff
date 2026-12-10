#if canImport(UIKit)
    import Skiff
    import SkiffVideoToolbox
    import SkiffWire
    import UIKit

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
            offerClipboard(trigger: .cachedOnly)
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

        // MARK: Clipboard (off-main-actor reads + HEIC/TIFF -> PNG transcode + denied caching)

        func receiveSelection(_ selection: Selection, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            Self.clipboardRegister.take(selection, into: DevicePasteboard())
        }

        func offerClipboard(
            trigger: ClipboardTrigger,
            allowAsyncImage: Bool = false,
            then afterSync: (@MainActor () -> Void)? = nil
        ) {
            guard case .open(let active) = running else {
                afterSync?()
                return
            }
            let board = DevicePasteboard()
            let count = board.changeCount
            let sessionID = active.id

            switch Self.clipboardRegister.lookup(
                changeCount: count,
                session: running.clipboardSessionState,
                trigger: trigger)
            {
            case .skip:
                afterSync?()
                return
            case .send(let cached):
                say([.selection(cached)])
                afterSync?()
                return
            case .readNeeded:
                break
            }

            guard sceneActivity == .foregroundActive,
                window?.windowScene?.activationState == .foregroundActive
            else {
                afterSync?()
                return
            }
            if board.isConcealed {
                Self.clipboardRegister.recordConcealed(changeCount: count)
                afterSync?()
                return
            }
            if !board.hasReadableContent {
                Self.clipboardRegister.recordEmpty(changeCount: count)
                afterSync?()
                return
            }
            // Deduplicate concurrent off-main-actor reads for the same (sessionID, changeCount)
            // without dropping explicit-paste continuations waiting on this read.
            if case .reading(let activeSessionID, let activeCount, let task, var continuations) =
                clipboardRead,
                activeSessionID == sessionID,
                activeCount == count
            {
                if let afterSync {
                    continuations.append(afterSync)
                    clipboardRead = .reading(
                        sessionID: activeSessionID,
                        changeCount: activeCount,
                        task: task,
                        continuations: continuations)
                }
                return
            }

            clipboardRead.cancel()
            let transcodeImages = allowAsyncImage || board.needsAsyncImageTranscode
            let task = Task.detached(priority: .userInitiated) { [weak self] in
                let result = DevicePasteboard.readSelectionOffMain(
                    allowImageTranscode: transcodeImages)
                await MainActor.run { [weak self] in
                    guard let self else { return }
                    let continuations: [@MainActor () -> Void]
                    if case .reading(let activeSessionID, let activeCount, _, let pending) =
                        self.clipboardRead,
                        activeSessionID == sessionID,
                        activeCount == count
                    {
                        continuations = pending
                        self.clipboardRead = .idle
                    } else {
                        continuations = []
                    }
                    guard !Task.isCancelled,
                        case .open(let current) = self.running,
                        current.id == sessionID
                    else { return }
                    if DevicePasteboard().changeCount == count {
                        switch result {
                        case .selection(let selection):
                            if Self.clipboardRegister.recordLocal(
                                selection, changeCount: count, sessionID: sessionID)
                            {
                                self.say([.selection(selection)])
                            }
                        case .empty:
                            Self.clipboardRegister.recordEmpty(changeCount: count)
                        case .denied:
                            Self.clipboardRegister.recordDenied(changeCount: count)
                        }
                    }
                    for run in continuations {
                        run()
                    }
                }
            }
            clipboardRead = .reading(
                sessionID: sessionID,
                changeCount: count,
                task: task,
                continuations: afterSync.map { [$0] } ?? [])
        }
    }
#endif
