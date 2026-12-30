#if canImport(UIKit)
    import AVFoundation
    import GameController
    import Skiff
    import SkiffVideoToolbox
    import SkiffWire
    import UIKit
    import os

    /// Single lifetime desktop screen owning one `AVSampleBufferDisplayLayer`,
    /// off-main-thread `SampleBufferPresenter`, native 48 kHz Opus `AudioPlayer` + `MicCapture`,
    /// and unified `Keyboard`, `Pointer`, and Apple Pencil Pro `Tablet` input state machines.
    @MainActor
    final class ScreenView: UIView, UIPointerInteractionDelegate, UIGestureRecognizerDelegate,
        UIPencilInteractionDelegate
    {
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

        enum Look {
            case system
            case hidden
            case image(CGImage, CursorImage)
        }

        enum IndirectMouseState: Equatable {
            case away
            case hovering(CGPoint)
            case pressing(CGPoint)

            var location: CGPoint? {
                switch self {
                case .away: nil
                case .hovering(let point), .pressing(let point): point
                }
            }

            var isPressing: Bool {
                if case .pressing = self { true } else { false }
            }

            mutating func releasePress() {
                if case .pressing = self {
                    self = .away
                }
            }
        }

        enum CursorPresentation: Equatable {
            case systemPointer
            case hidden
            case customImage(frame: CGRect?)

            var hidesSystemPointer: Bool {
                switch self {
                case .systemPointer: false
                case .hidden, .customImage: true
                }
            }
        }

        /// Tracks live Apple Pencil proximity and contact ownership for palm isolation and
        /// `Tablet` lifecycle reconciliation.
        ///
        /// Self-heals if UIKit ends or cancels a `UITouch` without delivering `touchesEnded`,
        /// and checks the live `UIHoverGestureRecognizer` state so stuck palm isolation is
        /// unrepresentable.
        @MainActor
        struct PencilTrackingState {
            final class WeakTouch {
                weak var touch: UITouch?
                init(_ touch: UITouch) { self.touch = touch }
            }

            enum Phase {
                case idle
                case hovering
                case contact(WeakTouch)
            }

            private(set) var phase: Phase = .idle
            private weak var hoverRecognizer: UIHoverGestureRecognizer?

            mutating func attachHoverRecognizer(_ recognizer: UIHoverGestureRecognizer) {
                hoverRecognizer = recognizer
            }

            var isHovering: Bool {
                guard let rec = hoverRecognizer else { return false }
                return rec.state == .began || rec.state == .changed
            }

            var hasLiveContact: Bool {
                guard case .contact(let box) = phase, let touch = box.touch else { return false }
                return touch.phase != .ended && touch.phase != .cancelled
            }

            mutating func isTouching() -> Bool {
                guard case .contact(let box) = phase else { return false }
                guard let touch = box.touch,
                    touch.phase != .ended,
                    touch.phase != .cancelled
                else {
                    phase = isHovering ? .hovering : .idle
                    return false
                }
                return true
            }

            func isActiveContact(_ touch: UITouch) -> Bool {
                guard case .contact(let box) = phase, let active = box.touch else { return false }
                return active === touch && active.phase != .ended && active.phase != .cancelled
            }

            /// True strictly while Apple Pencil is actively hovering or touching right now.
            /// Never depends on `tablet.isInProximity`, making stuck palm isolation unrepresentable.
            mutating func shouldRejectPalm() -> Bool {
                isTouching() || isHovering
            }

            mutating func hoverChanged(active: Bool) {
                if hasLiveContact { return }
                phase = active ? .hovering : .idle
            }

            mutating func contactBegan(_ touch: UITouch) {
                phase = .contact(WeakTouch(touch))
            }

            mutating func contactEnded() {
                phase = isHovering ? .hovering : .idle
            }

            mutating func reset() {
                phase = .idle
            }
        }

        enum Stamp {
            case untimed
            case event(Timings.Kind, TimeInterval)
        }

        enum Measuring {
            case off
            case on(Stopwatch, UIButton, Witness)
        }

        var running = Running.detached
        var sight = Sight.hidden
        var showing = ScreenShowing.nothing(.open)
        var sceneActivity = SceneActivity.background

        let pictureLayer = AVSampleBufferDisplayLayer()
        private var displayRecovery = DisplayRecovery.awaitingFirstImage
        private static let displayLog = Logger(subsystem: "skiff", category: "display")
        let cadence = DisplayCadenceGate(enabled: false)
        private(set) lazy var presenter = SampleBufferPresenter(
            displayLayer: pictureLayer,
            onActivity: { [weak self, cadence] in
                if cadence.recordFrame() {
                    Task { @MainActor [weak self] in
                        self?.updatePace()
                    }
                }
            },
            onNotice: { [weak self] notice in
                Task { @MainActor [weak self] in
                    self?.handleFrameNotice(notice)
                }
            })
        let waiting = UIButton(configuration: .glass())

        var look = Look.system
        var indirectMouse = IndirectMouseState.away
        var appliedCursorPresentation = CursorPresentation.systemPointer
        let cursorLayer = CALayer()
        lazy var pointerInteraction = UIPointerInteraction(delegate: self)

        var measuring = Measuring.off
        var paceLink: CADisplayLink?
        var appliedFrameRate: Float = 0
        var cooldownTimer: Timer?
        var currentPace = Pace.full

        var keyboard = Keyboard() {
            didSet {
                if keyboard.controlLatch != oldValue.controlLatch {
                    keyBar.show(control: keyboard.controlLatch)
                }
            }
        }
        lazy var entry = TextEntry(
            type: { [weak self] typed in self?.type(typed) },
            firstResponder: { [weak self] active in self?.entryFocused(active) })

        let keyboardControl = Control(ScreenView.keyboardDown)
        let keyBarControl = Control(ScreenView.keyBarHidden)
        lazy var controlStack = UIStackView(
            arrangedSubviews: [keyboardControl, keyBarControl])
        lazy var keyBar = KeyBar { [weak self] struck in self?.struck(struck) }
        lazy var writeBar = WriteBar(
            onSend: { [weak self] text in self?.sendWriteBarText(text) ?? false },
            onDismiss: { [weak self] in self?.showWriteBar(false) },
            onDragDelta: { [weak self] dy in self?.dragWriteBar(by: dy) })
        var writeBarBottomConstraint: NSLayoutConstraint?
        var writeBarBottomFraction: CGFloat = 0.30
        let room = UILayoutGuide()

        var pointer = Pointer()
        var tablet = Tablet()
        var pencilTracking = PencilTrackingState()
        lazy var pencilInteraction = UIPencilInteraction(delegate: self)
        var presses: [UIGestureRecognizer: (FingerGesture.Press, Button)] = [:]
        var slides: [UIPanGestureRecognizer: FingerGesture.Slide] = [:]
        var longPressRecognizers: [UILongPressGestureRecognizer] = []
        var fingerPanAnchor: CGPoint?

        let audioPlayer = AudioPlayer()
        let micCapture = MicCapture()
        var audioState = AudioPlaybackState.muted
        var micState = MicrophoneState.off
        var microphone = ForegroundMicrophone()

        enum ClipboardReadState {
            case idle
            case reading(
                sessionID: UInt64,
                changeCount: Int,
                task: Task<Void, Never>,
                continuations: [@MainActor (ClipboardSyncOutcome) -> Void])

            mutating func cancel() {
                if case .reading(_, _, let task, _) = self {
                    task.cancel()
                }
                self = .idle
            }
        }

        enum IndirectMousePasteGate {
            case idle
            case awaitingClipboard(button: Button, at: CGPoint, stamp: Stamp, released: Bool)
        }

        static var clipboardRegister = ClipboardRegister()
        var clipboardRead = ClipboardReadState.idle
        var pasteGate = HardwarePasteGate()
        var mousePasteGate = IndirectMousePasteGate.idle

        init() {
            super.init(frame: .zero)
            backgroundColor = .black
            isMultipleTouchEnabled = true
            pictureLayer.videoGravity = .resize
            layer.addSublayer(pictureLayer)
            cursorLayer.isHidden = true
            layer.addSublayer(cursorLayer)
            addInteraction(pointerInteraction)
            addInteraction(pencilInteraction)
            installRecognizers()
            installNotifications()
            addSubview(entry)
            installControls()
            mark()
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("ScreenView is constructed programmatically")
        }

        isolated deinit {
            cooldownTimer?.invalidate()
            paceLink?.invalidate()
            micState.transition(to: .off)
            clipboardRead.cancel()
            micCapture.stop()
            audioPlayer.stop()
            if let active = running.activeSession {
                active.inputs.finish()
            }
        }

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

            configurePace(attachment.pace)
            configureMeasuring(attachment.diagnostics)
            configureAudioPreferences(
                audioEnabled: attachment.audioEnabled,
                micEnabled: attachment.micEnabled)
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

        private func resetInputState() {
            pasteGate.reset()
            mousePasteGate = .idle
            indirectMouse.releasePress()
            pencilTracking.reset()
            fingerPanAnchor = nil
            _ = keyboard.leave()
            _ = pointer.leave()
            tablet.reset()
            keyBar.stopRepeating(releaseHeld: false)
        }

        /// Canonical session teardown path shared by `attach` replacement, `detach`, `close`,
        /// and `Driver.run` completion so audio, mic, clipboard, input, presenter, cursor, and
        /// pace cleanup can never diverge.
        private func teardownSession(notifyEnd: End?, clearPicture: Bool) {
            let previous = running
            running = .detached
            displayRecovery = .awaitingFirstImage

            clipboardRead.cancel()
            microphone = ForegroundMicrophone()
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
                rest()
                suspendPace()
                onEndCallback = pending.onEnd
            case .connecting(let active), .open(let active):
                presenter.endSession(id: active.id)
                audioPlayer.endSession(id: active.id)
                active.inputs.finish()
                rest()
                suspendPace()
                onEndCallback = active.onEnd
            }

            if clearPicture {
                if !writeBar.isHidden {
                    showWriteBar(false)
                }
                presenter.clearLastSample()
                showing = .nothing(.open)
                pictureLayer.isHidden = true
            }

            drawCursor()
            mark()

            if let end = notifyEnd, let onEndCallback {
                onEndCallback(end)
            }
        }

        func begin(_ attachment: SessionAttachment, initialDisplay: DisplayWish) {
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
            let alwaysNotify: Bool
            if case .on = measuring { alwaysNotify = true } else { alwaysNotify = false }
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
            switch measuring {
            case .off:
                video = rawDecoder
                transport = attachment.transport
            case .on(let stopwatch, _, _):
                video = TimedDecoder(timed: rawDecoder, stopwatch: stopwatch)
                transport = TimedTransport(timed: attachment.transport, stopwatch: stopwatch)
            }

            let viewer = Onlooker(self, sessionID: sessionID)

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

        /// Called only on readiness, first picture or visibility changes. This is a
        /// local redisplay. It never sends a second Took or requests a new key.
        func reconcileDisplay() {
            guard let active = running.activeSession, case .live = showing else { return }
            let visible = sceneActivity == .foregroundActive && sight != .hidden
            let ready = pictureLayer.isReadyForDisplay
            let restoring = displayRecovery == .restoring
            if displayRecovery.shouldReplay(
                ready: ready, visible: visible, needsFlush: presenter.needsFlush)
            {
                Self.displayLog.notice("layer lost picture, restoring")
                do {
                    try presenter.restoreCurrentImage(sessionID: active.id)
                } catch {
                    Self.displayLog.notice("layer restoration failed")
                    sessionEnded(id: active.id, end: .decoder("the display could not restore its picture"))
                }
            } else if displayRecovery == .ready && restoring {
                Self.displayLog.notice("layer picture restored")
            }
        }

        func tell(_ inputs: [SessionInput]) {
            guard let active = running.activeSession else { return }
            for input in inputs { active.inputs.yield(input) }
        }

        func say(_ ups: [Up], _ stamp: Stamp = .untimed) {
            guard case .open(let active) = running else { return }
            if case .on(let stopwatch, _, _) = measuring,
                case .event(let kind, let event) = stamp,
                let first = ups.first,
                let framed = try? first.encodeFramed()
            {
                stopwatch.said(kind, event: event, as: framed)
            }
            for up in ups { active.inputs.yield(.say(up)) }
        }
    }
#endif
