#if canImport(UIKit)
    import Foundation
    import Skiff
    import SkiffVideoToolbox
    import SkiffWire
    import UIKit
    import UniformTypeIdentifiers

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
            if case .requested = micState {
                say([.mic(.on)])
            }
            offerClipboard(trigger: .automatic, allowAsyncImage: true)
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

        /// Immediately pushes `text` (or reads `UIPasteboard.general` when nil) as `Up.selection`
        /// on the active session — used by Skiff's in-app `WKWebView` surface on "Copy notes"
        /// for instant, zero-prompt clipboard handoff to the desktop.
        func pushClipboardText(_ text: String?) {
            if let text {
                guard !text.isEmpty else { return }
                UIPasteboard.general.string = text
                guard let selection = ClipboardMIME.buildSelection(
                    from: [("text/plain", .text(text))])
                else { return }
                if case .open(let active) = running {
                    let newCount = UIPasteboard.general.changeCount
                    _ = Self.clipboardRegister.recordLocal(
                        selection, changeCount: newCount, sessionID: active.id)
                    say([.selection(selection)])
                }
                return
            }
            offerClipboard(trigger: .explicitPaste, allowAsyncImage: false)
        }

        /// Immediately pushes lossless PNG bytes as `Up.selection(image/png)` on the active
        /// session (and records the local pasteboard write so automatic sync won't prompt).
        func pushClipboardPNG(_ pngData: Data) {
            guard !pngData.isEmpty else { return }
            UIPasteboard.general.setData(pngData, forPasteboardType: UTType.png.identifier)
            guard let selection = ClipboardMIME.buildSelection(
                from: [("image/png", .bytes(pngData))])
            else { return }
            if case .open(let active) = running {
                let newCount = UIPasteboard.general.changeCount
                _ = Self.clipboardRegister.recordLocal(
                    selection, changeCount: newCount, sessionID: active.id)
                say([.selection(selection)])
            }
        }

        /// Syncs `UIPasteboard.general` to the remote desktop before invoking `afterSync`.
        ///
        /// If the clipboard is already synced, cached, concealed, or empty, `afterSync` runs
        /// synchronously (after emitting any cached `Up.selection`). If an off-main-actor read is
        /// required, invokes `onAsync` immediately before returning `true`, then runs `afterSync`
        /// strictly after `Up.selection` has been enqueued on the control stream.
        @discardableResult
        func offerClipboard(
            trigger: ClipboardTrigger,
            allowAsyncImage: Bool = false,
            onAsync: (() -> Void)? = nil,
            then afterSync: (@MainActor (ClipboardSyncOutcome) -> Void)? = nil
        ) -> Bool {
            guard case .open(let active) = running else {
                afterSync?(.unchanged)
                return false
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
                afterSync?(.unchanged)
                return false
            case .send(let cached):
                say([.selection(cached)])
                afterSync?(.synced)
                return false
            case .readNeeded:
                break
            }

            guard sceneActivity == .foregroundActive,
                window?.windowScene?.activationState == .foregroundActive
            else {
                afterSync?(.unchanged)
                return false
            }
            if board.isConcealed {
                Self.clipboardRegister.recordConcealed(changeCount: count)
                afterSync?(.unchanged)
                return false
            }
            if !board.hasReadableContent {
                Self.clipboardRegister.recordEmpty(changeCount: count)
                afterSync?(.unchanged)
                return false
            }
            // Deduplicate concurrent off-main-actor reads for the same (sessionID, changeCount)
            // without dropping explicit-paste continuations waiting on this read.
            if case .reading(let activeSessionID, let activeCount, let task, var continuations) =
                clipboardRead,
                activeSessionID == sessionID,
                activeCount == count
            {
                onAsync?()
                if let afterSync {
                    continuations.append(afterSync)
                    clipboardRead = .reading(
                        sessionID: activeSessionID,
                        changeCount: activeCount,
                        task: task,
                        continuations: continuations)
                }
                return true
            }

            clipboardRead.cancel()
            onAsync?()
            let transcodeImages = allowAsyncImage || board.needsAsyncImageTranscode
            let task = Task.detached(priority: .userInitiated) { [weak self] in
                let result = DevicePasteboard.readSelectionOffMain(
                    allowImageTranscode: transcodeImages)
                await MainActor.run { [weak self] in
                    guard let self else { return }
                    let continuations: [@MainActor (ClipboardSyncOutcome) -> Void]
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
                    let outcome: ClipboardSyncOutcome
                    if DevicePasteboard().changeCount == count {
                        switch result {
                        case .selection(let selection):
                            if Self.clipboardRegister.recordLocal(
                                selection, changeCount: count, sessionID: sessionID)
                            {
                                self.say([.selection(selection)])
                            }
                            outcome = .synced
                        case .empty:
                            Self.clipboardRegister.recordEmpty(changeCount: count)
                            outcome = .unchanged
                        case .denied:
                            Self.clipboardRegister.recordDenied(changeCount: count)
                            outcome = .denied
                        }
                    } else {
                        outcome = .unchanged
                    }
                    for run in continuations {
                        run(outcome)
                    }
                }
            }
            clipboardRead = .reading(
                sessionID: sessionID,
                changeCount: count,
                task: task,
                continuations: afterSync.map { [$0] } ?? [])
            return true
        }
    }
#endif
