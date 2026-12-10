#if canImport(UIKit)
    import AVFoundation
    import GameController
    import Skiff
    import SkiffVideoToolbox
    import SkiffWire
    import UIKit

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

        enum Pointing {
            case away
            case at(CGPoint)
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
        let cadence = DisplayCadenceGate()
        private(set) lazy var presenter = SampleBufferPresenter(
            displayLayer: pictureLayer,
            onActivity: { [weak self, cadence] in
                if cadence.recordFrame() {
                    Task { @MainActor [weak self] in
                        self?.syncPaceFromActivity()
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
        var hovering = Pointing.away
        var pressing = Pointing.away
        let cursorLayer = CALayer()
        lazy var pointerInteraction = UIPointerInteraction(delegate: self)
        var hidesPointer = false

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
        let audioControl = Control(ScreenView.audioOffFace)
        let micControl = Control(ScreenView.micOffFace)
        lazy var controlStack = UIStackView(
            arrangedSubviews: [audioControl, micControl, keyboardControl, keyBarControl])
        lazy var keyBar = KeyBar { [weak self] struck in self?.struck(struck) }
        let room = UILayoutGuide()

        var pointer = Pointer()
        var tablet = Tablet()
        weak var activePencilTouch: UITouch?
        weak var pencilHoverRecognizer: UIHoverGestureRecognizer?
        lazy var pencilInteraction = UIPencilInteraction(delegate: self)
        lazy var canvasFeedback = UICanvasFeedbackGenerator(view: self)
        var presses: [UIGestureRecognizer: (FingerGesture.Press, Button)] = [:]
        var slides: [UIPanGestureRecognizer: FingerGesture.Slide] = [:]
        var longPressRecognizers: [UILongPressGestureRecognizer] = []
        var fingersPanAt = Pointing.away

        let audioPlayer = AudioPlayer()
        let micCapture = MicCapture()
        var audioWanted = false
        var micWanted = false
        var remoteAudioStatus = AudioStatus.off
        var remoteMicStatus = AudioStatus.off
        var micPermissionTask: Task<Void, Never>?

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
            micPermissionTask?.cancel()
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
                stopCurrentSession(notifyEnd: false, clearPicture: false)
            case .detached:
                break
            }

            configurePace(attachment.pace)
            configureMeasuring(attachment.diagnostics)
            showing.attach()
            running = .unseen(attachment)
            see()
            mark()
        }

        func detach(clearPicture: Bool = false) {
            stopCurrentSession(notifyEnd: false, clearPicture: clearPicture)
            mark()
        }

        func close() {
            stopCurrentSession(notifyEnd: true, clearPicture: true)
            mark()
        }

        private func resetInputState() {
            pasteGate.reset()
            mousePasteGate = .idle
            _ = keyboard.leave()
            _ = pointer.leave()
            tablet.reset()
            activePencilTouch = nil
            keyBar.stopRepeating(releaseHeld: false)
        }

        private func stopCurrentSession(notifyEnd: Bool, clearPicture: Bool) {
            micPermissionTask?.cancel()
            micPermissionTask = nil
            clipboardRead.cancel()
            micCapture.stop()
            audioPlayer.stop()
            micWanted = false
            remoteAudioStatus = .off
            remoteMicStatus = .off
            updateAudioControls()
            resetInputState()
            switch running {
            case .detached:
                break
            case .unseen(let pending):
                running = .detached
                rest()
                suspendPace()
                if notifyEnd { pending.onEnd(.closed) }
            case .connecting(let active), .open(let active):
                running = .detached
                presenter.endSession(id: active.id)
                audioPlayer.endSession(id: active.id)
                active.inputs.finish()
                rest()
                suspendPace()
                if notifyEnd { active.onEnd(.closed) }
            }
            if clearPicture {
                presenter.clearLastSample()
                showing = .nothing(.open)
                pictureLayer.isHidden = true
            }
        }

        func begin(_ attachment: SessionAttachment, initialDisplay: DisplayWish) {
            resetInputState()
            remoteAudioStatus = .off
            remoteMicStatus = .off
            updateAudioControls()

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

            audioPlayer.beginSession(id: sessionID)
            audioPlayer.setMuted(!audioWanted)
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
            let wantsAudio = self.audioWanted
            let onEnd = attachment.onEnd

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
                self?.sessionEnded(id: sessionID, end: end, onEnd: onEnd)
            }
        }

        private func sessionEnded(id: UInt64, end: End, onEnd: @MainActor @Sendable (End) -> Void) {
            guard let active = running.activeSession, active.id == id else {
                return
            }
            micPermissionTask?.cancel()
            micPermissionTask = nil
            clipboardRead.cancel()
            running = .detached
            presenter.endSession(id: active.id)
            audioPlayer.endSession(id: active.id)
            micCapture.stop()
            audioPlayer.stop()
            micWanted = false
            remoteAudioStatus = .off
            remoteMicStatus = .off
            updateAudioControls()
            resetInputState()
            rest()
            mark()
            suspendPace()
            onEnd(end)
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
