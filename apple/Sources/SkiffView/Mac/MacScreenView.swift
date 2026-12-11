#if canImport(AppKit) && !canImport(UIKit)
    import AVFoundation
    import AppKit
    import Foundation
    import Skiff
    import SkiffVideoToolbox
    import SkiffWire
    import UniformTypeIdentifiers

    /// Bridges `NSPasteboard.general` to canonical bare MIME `SkiffWire.Selection`.
    struct MacPasteboard: Skiff.Pasteboard {
        private static let concealedType = NSPasteboard.PasteboardType(
            "org.nspasteboard.ConcealedType")
        private static let transcodeImageMimes: Set<String> = [
            "image/heic",
            "image/heif",
            "image/tiff",
            "image/bmp",
            "image/x-ms-bmp",
        ]

        private let board = NSPasteboard.general

        var changeCount: Int { board.changeCount }

        var isConcealed: Bool {
            board.types?.contains(Self.concealedType) ?? false
        }

        func readSelection() -> PasteboardRead {
            guard let types = board.types, !types.isEmpty else { return .empty }
            var candidates: [(mime: String, payload: RepresentationPayload)] = []
            var hasCompressedImage = false
            var hasTranscodableImage = false

            if let text = board.string(forType: .string), !text.isEmpty {
                candidates.append(("text/plain", .text(text)))
            }

            for type in types {
                guard let utType = UTType(type.rawValue),
                    let mime = ClipboardMIME.mime(for: utType)
                else { continue }
                if mime == ClipboardMIME.plainText && !candidates.isEmpty { continue }
                if mime == ClipboardMIME.png || mime == ClipboardMIME.jpeg {
                    hasCompressedImage = true
                }
                if Self.transcodeImageMimes.contains(mime.rawValue) {
                    hasTranscodableImage = true
                    continue
                }
                guard let raw = board.data(forType: type), !raw.isEmpty else { continue }
                if mime.isText {
                    if let str = String(data: raw, encoding: .utf8), !str.isEmpty {
                        candidates.append((mime.rawValue, .text(str)))
                    }
                } else {
                    candidates.append((mime.rawValue, .bytes(raw)))
                }
            }

            if !hasCompressedImage && hasTranscodableImage {
                if let tiff = board.data(forType: .tiff),
                    let rep = NSBitmapImageRep(data: tiff),
                    let png = rep.representation(using: .png, properties: [:]),
                    !png.isEmpty
                {
                    candidates.append(("image/png", .bytes(png)))
                }
            }

            guard let selection = ClipboardMIME.buildSelection(from: candidates) else {
                return .empty
            }
            return .selection(selection)
        }

        func write(_ selection: Selection) {
            var written = false
            board.declareTypes([], owner: nil)
            for rep in selection.representations {
                guard let utType = ClipboardMIME.utType(for: rep.mime) else { continue }
                let pbType = NSPasteboard.PasteboardType(utType.identifier)
                switch rep.payload {
                case .text(let text):
                    if rep.mime == ClipboardMIME.plainText {
                        board.addTypes([.string], owner: nil)
                        board.setString(text, forType: .string)
                    } else {
                        board.addTypes([pbType], owner: nil)
                        board.setString(text, forType: pbType)
                    }
                    written = true
                case .bytes(let data):
                    board.addTypes([pbType], owner: nil)
                    board.setData(data, forType: pbType)
                    written = true
                }
            }
            if !written {
                board.clearContents()
            }
        }
    }

    /// Weak `Viewer` adapter bridging `Driver` callbacks onto `@MainActor` `MacScreenView`,
    /// tagged with `sessionID` so a closing session never delivers stale callbacks.
    @MainActor
    final class MacOnlooker: Viewer {
        private weak var screen: MacScreenView?
        private let sessionID: UInt64

        init(_ screen: MacScreenView, sessionID: UInt64) {
            self.screen = screen
            self.sessionID = sessionID
        }

        func opened(_ open: Open) async {
            screen?.sessionOpened(open, sessionID: sessionID)
        }

        func cursor(_ cursor: SkiffWire.Cursor) async {
            screen?.updateCursor(cursor, sessionID: sessionID)
        }

        func selection(_ selection: Selection) async {
            screen?.receiveSelection(selection, sessionID: sessionID)
        }

        func openTarget(_ target: OpenTarget) async {
            screen?.notifyEvent(.open(target), sessionID: sessionID)
        }

        func audioStatus(_ status: AudioStatus) async {
            screen?.updateAudioStatus(status, sessionID: sessionID)
        }

        func micStatus(_ status: AudioStatus) async {
            screen?.updateMicStatus(status, sessionID: sessionID)
        }
    }

    /// Native macOS AppKit desktop viewer backed by a flipped layer-hosted `NSView`,
    /// `AVSampleBufferDisplayLayer`, off-main-thread `SampleBufferPresenter`, native `NSCursor`,
    /// `NSPasteboard`, and full `NSEvent` keyboard + mouse/trackpad + Wacom/Sidecar tablet input.
    @MainActor
    final class MacScreenView: NSView {
        static let dimmedOpacity: Float = 0.45

        struct ActiveSession {
            let id: UInt64
            let inputs: AsyncStream<SessionInput>.Continuation
            let onLive: @MainActor @Sendable () -> Void
            let onEvent: @MainActor @Sendable (ViewerEvent) -> Void
            let onEnd: @MainActor @Sendable (End) -> Void
        }

        enum Running {
            case detached
            case unseen(SessionAttachment)
            case connecting(ActiveSession)
            case open(ActiveSession)

            var activeSession: ActiveSession? {
                switch self {
                case .detached, .unseen: nil
                case .connecting(let session), .open(let session): session
                }
            }

            var clipboardSessionState: ClipboardRegister.SessionState {
                switch self {
                case .detached, .unseen: .detached
                case .connecting(let session): .connecting(session.id)
                case .open(let session): .open(session.id)
                }
            }
        }

        private enum CursorLook {
            case system
            case hidden
            case image(CGImage, CursorImage)
        }

        private static let invisibleCursor: NSCursor = {
            let image = NSImage(size: NSSize(width: 1, height: 1))
            return NSCursor(image: image, hotSpot: .zero)
        }()

        // Standard NeXTSTEP / macOS device-dependent modifier masks in NSEvent.modifierFlags.
        private static let leftControlMask: UInt = 0x0001
        private static let leftShiftMask: UInt = 0x0002
        private static let rightShiftMask: UInt = 0x0004
        private static let leftCommandMask: UInt = 0x0008
        private static let rightCommandMask: UInt = 0x0010
        private static let leftAlternateMask: UInt = 0x0020
        private static let rightAlternateMask: UInt = 0x0040
        private static let rightControlMask: UInt = 0x2000

        private var running = Running.detached
        private var sight = Sight.hidden
        private var showing = ScreenShowing.nothing(.open)
        private var sceneActivity = SceneActivity.background

        private let pictureLayer = AVSampleBufferDisplayLayer()
        private lazy var presenter = SampleBufferPresenter(
            displayLayer: pictureLayer,
            onNotice: { [weak self] notice in
                Task { @MainActor [weak self] in
                    self?.handleFrameNotice(notice)
                }
            })

        private var cursorLook = CursorLook.system
        private var currentNSCursor: NSCursor = .arrow
        private var pointerInside = false
        private var trackingArea: NSTrackingArea?

        private var keyboard = Keyboard()
        private var pointer = Pointer()
        private var tablet = Tablet()

        private let audioPlayer = AudioPlayer()
        private let micCapture = MicCapture()
        private var audioState = AudioPlaybackState.muted
        private var micState = MicrophoneState.off

        private var windowObservers: [NSObjectProtocol] = []
        private static var clipboardRegister = ClipboardRegister()

        override var isFlipped: Bool { true }
        override var acceptsFirstResponder: Bool { true }

        override init(frame frameRect: NSRect) {
            super.init(frame: frameRect)
            let root = CALayer()
            root.backgroundColor = NSColor.black.cgColor
            layer = root
            wantsLayer = true
            pictureLayer.videoGravity = .resize
            pictureLayer.isHidden = true
            root.addSublayer(pictureLayer)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("MacScreenView is constructed programmatically")
        }

        isolated deinit {
            removeWindowObservers()
            micState.transition(to: .off)
            micCapture.stop()
            audioPlayer.stop()
            if let active = running.activeSession {
                active.inputs.finish()
            }
        }

        // MARK: Session lifecycle

        func attach(_ attachment: SessionAttachment) {
            switch running {
            case .connecting(let active) where active.id == attachment.id,
                .open(let active) where active.id == attachment.id:
                return
            case .unseen(let pending) where pending.id == attachment.id:
                return
            case .connecting, .open, .unseen:
                teardownSession(notifyEnd: nil, clearPicture: false)
            case .detached:
                break
            }
            showing.attach()
            running = .unseen(attachment)
            see()
            mark()
        }

        func detach(clearPicture: Bool = false) {
            teardownSession(notifyEnd: nil, clearPicture: clearPicture)
        }

        func close() {
            teardownSession(notifyEnd: .closed, clearPicture: true)
        }

        func setAudioEnabled(_ enabled: Bool) {
            switch (audioState, enabled) {
            case (.muted, true), (.backgroundSilenced, true):
                audioState = .enabled
                audioPlayer.setMuted(false)
                tell([.wantsAudio(true)])
            case (.enabled, false):
                audioState = .muted
                audioPlayer.setMuted(true)
                audioPlayer.stop()
                tell([.wantsAudio(false)])
            case (.backgroundSilenced, false):
                audioState = .muted
                audioPlayer.setMuted(true)
                audioPlayer.stop()
            case (.muted, false), (.enabled, true), (.unavailable, _):
                break
            }
        }

        func setMicEnabled(_ enabled: Bool) {
            switch (micState, enabled) {
            case (.off, true):
                micState.transition(to: .requested)
                say([.mic(.on)])
            case (.requested, false), (.awaitingPermission, false), (.capturing, false):
                micState.transition(to: .off)
                micCapture.stop()
                say([.mic(.off)])
            case (.off, false), (.requested, true), (.awaitingPermission, true),
                (.capturing, true), (.unavailable, _):
                break
            }
        }

        private func resetInputState() {
            _ = keyboard.leave()
            _ = pointer.leave()
            tablet.reset()
        }

        private func teardownSession(notifyEnd: End?, clearPicture: Bool) {
            let previous = running
            running = .detached

            micState.transition(to: .off)
            micCapture.stop()
            audioPlayer.stop()
            audioState.resetForSessionEnd(inBackground: sceneActivity == .background)
            resetInputState()

            let onEndCallback: (@MainActor @Sendable (End) -> Void)?
            switch previous {
            case .detached:
                onEndCallback = nil
            case .unseen(let pending):
                showing.sessionStopped()
                onEndCallback = pending.onEnd
            case .connecting(let active), .open(let active):
                presenter.endSession(id: active.id)
                audioPlayer.endSession(id: active.id)
                active.inputs.finish()
                showing.sessionStopped()
                onEndCallback = active.onEnd
            }

            if clearPicture {
                presenter.clearLastSample()
                showing = .nothing(.open)
                pictureLayer.isHidden = true
            }

            rebuildCursor()
            mark()

            if let end = notifyEnd, let onEndCallback {
                onEndCallback(end)
            }
        }

        private func begin(_ attachment: SessionAttachment, initialDisplay: DisplayWish) {
            resetInputState()
            audioState.prepareForForegroundSession()
            if case .unavailable = micState {
                micState.transition(to: .off)
            }
            let (stream, continuation) = AsyncStream.makeStream(of: SessionInput.self)
            let sessionID = attachment.id
            running = .connecting(
                ActiveSession(
                    id: sessionID,
                    inputs: continuation,
                    onLive: attachment.onLive,
                    onEvent: attachment.onEvent,
                    onEnd: attachment.onEnd))

            let presenter = self.presenter
            let alwaysNotify = attachment.diagnostics == .timings
            presenter.beginSession(id: sessionID, alwaysNotify: alwaysNotify)

            let wantsAudio = audioState.isEnabledForForeground
            audioPlayer.beginSession(id: sessionID)
            audioPlayer.setMuted(!wantsAudio)
            let audioSink = audioPlayer.output(forSession: sessionID)

            let rawDecoder = attachment.decoder { picture async throws(DecoderFault) in
                try presenter.present(picture, sessionID: sessionID)
            }
            let video: any VideoDecoder
            let transport: any Transport
            if attachment.diagnostics == .timings {
                let stopwatch = Stopwatch()
                video = TimedDecoder(timed: rawDecoder, stopwatch: stopwatch)
                transport = TimedTransport(timed: attachment.transport, stopwatch: stopwatch)
            } else {
                video = rawDecoder
                transport = attachment.transport
            }

            let viewer = MacOnlooker(self, sessionID: sessionID)

            Task { [weak self] in
                let end = await Driver.run(
                    over: transport,
                    video: video,
                    audio: audioSink,
                    viewer: viewer,
                    initialDisplay: initialDisplay,
                    watch: true,
                    wantsAudio: wantsAudio,
                    inputs: stream)
                self?.sessionEnded(id: sessionID, end: end)
            }
        }

        private func sessionEnded(id: UInt64, end: End) {
            guard running.activeSession?.id == id else { return }
            teardownSession(notifyEnd: end, clearPicture: false)
        }

        // MARK: Viewer callbacks

        func sessionOpened(_ open: Open, sessionID: UInt64) {
            guard case .connecting(let session) = running, session.id == sessionID else { return }
            running = .open(session)
            showing.opened()
            if case .requested = micState {
                say([.mic(.on)])
            }
            offerClipboard(trigger: .automatic)
        }

        func notifyEvent(_ event: ViewerEvent, sessionID: UInt64) {
            guard let active = running.activeSession, active.id == sessionID else { return }
            active.onEvent(event)
        }

        func updateAudioStatus(_ status: AudioStatus, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            switch status {
            case .unavailable:
                audioState = .unavailable(restoreOnReconnect: audioState.isControlLit)
                audioPlayer.stop()
            case .off, .active:
                if case .unavailable(let restore) = audioState {
                    if restore {
                        audioState = sceneActivity == .background ? .backgroundSilenced : .enabled
                        if audioState == .enabled {
                            audioPlayer.setMuted(false)
                        }
                    } else {
                        audioState = .muted
                    }
                }
            }
        }

        func updateMicStatus(_ status: AudioStatus, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            switch (micState, status) {
            case (_, .unavailable):
                micState.transition(to: .unavailable)
                micCapture.stop()
            case (.unavailable, .off), (.unavailable, .active):
                micState.transition(to: .off)
                micCapture.stop()
            case (.requested, .active):
                requestAndStartMicCapture(sessionID: sessionID)
            case (.requested, .off):
                break
            case (.awaitingPermission, .active), (.capturing, .active):
                break
            case (.awaitingPermission, .off), (.capturing, .off):
                micState.transition(to: .off)
                micCapture.stop()
            case (.off, .off), (.off, .active):
                micCapture.stop()
            }
        }

        private func requestAndStartMicCapture(sessionID: UInt64) {
            guard !micCapture.isRunning else {
                micState.transition(to: .capturing(sessionID: sessionID))
                return
            }
            switch AVAudioApplication.shared.recordPermission {
            case .granted:
                startMicCaptureDirect(sessionID: sessionID)
            case .denied:
                micState.transition(to: .off)
                say([.mic(.off)])
            case .undetermined:
                let task = Task { [weak self] in
                    let granted = await AVAudioApplication.requestRecordPermission()
                    guard !Task.isCancelled, let self,
                        case .awaitingPermission(let pendingID, _) = self.micState,
                        pendingID == sessionID,
                        case .open(let active) = self.running,
                        active.id == sessionID
                    else { return }
                    if granted {
                        self.startMicCaptureDirect(sessionID: sessionID)
                    } else {
                        self.micState.transition(to: .off)
                        self.say([.mic(.off)])
                    }
                }
                micState.transition(to: .awaitingPermission(sessionID: sessionID, task: task))
            @unknown default:
                micState.transition(to: .off)
                say([.mic(.off)])
            }
        }

        private func startMicCaptureDirect(sessionID: UInt64) {
            guard !micCapture.isRunning,
                case .open(let active) = running,
                active.id == sessionID
            else { return }
            let inputs = active.inputs
            do {
                try micCapture.start { packet in
                    inputs.yield(.say(.micPacket(packet)))
                }
                micState.transition(to: .capturing(sessionID: sessionID))
            } catch {
                micState.transition(to: .off)
                say([.mic(.off)])
            }
        }

        func receiveSelection(_ selection: Selection, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            Self.clipboardRegister.take(selection, into: MacPasteboard())
        }

        func pushClipboardText(_ text: String?) {
            if let text {
                guard !text.isEmpty else { return }
                let board = NSPasteboard.general
                board.clearContents()
                board.setString(text, forType: .string)
                guard let selection = ClipboardMIME.buildSelection(
                    from: [("text/plain", .text(text))])
                else { return }
                if case .open(let active) = running {
                    _ = Self.clipboardRegister.recordLocal(
                        selection, changeCount: board.changeCount, sessionID: active.id)
                    say([.selection(selection)])
                }
                return
            }
            offerClipboard(trigger: .explicitPaste)
        }

        func pushClipboardPNG(_ pngData: Data) {
            guard !pngData.isEmpty else { return }
            let board = NSPasteboard.general
            board.clearContents()
            board.setData(pngData, forType: .png)
            guard let selection = ClipboardMIME.buildSelection(
                from: [("image/png", .bytes(pngData))])
            else { return }
            if case .open(let active) = running {
                _ = Self.clipboardRegister.recordLocal(
                    selection, changeCount: board.changeCount, sessionID: active.id)
                say([.selection(selection)])
            }
        }

        private func offerClipboard(trigger: ClipboardTrigger) {
            guard case .open = running else { return }
            let board = MacPasteboard()
            if let selection = Self.clipboardRegister.offer(
                board, session: running.clipboardSessionState, trigger: trigger)
            {
                say([.selection(selection)])
            }
        }

        func updateCursor(_ cursor: SkiffWire.Cursor, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            switch cursor {
            case .hidden:
                cursorLook = .hidden
            case .image(let image):
                cursorLook = image.cgImage().map { .image($0, image) } ?? .system
            }
            rebuildCursor()
        }

        private func rebuildCursor() {
            let next: NSCursor
            switch (cursorLook, showing) {
            case (.hidden, _):
                next = Self.invisibleCursor
            case (.image(let cgImage, let image), .live(_, .at(let fit))):
                let drawn = image.drawn(atScale: fit.scale)
                let nsImage = NSImage(
                    cgImage: cgImage,
                    size: NSSize(width: drawn.width, height: drawn.height))
                next = NSCursor(
                    image: nsImage,
                    hotSpot: NSPoint(x: drawn.hotX, y: drawn.hotY))
            case (.system, _), (.image, .nothing), (.image, .stale), (.image, .live(_, .nowhere)):
                next = .arrow
            }
            currentNSCursor = next
            window?.invalidateCursorRects(for: self)
            if pointerInside {
                next.set()
            }
        }

        override func resetCursorRects() {
            super.resetCursorRects()
            addCursorRect(bounds, cursor: currentNSCursor)
        }

        // MARK: Layout, window observation & presentation

        private var backingScale: Double {
            let s = Double(window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0)
            return s > 0 ? s : 1.0
        }

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let existing = trackingArea {
                removeTrackingArea(existing)
            }
            let area = NSTrackingArea(
                rect: bounds,
                options: [.mouseEnteredAndExited, .mouseMoved, .activeInKeyWindow, .inVisibleRect],
                owner: self,
                userInfo: nil)
            addTrackingArea(area)
            trackingArea = area
        }

        override func viewWillMove(toWindow newWindow: NSWindow?) {
            removeWindowObservers()
            super.viewWillMove(toWindow: newWindow)
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let window {
                installWindowObservers(for: window)
                updateSceneActivity()
                window.makeFirstResponder(self)
            } else {
                sceneActivity = .background
            }
            see()
            lay()
        }

        override func layout() {
            super.layout()
            see()
            lay()
        }

        private func installWindowObservers(for window: NSWindow) {
            let center = NotificationCenter.default
            let names: [Notification.Name] = [
                NSWindow.didBecomeKeyNotification,
                NSWindow.didResignKeyNotification,
                NSWindow.didChangeBackingPropertiesNotification,
                NSWindow.didChangeOcclusionStateNotification,
            ]
            windowObservers = names.map { name in
                center.addObserver(forName: name, object: window, queue: .main) { [weak self] note in
                    let noteName = note.name
                    MainActor.assumeIsolated {
                        self?.handleWindowNotification(noteName)
                    }
                }
            }
        }

        private func removeWindowObservers() {
            for token in windowObservers {
                NotificationCenter.default.removeObserver(token)
            }
            windowObservers.removeAll()
        }

        private func handleWindowNotification(_ name: Notification.Name) {
            updateSceneActivity()
            switch name {
            case NSWindow.didBecomeKeyNotification:
                window?.makeFirstResponder(self)
                see()
                offerClipboard(trigger: .automatic)
            case NSWindow.didResignKeyNotification:
                releaseFocus()
                see()
            case NSWindow.didChangeBackingPropertiesNotification,
                NSWindow.didChangeOcclusionStateNotification:
                see()
                lay()
            default:
                break
            }
        }

        private func updateSceneActivity() {
            guard let window else {
                sceneActivity = .background
                return
            }
            let visible = window.occlusionState.contains(.visible)
            if !visible {
                sceneActivity = .background
            } else if window.isKeyWindow {
                sceneActivity = .foregroundActive
            } else {
                sceneActivity = .foregroundInactive
            }
        }

        private func see() {
            let next = sight.updated(
                inWindow: window != nil,
                activity: sceneActivity,
                size: WindowSize(width: Double(bounds.width), height: Double(bounds.height)),
                scale: backingScale)
            let was = sight
            sight = next
            switch (running, next) {
            case (.unseen(let attachment), .shown(let wish)):
                begin(attachment, initialDisplay: wish)
            case (.connecting, _), (.open, _):
                tell(was.inputs(becoming: next))
            case (.unseen, .hidden), (.detached, _):
                break
            }
            showing.sightChanged(from: was, to: next)
            if case (.hidden, .shown) = (was, next) {
                presenter.restoreIfNeeded()
            }
        }

        private func handleFrameNotice(_ notice: SampleBufferPresenter.FrameNotice) {
            guard let active = running.activeSession, active.id == notice.sessionID else { return }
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

        private func mark() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            switch showing {
            case .nothing:
                break
            case .stale:
                pictureLayer.opacity = Self.dimmedOpacity
            case .live:
                pictureLayer.opacity = 1
            }
            CATransaction.commit()
        }

        private func lay() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            showing.lay { place($0) }
            CATransaction.commit()
            rebuildCursor()
        }

        private func place(_ desk: Desk) -> Drawn {
            let size = WindowSize(width: Double(bounds.width), height: Double(bounds.height))
            do throws(NotASize) {
                let fit = try Fit(desk, in: size, pixelsPerPoint: backingScale)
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

        // MARK: Sending helpers

        private func tell(_ inputs: [SessionInput]) {
            guard let active = running.activeSession else { return }
            for input in inputs { active.inputs.yield(input) }
        }

        private func say(_ ups: [Up]) {
            guard case .open(let active) = running else { return }
            for up in ups { active.inputs.yield(.say(up)) }
        }

        private func withLiveDesktop(_ action: (Surface, Desk) -> [Up]) {
            guard case .open = running, case .live(let desk, .at(let fit)) = showing else { return }
            say(action(fit.surface, desk))
        }

        private func withPoint(at point: NSPoint, _ action: (Place, Surface, Desk) -> [Up]) {
            guard let place = try? Place(x: Double(point.x), y: Double(point.y)) else { return }
            withLiveDesktop { surface, desk in action(place, surface, desk) }
        }

        private func releaseFocus() {
            let hadPointer = !pointer.heldButtons.isEmpty
            let tabletUps = tablet.leave()
            _ = pointer.leave()
            let ups = keyboard.leave()
            if case .open = running {
                if !tabletUps.isEmpty { say(tabletUps) }
                if hadPointer || !ups.isEmpty { say(ups) }
            }
        }

        override func resignFirstResponder() -> Bool {
            let resigned = super.resignFirstResponder()
            if resigned { releaseFocus() }
            return resigned
        }

        // MARK: NSEvent Keyboard

        private static func modifierFamilies(_ flags: NSEvent.ModifierFlags) -> Set<ModifierFamily> {
            var out: Set<ModifierFamily> = []
            if flags.contains(.control) { out.insert(.control) }
            if flags.contains(.shift) { out.insert(.shift) }
            if flags.contains(.option) { out.insert(.alt) }
            if flags.contains(.command) { out.insert(.meta) }
            return out
        }

        private static func locks(_ flags: NSEvent.ModifierFlags) -> Set<Lock> {
            flags.contains(.capsLock) ? [.caps] : []
        }

        override func keyDown(with event: NSEvent) {
            guard case .open = running else { return }
            let mods = Self.modifierFamilies(event.modifierFlags)
            let locks = Self.locks(event.modifierFlags)
            if event.isARepeat {
                guard let usage = KeyUsage.fromMacVirtualKey(event.keyCode) else { return }
                say(keyboard.repeatKey(usage: usage, modifiers: mods, locks: locks))
            } else {
                if let usage = KeyUsage.fromMacVirtualKey(event.keyCode),
                    (usage == .keyV && !mods.isDisjoint(with: [.control, .meta]))
                        || (usage == .insert && mods.contains(.shift))
                {
                    offerClipboard(trigger: .explicitPaste)
                }
                say(
                    keyboard.pressMacVirtualKey(
                        event.keyCode,
                        modifiers: mods,
                        locks: locks,
                        unmodified: event.charactersIgnoringModifiers ?? ""))
            }
        }

        override func keyUp(with event: NSEvent) {
            guard case .open = running else { return }
            let mods = Self.modifierFamilies(event.modifierFlags)
            say(keyboard.releaseMacVirtualKey(event.keyCode, modifiers: mods))
        }

        override func flagsChanged(with event: NSEvent) {
            guard case .open = running,
                let usage = KeyUsage.fromMacVirtualKey(event.keyCode)
            else { return }
            let flags = event.modifierFlags
            let raw = flags.rawValue
            let isDown: Bool
            switch usage {
            case .controlLeft:
                isDown = (raw & Self.leftControlMask) != 0
                    || (flags.contains(.control) && (raw & Self.rightControlMask) == 0)
            case .controlRight:
                isDown = (raw & Self.rightControlMask) != 0
            case .shiftLeft:
                isDown = (raw & Self.leftShiftMask) != 0
                    || (flags.contains(.shift) && (raw & Self.rightShiftMask) == 0)
            case .shiftRight:
                isDown = (raw & Self.rightShiftMask) != 0
            case .altLeft:
                isDown = (raw & Self.leftAlternateMask) != 0
                    || (flags.contains(.option) && (raw & Self.rightAlternateMask) == 0)
            case .altRight:
                isDown = (raw & Self.rightAlternateMask) != 0
            case .metaLeft:
                isDown = (raw & Self.leftCommandMask) != 0
                    || (flags.contains(.command) && (raw & Self.rightCommandMask) == 0)
            case .metaRight:
                isDown = (raw & Self.rightCommandMask) != 0
            case .capsLock:
                isDown = flags.contains(.capsLock)
            default:
                isDown = !keyboard.held.contains(usage)
            }

            let mods = Self.modifierFamilies(flags)
            let locks = Self.locks(flags)
            if isDown {
                say(keyboard.press(usage: usage, modifiers: mods, locks: locks))
            } else {
                say(keyboard.release(usage: usage, modifiers: mods))
            }
        }

        // MARK: NSEvent Mouse, Trackpad & Scroll

        override func mouseEntered(with event: NSEvent) {
            pointerInside = true
            currentNSCursor.set()
            let pt = convert(event.locationInWindow, from: nil)
            withPoint(at: pt) { place, surface, desk in
                pointer.move(to: place, on: surface, of: desk)
            }
        }

        override func mouseExited(with event: NSEvent) {
            pointerInside = false
            NSCursor.arrow.set()
        }

        override func mouseMoved(with event: NSEvent) {
            if handleIfTablet(event) { return }
            let pt = convert(event.locationInWindow, from: nil)
            withPoint(at: pt) { place, surface, desk in
                pointer.move(to: place, on: surface, of: desk)
            }
        }

        override func mouseDown(with event: NSEvent) {
            window?.makeFirstResponder(self)
            offerClipboard(trigger: .automatic)
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: (.primary, true))
        }

        override func mouseDragged(with event: NSEvent) {
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: nil)
        }

        override func mouseUp(with event: NSEvent) {
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: (.primary, false))
        }

        override func rightMouseDown(with event: NSEvent) {
            window?.makeFirstResponder(self)
            offerClipboard(trigger: .automatic)
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: (.secondary, true))
        }

        override func rightMouseDragged(with event: NSEvent) {
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: nil)
        }

        override func rightMouseUp(with event: NSEvent) {
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: (.secondary, false))
        }

        override func otherMouseDown(with event: NSEvent) {
            window?.makeFirstResponder(self)
            let button = Self.otherButton(for: event.buttonNumber)
            offerClipboard(trigger: button == .tertiary ? .explicitPaste : .automatic)
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: button.map { ($0, true) })
        }

        override func otherMouseDragged(with event: NSEvent) {
            if handleIfTablet(event) { return }
            handleMouseButton(event, forced: nil)
        }

        override func otherMouseUp(with event: NSEvent) {
            if handleIfTablet(event) { return }
            let button = Self.otherButton(for: event.buttonNumber)
            handleMouseButton(event, forced: button.map { ($0, false) })
        }

        private static func otherButton(for buttonNumber: Int) -> Button? {
            switch buttonNumber {
            case 2: .tertiary
            case 3: .back
            case 4: .forward
            default: nil
            }
        }

        private func handleMouseButton(_ event: NSEvent, forced: (Button, Bool)?) {
            let pt = convert(event.locationInWindow, from: nil)
            var held = Button.down(inMouseMask: Int(NSEvent.pressedMouseButtons))
            if let (button, isDown) = forced {
                if isDown {
                    held.insert(button)
                } else {
                    held.remove(button)
                }
            }
            withPoint(at: pt) { place, surface, desk in
                pointer.mouse(at: place, holding: held, on: surface, of: desk)
            }
        }

        override func scrollWheel(with event: NSEvent) {
            let pt = convert(event.locationInWindow, from: nil)
            if event.hasPreciseScrollingDeltas {
                let dx = -Double(event.scrollingDeltaX)
                let dy = -Double(event.scrollingDeltaY)
                let phase = event.phase
                withPoint(at: pt) { place, surface, desk in
                    if phase.contains(.began) {
                        pointer.continuousScroll(
                            dx: dx, dy: dy, phase: .began, at: place, on: surface, of: desk)
                    } else if phase.contains(.changed) {
                        pointer.continuousScroll(
                            dx: dx, dy: dy, phase: .changed, at: place, on: surface, of: desk)
                    } else if phase.contains(.ended) {
                        pointer.continuousScroll(
                            dx: dx, dy: dy, phase: .ended, at: place, on: surface, of: desk)
                    } else if phase.contains(.cancelled) {
                        pointer.continuousScroll(
                            dx: dx, dy: dy, phase: .cancelled, at: place, on: surface, of: desk)
                    } else {
                        pointer.continuousScroll(
                            dx: dx, dy: dy, phase: nil, at: place, on: surface, of: desk)
                    }
                }
            } else {
                let dx120 = Int32(
                    max(
                        Double(DiscreteScroll.min),
                        min(Double(DiscreteScroll.max), (-Double(event.scrollingDeltaX) * 120.0).rounded())))
                let dy120 = Int32(
                    max(
                        Double(DiscreteScroll.min),
                        min(Double(DiscreteScroll.max), (-Double(event.scrollingDeltaY) * 120.0).rounded())))
                withPoint(at: pt) { place, surface, desk in
                    pointer.discreteScroll(
                        dx120: dx120, dy120: dy120, at: place, on: surface, of: desk)
                }
            }
        }

        // MARK: NSEvent Tablet Pass-Through (Wacom / Sidecar)

        override func tabletProximity(with event: NSEvent) {
            handleTabletProximity(event)
        }

        override func tabletPoint(with event: NSEvent) {
            handleTabletPoint(event)
        }

        private func handleIfTablet(_ event: NSEvent) -> Bool {
            switch event.subtype {
            case .tabletProximity:
                handleTabletProximity(event)
                return true
            case .tabletPoint:
                handleTabletPoint(event)
                return true
            default:
                return false
            }
        }

        private func handleTabletProximity(_ event: NSEvent) {
            if event.isEnteringProximity {
                let tool: TabletTool = event.pointingDeviceType == .eraser ? .eraser : .pen
                let pt = convert(event.locationInWindow, from: nil)
                withPoint(at: pt) { place, surface, desk in
                    let pose = Tablet.poseFromAppKit(
                        at: place,
                        pressure: 0,
                        distance: 0,
                        tiltXNorm: 0,
                        tiltYNorm: 0,
                        rotationDegrees: 0,
                        dtUs: 0,
                        tipDown: false,
                        on: surface,
                        of: desk)
                    return tablet.setTool(tool, pose: pose)
                }
            } else {
                withLiveDesktop { _, _ in tablet.leave() }
            }
        }

        private func handleTabletPoint(_ event: NSEvent) {
            let pt = convert(event.locationInWindow, from: nil)
            let mask = event.buttonMask
            let tipDown: Bool
            switch event.type {
            case .leftMouseUp:
                tipDown = false
            case .leftMouseDown, .leftMouseDragged:
                tipDown = true
            default:
                tipDown = mask.contains(.penTip) || event.pressure > 0
            }
            var buttons: Set<TabletButton> = []
            if mask.contains(.penLowerSide) { buttons.insert(.stylus) }
            if mask.contains(.penUpperSide) { buttons.insert(.stylus2) }

            let pressure = Double(event.pressure)
            let tiltX = Double(event.tilt.x)
            let tiltY = Double(event.tilt.y)
            let rotation = Double(event.rotation)

            withPoint(at: pt) { place, surface, desk in
                guard let pose = Tablet.poseFromAppKit(
                    at: place,
                    pressure: pressure,
                    distance: 0,
                    tiltXNorm: tiltX,
                    tiltYNorm: tiltY,
                    rotationDegrees: rotation,
                    dtUs: 0,
                    tipDown: tipDown,
                    on: surface,
                    of: desk)
                else { return [] }
                return tablet.updateSnapshot(pose: pose, buttons: buttons)
            }
        }
    }
#endif
