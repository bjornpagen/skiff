#if canImport(UIKit)
    import AVFoundation
    import GameController
    import UIKit
    import Voxl
    import VoxlVideoToolbox
    import VoxlWire

    /// Single lifetime desktop screen owning one `AVSampleBufferDisplayLayer`,
    /// off-main-thread `SampleBufferPresenter`, native 48 kHz Opus `AudioPlayer` + `MicCapture`,
    /// and unified `Keyboard` + `Pointer` input state machines.
    @MainActor
    final class ScreenView: UIView, UIPointerInteractionDelegate, UIGestureRecognizerDelegate {
        static let dimmedOpacity: Float = 0.45

        enum Drawn {
            case nowhere
            case at(Fit)
        }

        enum Awaits {
            case open
            case picture
        }

        enum Showing {
            case nothing(Awaits)
            case stale(Desk, Drawn)
            case live(Desk, Drawn)
        }

        enum Running {
            case detached
            case unseen(SessionAttachment)
            case running(
                id: UInt64,
                inputs: AsyncStream<SessionInput>.Continuation,
                onLive: @MainActor @Sendable () -> Void,
                onEvent: @MainActor @Sendable (ViewerEvent) -> Void,
                onEnd: @MainActor @Sendable (End) -> Void)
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
        var showing = Showing.nothing(.open)
        var inForeground = false

        let pictureLayer = AVSampleBufferDisplayLayer()
        private(set) lazy var presenter = SampleBufferPresenter(displayLayer: pictureLayer) {
            [weak self] notice in
            Task { @MainActor [weak self] in
                self?.handleFrameNotice(notice)
            }
        }
        let waiting = UIButton(configuration: .glass())

        var look = Look.system
        var hovering = Pointing.away
        var pressing = Pointing.away
        let cursorLayer = CALayer()
        lazy var pointerInteraction = UIPointerInteraction(delegate: self)
        var hidesPointer = false

        var measuring = Measuring.off
        var paceLink: CADisplayLink?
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

        static var clipboardRegister = ClipboardRegister()

        init() {
            super.init(frame: .zero)
            backgroundColor = .black
            pictureLayer.videoGravity = .resize
            layer.addSublayer(pictureLayer)
            cursorLayer.isHidden = true
            layer.addSublayer(cursorLayer)
            addInteraction(pointerInteraction)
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
            paceLink?.invalidate()
            micCapture.stop()
            audioPlayer.stop()
            if case .running(_, let inputs, _, _, _) = running {
                inputs.finish()
            }
        }

        func attach(_ attachment: SessionAttachment) {
            switch running {
            case .running(let currentID, _, _, _, _) where currentID == attachment.id:
                return
            case .unseen(let pending) where pending.id == attachment.id:
                return
            case .running, .unseen:
                stopCurrentSession(notifyEnd: false)
            case .detached:
                break
            }

            configurePace(attachment.pace)
            configureMeasuring(attachment.diagnostics)
            if case .nothing = showing {
                showing = .nothing(.open)
            }
            running = .unseen(attachment)
            see()
            mark()
        }

        func detach() {
            stopCurrentSession(notifyEnd: false)
            mark()
        }

        func close() {
            stopCurrentSession(notifyEnd: true)
            mark()
        }

        private func stopCurrentSession(notifyEnd: Bool) {
            micCapture.stop()
            micWanted = false
            updateAudioControls()
            keyBar.stopRepeating()
            switch running {
            case .detached:
                break
            case .unseen(let pending):
                running = .detached
                rest()
                updatePace()
                if notifyEnd { pending.onEnd(.closed) }
            case .running(_, let inputs, _, _, let onEnd):
                running = .detached
                inputs.finish()
                rest()
                updatePace()
                if notifyEnd { onEnd(.closed) }
            }
        }

        func begin(_ attachment: SessionAttachment, initialDisplay: DisplayWish) {
            let (stream, continuation) = AsyncStream.makeStream(of: SessionInput.self)
            running = .running(
                id: attachment.id,
                inputs: continuation,
                onLive: attachment.onLive,
                onEvent: attachment.onEvent,
                onEnd: attachment.onEnd)

            let presenter = self.presenter
            let alwaysNotify: Bool
            if case .on = measuring { alwaysNotify = true } else { alwaysNotify = false }
            presenter.beginSession(alwaysNotify: alwaysNotify)

            let rawDecoder = attachment.decoder { picture async throws(DecoderFault) in
                try presenter.present(picture)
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

            let viewer = Onlooker(self)
            let audio = self.audioPlayer
            let sessionID = attachment.id
            let wantsAudio = self.audioWanted
            let onEnd = attachment.onEnd

            Task { [weak self] in
                let end = await Driver.run(
                    over: transport,
                    video: video,
                    audio: audio,
                    viewer: viewer,
                    initialDisplay: initialDisplay,
                    watch: true,
                    wantsAudio: wantsAudio,
                    inputs: stream)
                self?.sessionEnded(id: sessionID, end: end, onEnd: onEnd)
            }
            offerClipboard()
        }

        private func sessionEnded(id: UInt64, end: End, onEnd: @MainActor @Sendable (End) -> Void) {
            guard case .running(let currentID, _, _, _, _) = running, currentID == id else {
                return
            }
            running = .detached
            micCapture.stop()
            micWanted = false
            updateAudioControls()
            rest()
            mark()
            updatePace()
            onEnd(end)
        }

        func tell(_ inputs: [SessionInput]) {
            guard case .running(_, let sink, _, _, _) = running else { return }
            for input in inputs { sink.yield(input) }
        }

        func say(_ ups: [Up], _ stamp: Stamp = .untimed) {
            if case .on(let stopwatch, _, _) = measuring,
                case .event(let kind, let event) = stamp,
                let first = ups.first,
                let framed = try? first.encodeFramed()
            {
                stopwatch.said(kind, event: event, as: framed)
            }
            tell(ups.map(SessionInput.say))
        }
    }
#endif
