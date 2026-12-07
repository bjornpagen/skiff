// The screen of a native viewer on iOS: a view that runs one session and is everything the
// session meets of a viewer. It draws each picture the decoder puts out, is the session's
// `Viewer` (the cursor, the clipboard), and says what a keyboard on the screen, a hardware
// keyboard, a mouse or trackpad and fingers do, with its window's size and whether anybody
// can see it.
//
// It decides nothing: where the picture is drawn, what is seen, how the cursor is drawn,
// what each device says and what of the clipboard goes where are Voxl's (`Fit`, `Sight`,
// `Cursor.Image.drawn`, `DeviceKeyboard`, `OnScreenKeyboard`, `Mouse`, `FingerGesture`,
// `Pointer`, `ClipboardRegister`), which tests hold; this file hands them UIKit's events
// and does what they say.
//
// The picture has all of the view but for what a keyboard on the screen covers, edge to
// edge: nothing the screen draws takes room from it. Its own controls float over the
// picture in the system's glass (`Control`), stacked in the bottom corner at the system's
// margins and riding above a keyboard that is up: the one that shows the key bar (`KeyBar`)
// and hides it, which every screen begins with hidden, over the one that brings the
// on-screen keyboard and sends it away, which types into `TextEntry`. The key bar comes
// out of its control's side, on the control's row.
//
// **What has run, and what has not.** In the simulator it has drawn the pictures of a
// stand-in for the decoder; taken the fingers, the mouse and the keys a UI test makes;
// been typed into from the system's on-screen keyboard and a keyboard extension made for
// the trial, its picture fitted above the keys; and repeated hardware keys held by key
// events made inside the app, at the delay and rate of the simulator's Key Repeat setting. On a device it has done one thing: on 2026-12-07, on an iPad Pro
// 13-inch (M5), it drew the twelve pictures the device's AV1 decoder put out of the
// package's recording (the smoke app's decode mode). It has not run a live session or over
// a real transport; no input has been tried on a device (no finger, on-screen or hardware
// keyboard, mouse, trackpad or pencil), so no key a person held has repeated, and no
// keyboard a person installed has typed; a desktop whose size changes on the way has been
// drawn only in the simulator; and two fingers panning, a finger held for a right click, a
// mouse's buttons past the second, the device's clipboard sent to the desktop's and the
// desktop's clipboard image have not run at all.
#if canImport(UIKit)
    import AVFoundation
    import CoreMedia
    import CoreVideo
    import GameController
    import UIKit
    import UIKit.UIGestureRecognizerSubclass
    import Voxl
    import VoxlVideoToolbox

    /// The sound of a session that wants none: the package has no Opus decoder (see
    /// `AudioDecoder`), so the screen asks for no sound, and plays none.
    private struct NoSound: AudioDecoder {
        func play(_ packet: OpusPacket) async {}
    }

    /// The session's viewer: the screen, for as long as there is one. A session does not
    /// keep its screen: a screen let go closes its session.
    @MainActor
    private final class Onlooker: Viewer {
        private weak var screen: ScreenView?

        init(_ screen: ScreenView) {
            self.screen = screen
        }

        func hello(_ hello: Hello) async {
            screen?.greeted(hello)
        }

        func cursor(_ cursor: Voxl.Cursor) async {
            screen?.cursor(cursor)
        }

        func clipboard(_ clipboard: Clipboard) async {
            screen?.clipboard(clipboard)
        }

        func microphone(on: Bool) async {}

        func open(_ opened: Opened) async {
            screen?.told(.open(opened))
        }
    }

    /// What a session tells the app that shows it, besides its picture: where the desktop's
    /// files are, as its hello says, and each thing the desktop opens.
    public enum Told: Sendable {
        case files(Hello.Files)
        case open(Opened)
    }

    /// The picture a screen showed last, for the screen of the session that follows it to
    /// show until its own first picture comes. It is the decoder's buffer, held in memory
    /// and nowhere else: nothing here writes a picture of the desktop anywhere.
    public enum LastPicture {
        /// The screen showed no picture.
        case none
        case picture(Still)

        /// A picture as the screen holds one: the sample the layer was handed, and the
        /// desktop it is of.
        public struct Still {
            let sample: CMSampleBuffer
            let desk: Desk
        }
    }

    /// How the display is paced while a session's screen is seen.
    ///
    /// A display that varies its rate slows down while little on it moves, and a picture
    /// handed to a layer is then on the glass only at the next refresh of the slow rate:
    /// a touch on the screen speeds the display up by itself, and a key on a hardware
    /// keyboard does not. This is the reason given for `full`, and it has not been
    /// measured: nothing a screen can read says when a picture reached the glass, so it
    /// is to be judged on a device by switching between the two.
    public enum Pace: Sendable {
        /// The screen asks the display for its highest rate while it is seen with a
        /// session on, with a display link that does nothing else.
        case full
        /// The system chooses the display's rate, as for any app.
        case systems
    }

    /// What a display link that only asks for a rate calls: nothing.
    private final class Beat: NSObject {
        @objc func beat(_ link: CADisplayLink) {}
    }

    /// A recogniser that recognises nothing: it sees every finger lift, and keeps the
    /// system's time for the last. A tap is said when its recogniser says so, which has
    /// no time of its own; the timings want the event's.
    private final class Witness: UIGestureRecognizer {
        /// The system's time for the event that last lifted a finger.
        private(set) var lifted: TimeInterval = 0

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
            lifted = event.timestamp
            state = .failed
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
            state = .failed
        }
    }

    /// The device's clipboard, as the register meets it.
    private struct DevicePasteboard: Pasteboard {
        /// The type a password manager marks what it copies with, so that what it copies
        /// is not shared (the convention of nspasteboard.org).
        private static let concealed = "org.nspasteboard.ConcealedType"
        private let board = UIPasteboard.general

        var changeCount: Int { board.changeCount }

        /// Asked of the types of every item, which the system tells without asking the
        /// person.
        var isConcealed: Bool {
            board.contains(pasteboardTypes: [DevicePasteboard.concealed], inItemSet: nil)
        }

        /// Its text, or else its image as a PNG; nothing when it holds neither, or more
        /// than one message carries. Each is read only if the system says the clipboard
        /// holds one, which it says without asking the person.
        func copied() -> Copied {
            if board.hasStrings, let text = board.string {
                do throws(ClipboardText.TooLong) { return .text(try ClipboardText(text)) } catch {
                    return .nothing
                }
            }
            if board.hasImages, let png = board.image?.pngData() {
                do throws(Payload.Unsendable) { return .image(try Payload(Array(png))) } catch {
                    return .nothing
                }
            }
            return .nothing
        }

        func write(_ clipboard: Clipboard) {
            switch clipboard {
            case .text(let text): board.string = text
            case .image(let png): board.setData(Data(png), forPasteboardType: "public.png")
            }
        }
    }

    @MainActor
    final class ScreenView: UIView, UIPointerInteractionDelegate, UIGestureRecognizerDelegate {
        typealias Picture = VideoToolboxAV1Decoder.Picture
        typealias Decoder =
            (@escaping @Sendable (Picture) async throws(DecoderFault) -> Void) -> any VideoDecoder
        private typealias Still = LastPicture.Still

        // MARK: The session

        /// What a session is made of, before it begins.
        private struct Unbegun {
            let transport: any Transport
            let decoder: Decoder
        }

        private enum Running {
            /// Nobody has seen the screen yet: no session runs. A session begins with the
            /// window it is seen in, so that the desktop's size is asked as its hello
            /// comes and never waits for a layout.
            case unseen(Unbegun)
            /// The session runs, and hears what is put here.
            case running(AsyncStream<Input>.Continuation)
            /// The session was closed, or ended.
            case over
        }

        private var running: Running
        /// What the session was last told can be seen of the screen.
        private var sight = Sight.hidden
        private let onLive: @MainActor () -> Void
        private let onTold: @MainActor (Told) -> Void
        private let onEnd: @MainActor (End, LastPicture) -> Void

        // MARK: The picture

        private enum Drawn {
            /// The window is no size a picture fits.
            case nowhere
            case at(Fit)
        }

        /// What a screen with no picture waits for.
        private enum Awaits {
            /// The session's hello: the desktop has not answered.
            case hello
            /// The stream's first picture.
            case picture
        }

        private enum Showing {
            /// No picture to draw: what the session waits for is said in words, on the
            /// system's glass, and there is no desktop to point at.
            case nothing(Awaits)
            /// A picture that is not known to be the desktop's now: the last one of the
            /// session before this, or this session's as the screen was last hidden or the
            /// session ended. It is drawn dimmed until a picture comes, and is nothing to
            /// point at.
            case stale(Still, Drawn)
            /// The picture last decoded, where it is drawn.
            case live(Still, Drawn)
        }

        private var showing: Showing
        private let pictureLayer = AVSampleBufferDisplayLayer()
        /// What the screen says while it has no picture.
        private let waiting = UIButton(configuration: .glass())

        // MARK: The cursor

        private enum Look {
            /// No cursor has come: the system's pointer is left as it is.
            case system
            /// The desktop hides its cursor.
            case hidden
            case image(CGImage, Voxl.Cursor.Image)
        }

        private enum Pointing {
            case away
            case at(CGPoint)
        }

        private var look = Look.system
        /// Where the mouse's pointer hovers over the view.
        private var hovering = Pointing.away
        /// Where the mouse's pointer is while one of its buttons is down.
        private var pressing = Pointing.away
        private let cursorLayer = CALayer()
        private lazy var pointerInteraction = UIPointerInteraction(delegate: self)
        /// Whether the system's pointer was last said to be hidden over the view.
        private var hidesPointer = false

        // MARK: Input

        /// What types into the desktop.
        private enum Typing {
            /// A hardware keyboard is attached: its keys are the desktop's as they go down
            /// and come up, and the system's keyboard is never asked onto the screen.
            case hardware
            /// None is: the screen's control brings the system's keyboard and sends it
            /// away.
            case onScreen
        }

        /// What types now, as the system says: it keeps one keyboard that stands for all
        /// that are attached, and none when none is.
        private var typing: Typing {
            GCKeyboard.coalesced == nil ? .onScreen : .hardware
        }

        /// What an input is to the timings.
        private enum Stamp {
            case untimed
            /// An input the timings follow, and the system's time for its event.
            case event(Timings.Kind, TimeInterval)
        }

        private enum Measuring {
            case off
            /// The stopwatch, where its report is drawn, and what sees fingers lift.
            case on(Stopwatch, UIButton, Witness)
        }

        private let measuring: Measuring

        private enum Pacing {
            case systems
            /// The link that asks the display for its highest rate, paused while the
            /// screen is not seen or has no session.
            case full(CADisplayLink)
        }

        private let pacing: Pacing

        /// Apple's keyboards: Command is the shortcut key, as the page has it on an iPad.
        /// The key bar draws its Control as the keyboard latches it.
        private var keyboard = DeviceKeyboard(shortcut: .command) {
            didSet { if keyboard.control != oldValue.control { keyBar.show(control: keyboard.control) } }
        }
        /// What an on-screen keyboard types into: the first responder while the person
        /// wants that keyboard, in place of this view.
        private lazy var entry = TextEntry(
            type: { [weak self] typed in self?.type(typed) },
            firstResponder: { [weak self] isIt in self?.entryFocused(isIt) })
        /// The control that brings the on-screen keyboard and sends it away, as the page's
        /// toolbar has one that does.
        private let keyboardControl = Control(ScreenView.keyboardDown)
        /// The control below it, in the corner, that shows the key bar and hides it.
        private let keyBarControl = Control(ScreenView.keyBarHidden)
        /// The two controls, one over the other, the key bar's in the corner so that the
        /// bar on its row sits right on a keyboard that is up: all of the screen's
        /// controls, drawn or not as one.
        private lazy var controlStack = UIStackView(
            arrangedSubviews: [keyboardControl, keyBarControl])
        /// The keys a terminal needs that an on-screen keyboard has none of, hidden until
        /// they are asked for.
        private lazy var keyBar = KeyBar { [weak self] struck in self?.struck(struck) }
        /// The part of the view the picture is drawn in: all of it, edge to edge, but for
        /// what a keyboard on the screen covers. Nothing else is taken from it: not the
        /// safe area, not the controls, which float over it.
        private let room = UILayoutGuide()
        private var pointer = Pointer()
        private var mouse = Mouse()
        /// The system's recognisers of fingers that stay where they came down, and what
        /// each recognises and clicks (`FingerGesture.all`).
        private var presses: [UIGestureRecognizer: (FingerGesture.Press, PointerButton)] = [:]
        /// The system's recognisers of fingers that move, and what each does.
        private var slides: [UIPanGestureRecognizer: FingerGesture.Slide] = [:]
        /// Where the fingers that pan were as their pan began.
        private var fingersPanAt = Pointing.away

        init(
            transport: any Transport, last: LastPicture, diagnostics: Diagnostics, pace: Pace,
            decoder: @escaping Decoder, onLive: @escaping @MainActor () -> Void,
            onTold: @escaping @MainActor (Told) -> Void,
            onEnd: @escaping @MainActor (End, LastPicture) -> Void
        ) {
            switch pace {
            case .systems: pacing = .systems
            case .full:
                let link = CADisplayLink(target: Beat(), selector: #selector(Beat.beat(_:)))
                link.isPaused = true
                link.add(to: .main, forMode: .common)
                pacing = .full(link)
            }
            switch diagnostics {
            case .off:
                measuring = .off
                running = .unseen(Unbegun(transport: transport, decoder: decoder))
            case .timings:
                let stopwatch = Stopwatch()
                measuring = .on(stopwatch, UIButton(configuration: .glass()), Witness())
                running = .unseen(
                    Unbegun(
                        transport: TimedTransport(timed: transport, stopwatch: stopwatch),
                        decoder: decoder))
            }
            showing = .nothing(.hello)
            self.onLive = onLive
            self.onTold = onTold
            self.onEnd = onEnd
            super.init(frame: .zero)

            backgroundColor = .black
            // The picture is drawn over its whole surface, whatever its own size: the
            // surface has its shape (`object-fit: fill` in web/index.html).
            pictureLayer.videoGravity = .resize
            layer.addSublayer(pictureLayer)
            cursorLayer.isHidden = true
            layer.addSublayer(cursorLayer)
            addInteraction(pointerInteraction)
            recognisers()
            listen()
            addSubview(entry)
            controls()

            // The picture of the session before this one is shown until this one's comes.
            // A layer that does not take it leaves the screen with none.
            switch last {
            case .none: break
            case .picture(let still):
                do throws(DecoderFault) {
                    try enqueue(still.sample)
                    showing = .stale(still, .nowhere)
                } catch {}
            }
            mark()
        }

        /// The session begins, in the window the screen is first seen in: its picture is
        /// wanted from the first.
        private func begin(_ unbegun: Unbegun, in window: WindowSize) {
            let (inputs, continuation) = AsyncStream.makeStream(of: Input.self)
            running = .running(continuation)
            let decoder = unbegun.decoder { [weak self] (picture: Picture) async throws(DecoderFault) in
                try await self?.show(picture)
            }
            let video: any VideoDecoder =
                switch measuring {
                case .off: decoder
                case .on(let stopwatch, _, _): TimedDecoder(timed: decoder, stopwatch: stopwatch)
                }
            let viewer = Onlooker(self)
            let (transport, onEnd) = (unbegun.transport, onEnd)
            Task { [weak self] in
                let end = await Driver.run(
                    over: transport, video: video, audio: NoSound(), viewer: viewer,
                    window: window, wants: Wants(video: true, sound: false), inputs: inputs)
                onEnd(end, self?.ended() ?? .none)
            }
            offerClipboard()
        }

        /// The session is over: the picture it leaves is no longer live, and is what the
        /// host is handed.
        private func ended() -> LastPicture {
            running = .over
            rest()
            mark()
            pace()
            switch showing {
            case .nothing: return .none
            case .stale(let still, _), .live(let still, _): return .picture(still)
            }
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a screen is made with its transport")
        }

        isolated deinit {
            switch pacing {
            case .systems: break
            case .full(let link): link.invalidate()
            }
            // A screen let go closes its session.
            switch running {
            case .running(let inputs): inputs.finish()
            case .unseen, .over: break
            }
        }

        /// Closes the session: its end is the viewer's close. A screen nobody ever saw
        /// has no session to close, and is told so at once.
        func close() {
            switch running {
            case .unseen:
                onEnd(.closed, ended())
            case .running(let inputs):
                inputs.finish()
                running = .over
            case .over: break
            }
        }

        private func tell(_ inputs: [Input]) {
            switch running {
            case .running(let session): for input in inputs { session.yield(input) }
            case .unseen, .over: break
            }
        }

        private func say(_ says: [Say]) {
            tell(says.map(Input.say))
        }

        /// Says what an input came to, the timings following its first word if they are
        /// on and it is one they follow.
        private func say(_ says: [Say], _ stamp: Stamp) {
            if case .on(let stopwatch, _, _) = measuring, case .event(let kind, let event) = stamp,
                let first = says.first
            {
                stopwatch.said(kind, event: event, as: first.up.framed)
            }
            say(says)
        }

        // MARK: What is seen

        /// Whether the view's scene is in the foreground: as the scene's state said when
        /// the view came to its window, and as the scene's own words have said since. A
        /// scene that is entering the foreground still says it is in the background, and
        /// one that then stays inactive (under a system alert) says nothing more: its
        /// word that it enters is the one to go by.
        private var inForeground = false

        /// What can be seen of the screen now: the session begins the first time it is
        /// seen, and is told each change after that, where it is news. The screen's window
        /// is the room it has for the picture: all of the view, but for what a keyboard on
        /// the screen covers, so the desktop is asked to be the size of what is left and
        /// its picture stays a pixel to a pixel. A layout has the keyboard's frame as it
        /// will be when it has come or gone, not each step of its way there, so the
        /// desktop is asked once for each.
        private func see() {
            let next = Sight(
                inWindow: window != nil, inForeground: inForeground,
                size: WindowSize(width: room.layoutFrame.width, height: room.layoutFrame.height))
            let was = sight
            sight = next
            switch (running, next) {
            case (.unseen(let unbegun), .shown(let window)): begin(unbegun, in: window)
            case (.running, _): tell(was.inputs(becoming: next))
            case (.unseen, .hidden), (.over, _): break
            }
            switch (was, next) {
            case (.hidden, .shown): restore()
            case (.shown, .hidden):
                // Nobody sees it, and what the desktop shows from now on is not shown
                // here: the picture is at rest before the system takes its own of the app.
                rest()
                mark()
            case (.shown, .shown), (.hidden, .hidden): break
            }
            pace()
        }

        /// Asks the display for its highest rate while the screen is seen with a session
        /// on, and stops asking otherwise. The rate is the display's own word.
        private func pace() {
            guard case .full(let link) = pacing else { return }
            switch (running, sight, window?.windowScene?.screen) {
            case (.running, .shown, let screen?):
                let most = Float(screen.maximumFramesPerSecond)
                link.preferredFrameRateRange = CAFrameRateRange(
                    minimum: most, maximum: most, preferred: most)
                link.isPaused = false
            case (.running, .shown, nil), (.running, .hidden, _), (.unseen, _, _), (.over, _, _):
                link.isPaused = true
            }
        }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if let scene = window?.windowScene {
                switch scene.activationState {
                case .foregroundActive, .foregroundInactive: inForeground = true
                case .background, .unattached: inForeground = false
                @unknown default: inForeground = false
                }
                takeKeys()
            }
            see()
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            see()
            lay()
        }

        private func listen() {
            let center = NotificationCenter.default
            for (name, heard) in [
                (UIScene.didEnterBackgroundNotification, #selector(sceneLeft(_:))),
                (UIScene.willEnterForegroundNotification, #selector(sceneCame(_:))),
                (UIScene.didActivateNotification, #selector(sceneActive(_:))),
                (UIScene.willDeactivateNotification, #selector(sceneLostFocus(_:))),
            ] {
                center.addObserver(self, selector: heard, name: name, object: nil)
            }
            center.addObserver(
                self, selector: #selector(pasteboardChanged(_:)),
                name: UIPasteboard.changedNotification, object: UIPasteboard.general)
            for name in [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect] {
                center.addObserver(self, selector: #selector(keyboardsChanged), name: name, object: nil)
            }
            registerForTraitChanges([UITraitDisplayScale.self]) {
                (screen: ScreenView, _: UITraitCollection) in screen.setNeedsLayout()
            }
        }

        /// Whether a scene's notification is of the scene this view is in.
        private func isOurs(_ notification: Notification) -> Bool {
            guard let scene = notification.object as? UIScene, let ours = window?.windowScene
            else { return false }
            return scene === ours
        }

        @objc private func sceneLeft(_ notification: Notification) {
            guard isOurs(notification) else { return }
            inForeground = false
            see()
        }

        /// The scene enters the foreground.
        @objc private func sceneCame(_ notification: Notification) {
            guard isOurs(notification) else { return }
            inForeground = true
            see()
        }

        /// The scene is active in the foreground: what the device's clipboard came to hold
        /// while it was not is the desktop's. The picture is put back on the layer again if
        /// the system took it after the scene said it entered (`restore`): a scene that
        /// enters may not yet be one that can show video, and one that is active can. This
        /// second try has compiled and has not run on a device.
        @objc private func sceneActive(_ notification: Notification) {
            guard isOurs(notification) else { return }
            inForeground = true
            see()
            if case .shown = sight { restore() }
            offerClipboard()
        }

        /// The scene is no longer the one the keyboard types into, as a page's window that
        /// lost its focus: the keys' releases will not be heard.
        @objc private func sceneLostFocus(_ notification: Notification) {
            guard isOurs(notification) else { return }
            say(keyboard.lost())
        }

        // MARK: The picture

        /// Shows a picture the decoder put out: at once, in place of the one before it.
        /// One that cannot be shown is the decoder's fault, and ends the session.
        ///
        /// The layer is handed the decoder's own buffer, marked to be displayed
        /// immediately: no copy is made of it and no clock decides when it is seen.
        func show(_ picture: Picture) throws(DecoderFault) {
            let image = picture.image
            let (width, height) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image))
            let desk: Desk
            do throws(NotASize) { desk = try Desk(width: width, height: height) } catch {
                throw DecoderFault("a picture of \(width) x \(height) is no desktop's")
            }
            let sample = try ScreenView.sample(of: image)
            try enqueue(sample)
            if case .on(let stopwatch, let readout, _) = measuring, stopwatch.showed(pipe: picture.pipe) {
                readout.configuration?.attributedTitle = AttributedString(
                    stopwatch.report,
                    attributes: AttributeContainer([
                        .font: UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
                    ]))
            }
            let was = showing
            showing = .live(Still(sample: sample, desk: desk), .nowhere)
            lay()
            switch was {
            case .nothing, .stale:
                mark()
                onLive()
            case .live: break
            }
        }

        /// The session's hello came: what the screen waits for now is its first picture,
        /// and the app is told where the desktop's files are.
        fileprivate func greeted(_ hello: Hello) {
            if case .nothing(.hello) = showing {
                showing = .nothing(.picture)
                mark()
            }
            onTold(.files(hello.files))
        }

        /// The app is told what the session says for it.
        fileprivate func told(_ told: Told) {
            onTold(told)
        }

        /// A live picture comes to rest: it is the last the screen was handed, and no
        /// longer known to be what the desktop shows.
        private func rest() {
            if case .live(let still, let drawn) = showing { showing = .stale(still, drawn) }
        }

        /// Marks what is shown as what it is. With no picture, the screen says what it
        /// waits for while a session may still bring one; over a picture that is not live,
        /// it says it quietly, with the spinner alone. A picture that is not live is
        /// dimmed, at once; one that comes alive is lit, over the layer's own short
        /// animation, so nothing on the screen jumps.
        private func mark() {
            switch (showing, running) {
            case (.nothing(let awaits), .unseen), (.nothing(let awaits), .running):
                switch awaits {
                case .hello: waiting.configuration?.title = "Connecting to the desktop"
                case .picture: waiting.configuration?.title = "Waiting for the picture"
                }
                waiting.isHidden = false
            case (.stale, .unseen), (.stale, .running):
                waiting.configuration?.title = nil
                waiting.isHidden = false
            case (.nothing, .over), (.stale, .over), (.live, _): waiting.isHidden = true
            }
            switch showing {
            case .nothing: break
            case .stale:
                CATransaction.begin()
                CATransaction.setDisableActions(true)
                pictureLayer.opacity = LastPicture.dimmed
                CATransaction.commit()
            case .live: pictureLayer.opacity = 1
            }
        }

        /// A picture as the layer takes one: its buffer, with no time to be shown at.
        private static func sample(of image: CVImageBuffer) throws(DecoderFault) -> CMSampleBuffer {
            let sample: CMSampleBuffer
            do {
                sample = try CMSampleBuffer(
                    imageBuffer: image,
                    formatDescription: try CMVideoFormatDescription(imageBuffer: image),
                    sampleTiming: CMSampleTimingInfo(
                        duration: .invalid, presentationTimeStamp: .invalid,
                        decodeTimeStamp: .invalid))
            } catch {
                throw DecoderFault("a picture could not be made a sample to show: \(error)")
            }
            guard
                let samples = CMSampleBufferGetSampleAttachmentsArray(
                    sample, createIfNecessary: true) as NSArray?,
                let its = samples.firstObject as? NSMutableDictionary
            else { throw DecoderFault("a picture's sample cannot be marked to show at once") }
            its[kCMSampleAttachmentKey_DisplayImmediately] = true
            return sample
        }

        /// Hands the layer a picture. While the app may not show video (in the
        /// background) the system fails the layer and says a flush is needed before it
        /// takes more: that is no fault, and the picture is shown again when the screen is
        /// seen again (`restore`). A layer that failed otherwise, on this picture or since
        /// the one before, is a fault, with the layer's cause.
        private func enqueue(_ sample: CMSampleBuffer) throws(DecoderFault) {
            let renderer = pictureLayer.sampleBufferRenderer
            if renderer.requiresFlushToResumeDecoding {
                renderer.flush()
            } else if renderer.status == .failed {
                throw ScreenView.fault(of: renderer)
            }
            renderer.enqueue(sample)
            if renderer.status == .failed, !renderer.requiresFlushToResumeDecoding {
                throw ScreenView.fault(of: renderer)
            }
        }

        private static func fault(of renderer: AVSampleBufferVideoRenderer) -> DecoderFault {
            let why = renderer.error.map { "\($0)" } ?? "the layer gives no cause"
            return DecoderFault("the display took no picture: \(why)")
        }

        /// The screen is seen again, or its scene became active: the picture last shown is
        /// shown again, if the system took it from the layer while nobody saw it (it then
        /// says the layer needs a flush). So a screen that comes back shows the desktop as
        /// it was, dimmed with the spinner, until the keyframe its session asked for comes;
        /// never a black layer. A layer that fails at that has nobody to tell here: it stays
        /// failed, and the next picture's showing says so.
        private func restore() {
            guard pictureLayer.sampleBufferRenderer.requiresFlushToResumeDecoding else { return }
            switch showing {
            case .nothing: break
            case .stale(let still, _), .live(let still, _):
                do throws(DecoderFault) { try enqueue(still.sample) } catch {}
            }
        }

        /// Lays the picture out in the view as it is now, and the cursor over it.
        private func lay() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            switch showing {
            case .nothing: break
            case .stale(let still, _): showing = .stale(still, place(still))
            case .live(let still, _): showing = .live(still, place(still))
            }
            CATransaction.commit()
            drawCursor()
        }

        /// Places the layer for a picture in the room the view has, and says where.
        private func place(_ still: Still) -> Drawn {
            // The picture is fitted into what a keyboard on the screen leaves, so none of
            // it is under the keys: the desktop is asked to be that size, and until its
            // picture of that size comes the one before it is drawn smaller.
            let left = room.layoutFrame.size
            let size = WindowSize(width: left.width, height: left.height)
            do throws(NotASize) {
                let fit = try Fit(still.desk, in: size, pixelsPerPoint: traitCollection.displayScale)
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

        // MARK: The viewer

        fileprivate func cursor(_ cursor: Voxl.Cursor) {
            switch cursor {
            case .hidden: look = .hidden
            case .image(let image):
                // An image Core Graphics makes nothing of leaves the system's pointer.
                look = ScreenView.picture(of: image).map { .image($0, image) } ?? .system
            }
            switch look {
            case .system, .hidden: cursorLayer.contents = nil
            case .image(let drawn, _): cursorLayer.contents = drawn
            }
            drawCursor()
        }

        /// A cursor's pixels as an image: red, green, blue and alpha, not premultiplied.
        private static func picture(of image: Voxl.Cursor.Image) -> CGImage? {
            guard let pixels = CGDataProvider(data: Data(image.rgba) as CFData) else { return nil }
            return CGImage(
                width: Int(image.width), height: Int(image.height), bitsPerComponent: 8,
                bitsPerPixel: 32, bytesPerRow: Int(image.width) * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                provider: pixels, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        }

        /// Draws the desktop's cursor where the mouse's pointer is, as the page draws it
        /// (web/src/client/cursor.ts), and hides the system's pointer where the desktop's
        /// is drawn or hidden. Fingers have no pointer, and none is drawn for them.
        private func drawCursor() {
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
                case .away: cursorLayer.isHidden = true
                case .at(let point):
                    let drawn = image.drawn(atScale: fit.scale)
                    cursorLayer.frame = CGRect(
                        x: point.x - drawn.hotX, y: point.y - drawn.hotY, width: drawn.width,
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

        // MARK: The clipboard

        /// The device's clipboard as the app has accounted for it: one for the app, as the
        /// device's clipboard is one.
        private static var register = ClipboardRegister()

        /// The desktop's clipboard is the device's: text, or an image as a PNG.
        fileprivate func clipboard(_ clipboard: Clipboard) {
            ScreenView.register.take(clipboard, into: DevicePasteboard())
        }

        /// The device's clipboard goes to the desktop's, if it holds what the desktop has
        /// not had, while a session runs to take it and the scene is the active one. What
        /// another app put there the system asks the person before it is read, unless they
        /// set the app's "Paste from Other Apps" to Allow in Settings, which makes it
        /// silent; it is read only once it changed (`ClipboardRegister.offer`), so the
        /// system asks once for each copy, if it asks.
        private func offerClipboard() {
            guard case .running = running,
                window?.windowScene?.activationState == .foregroundActive
            else { return }
            say(ScreenView.register.offer(DevicePasteboard()))
        }

        /// The device's clipboard changed, by another app's hand or by the app's own write
        /// of the desktop's. The system may say so as the write is made, before the write is
        /// accounted for, so the register is asked once whatever changed it is done.
        @objc private func pasteboardChanged(_ notification: Notification) {
            Task { [weak self] in self?.offerClipboard() }
        }

        // MARK: The keyboard

        override var canBecomeFirstResponder: Bool { true }

        override func resignFirstResponder() -> Bool {
            let resigned = super.resignFirstResponder()
            if resigned { say(keyboard.lost()) }
            return resigned
        }

        /// Takes the hardware keyboard's keys, unless the on-screen keyboard's text entry
        /// has them: its keys come through it to this view.
        private func takeKeys() {
            if !entry.isFirstResponder { becomeFirstResponder() }
        }

        /// A hardware keyboard was attached or taken away. With one attached the screen
        /// itself has the keys: nothing on it takes text, so the system brings no
        /// keyboard and no bar of its own, and the control that would is not drawn.
        @objc private func keyboardsChanged() {
            switch typing {
            case .hardware:
                controlStack.isHidden = true
                showKeyBar(false)
                if entry.isFirstResponder { becomeFirstResponder() }
            case .onScreen:
                controlStack.isHidden = false
            }
        }

        /// The modifiers of the page's key events, as UIKit's flags.
        private static let modifiers: [(UIKeyModifierFlags, Modifier)] = [
            (.control, .control), (.command, .meta), (.shift, .shift), (.alternate, .alt),
        ]

        private static func flags(_ held: UIKeyModifierFlags) -> Set<Modifier> {
            Set(modifiers.filter { held.contains($0.0) }.map(\.1))
        }

        /// The presses that are a keyboard's keys, in the order they came, each with the
        /// system's time for it.
        private func keys(_ presses: Set<UIPress>) -> [(key: UIKey, at: TimeInterval)] {
            presses.sorted { $0.timestamp < $1.timestamp }.compactMap { press in
                press.key.map { ($0, press.timestamp) }
            }
        }

        // Every key is the desktop's, and is said as its press comes. The press is then
        // passed on, which is how the system comes to offer the key to `keyCommands`:
        // with nothing passed on it performs no command, and a held key is never said
        // again.
        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            for (key, at) in keys(presses) {
                say(
                    keyboard.pressed(
                        usage: key.keyCode.rawValue, typed: key.characters,
                        unmodified: key.charactersIgnoringModifiers,
                        flags: ScreenView.flags(key.modifierFlags)),
                    .event(.key, at))
            }
            switch measuring {
            case .off: super.pressesBegan(presses, with: event)
            case .on(let stopwatch, _, _):
                let began = Stopwatch.began()
                super.pressesBegan(presses, with: event)
                stopwatch.passedOn(since: began)
            }
        }

        override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            for (key, _) in keys(presses) { say(keyboard.released(usage: key.keyCode.rawValue)) }
            super.pressesEnded(presses, with: event)
        }

        override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            for (key, _) in keys(presses) { say(keyboard.released(usage: key.keyCode.rawValue)) }
            super.pressesCancelled(presses, with: event)
        }

        /// A command for each held key the system may repeat, which is the key itself:
        /// what it types with no modifier, and the modifiers it went down with. The
        /// system performs it as the key goes down and again for each repeat, at the
        /// delay and the rate of the person's Settings (Accessibility, Keyboards, Key
        /// Repeat), and that is all the screen knows of a repeat: it keeps no time. The
        /// command is before the system's own use of the key, so a key held is typed by
        /// the system into nothing: with the on-screen keyboard's text entry the first
        /// responder, a hardware key reaches the desktop once, from its press.
        override var keyCommands: [UIKeyCommand]? {
            keyboard.repeatable.map { key in
                let flags = ScreenView.modifiers.filter { key.flags.contains($0.1) }.map(\.0)
                let command = UIKeyCommand(
                    title: "", image: nil, action: #selector(systemSaidDown(_:)),
                    input: key.input, modifierFlags: UIKeyModifierFlags(flags),
                    propertyList: key.usage)
                command.wantsPriorityOverSystemBehavior = true
                command.repeatBehavior = .repeatable
                return command
            }
        }

        @objc private func systemSaidDown(_ command: UIKeyCommand) {
            guard let usage = command.propertyList as? Int else { return }
            say(keyboard.systemSaidDown(usage: usage))
        }

        // MARK: The on-screen keyboard

        private static let keyboardUp = Control.Face(
            symbol: "keyboard.chevron.compact.down", says: "Hide keyboard", lit: false)
        private static let keyboardDown = Control.Face(
            symbol: "keyboard", says: "Show keyboard", lit: false)
        private static let keyBarShown = Control.Face(
            symbol: "arrowkeys", says: "Hide keys", lit: true)
        private static let keyBarHidden = Control.Face(
            symbol: "arrowkeys", says: "Show keys", lit: false)

        /// The room the picture has, and the controls floating over it: the keyboard's
        /// control stacked on the key bar's in the corner at the system's margins and
        /// above a keyboard that is up, and the key bar beside its control, on its row.
        private func controls() {
            // The picture goes to the view's bottom edge while no keyboard is up.
            keyboardLayoutGuide.usesBottomSafeArea = false
            addLayoutGuide(room)
            // What the screen waits for, in the middle of it: words and the system's
            // spinner on glass, which is nothing to touch.
            waiting.configuration?.showsActivityIndicator = true
            waiting.configuration?.imagePadding = 10
            waiting.isUserInteractionEnabled = false
            waiting.translatesAutoresizingMaskIntoConstraints = false
            addSubview(waiting)
            keyboardControl.addTarget(self, action: #selector(toggleKeyboard), for: .primaryActionTriggered)
            keyBarControl.addTarget(
                self, action: #selector(toggleKeyBar), for: .primaryActionTriggered)
            controlStack.axis = .vertical
            controlStack.spacing = UIStackView.spacingUseSystem
            controlStack.translatesAutoresizingMaskIntoConstraints = false
            addSubview(controlStack)
            keyBar.translatesAutoresizingMaskIntoConstraints = false
            addSubview(keyBar)
            showKeyBar(false)
            keyboardsChanged()
            switch measuring {
            case .off: break
            case .on(_, let readout, let witness):
                // The timings' report, in a top corner, which is nothing to touch; and
                // what sees fingers lift, which takes no touch from anything.
                readout.configuration?.titleAlignment = .leading
                readout.configuration?.cornerStyle = .fixed
                readout.configuration?.background.cornerRadius = 16
                readout.configuration?.attributedTitle = AttributedString(
                    "timings: no key or pointer button answered yet",
                    attributes: AttributeContainer([
                        .font: UIFont.monospacedSystemFont(ofSize: 11, weight: .regular)
                    ]))
                readout.titleLabel?.numberOfLines = 0
                readout.isUserInteractionEnabled = false
                readout.translatesAutoresizingMaskIntoConstraints = false
                addSubview(readout)
                NSLayoutConstraint.activate([
                    readout.topAnchor.constraint(equalTo: layoutMarginsGuide.topAnchor),
                    readout.leadingAnchor.constraint(equalTo: layoutMarginsGuide.leadingAnchor),
                ])
                witness.cancelsTouchesInView = false
                witness.delaysTouchesEnded = false
                addGestureRecognizer(witness)
            }
            // The stack rests at the bottom margin, and rides above a keyboard that comes
            // up over it.
            let resting = controlStack.bottomAnchor.constraint(
                equalTo: layoutMarginsGuide.bottomAnchor)
            resting.priority = .defaultHigh
            NSLayoutConstraint.activate([
                waiting.centerXAnchor.constraint(equalTo: room.centerXAnchor),
                waiting.centerYAnchor.constraint(equalTo: room.centerYAnchor),
                room.topAnchor.constraint(equalTo: topAnchor),
                room.leadingAnchor.constraint(equalTo: leadingAnchor),
                room.trailingAnchor.constraint(equalTo: trailingAnchor),
                room.bottomAnchor.constraint(equalTo: keyboardLayoutGuide.topAnchor),
                controlStack.trailingAnchor.constraint(equalTo: layoutMarginsGuide.trailingAnchor),
                controlStack.bottomAnchor.constraint(
                    lessThanOrEqualTo: layoutMarginsGuide.bottomAnchor),
                keyboardLayoutGuide.topAnchor.constraint(
                    greaterThanOrEqualToSystemSpacingBelow: controlStack.bottomAnchor,
                    multiplier: 1),
                resting,
                controlStack.leadingAnchor.constraint(
                    equalToSystemSpacingAfter: keyBar.trailingAnchor, multiplier: 1),
                keyBar.centerYAnchor.constraint(equalTo: keyBarControl.centerYAnchor),
                keyBar.leadingAnchor.constraint(
                    greaterThanOrEqualTo: layoutMarginsGuide.leadingAnchor),
            ])
        }

        @objc private func toggleKeyboard() {
            switch (typing, entry.isFirstResponder) {
            case (.onScreen, false): entry.becomeFirstResponder()
            case (.onScreen, true), (.hardware, _): becomeFirstResponder()
            }
        }

        @objc private func toggleKeyBar() {
            showKeyBar(keyBar.isHidden)
        }

        /// Shows the key bar, or hides it; hidden, it holds Control for no key, and its
        /// control says it would show it.
        private func showKeyBar(_ shown: Bool) {
            keyBar.isHidden = !shown
            if !shown { keyboard.control = .off }
            keyBarControl.face = shown ? ScreenView.keyBarShown : ScreenView.keyBarHidden
        }

        /// A key of the key bar's was touched: its key pressed, held or let go, as a
        /// hardware keyboard's would be; or Control tapped, which latches it.
        private func struck(_ struck: KeyBar.Struck) {
            switch struck {
            case .down(let usage):
                say(keyboard.pressed(usage: usage, typed: "", unmodified: "", flags: []))
            case .repeated(let usage): say(keyboard.repeated(usage: usage))
            case .up(let usage): say(keyboard.released(usage: usage))
            case .latch(let taps): keyboard.control = keyboard.control.tapped(count: taps)
            }
        }

        /// An on-screen keyboard typed.
        private func type(_ typed: Typed) {
            say(keyboard.type(typed), .event(.typed, Stopwatch.began()))
        }

        /// The text entry became the first responder, or no longer is. As it leaves, the
        /// hardware keys held are let go, as when this view loses them: their releases
        /// may go unheard.
        private func entryFocused(_ isIt: Bool) {
            keyboardControl.face = isIt ? ScreenView.keyboardUp : ScreenView.keyboardDown
            if !isIt { say(keyboard.lost()) }
        }

        /// A touch on the screen's own control is the control's, and no gesture on the
        /// desktop.
        func gestureRecognizer(_ recogniser: UIGestureRecognizer, shouldReceive touch: UITouch)
            -> Bool
        {
            !(touch.view is UIControl)
        }

        // MARK: The mouse, and fingers

        /// Says what `does` says of the desktop as it is drawn. With no live picture
        /// drawn there is no desktop to point at, and nothing is said.
        private func desktop(_ stamp: Stamp = .untimed, _ does: (Surface, Desk) -> [Command]) {
            guard case .live(let still, .at(let fit)) = showing else { return }
            say(does(fit.surface, still.desk).map(Say.command), stamp)
        }

        /// Says what `does` says of a place on the desktop as it is drawn.
        private func point(
            at point: CGPoint, _ stamp: Stamp = .untimed,
            _ does: (Place, Surface, Desk) -> [Command]
        ) {
            guard let place = try? Place(x: point.x, y: point.y) else { return }
            desktop(stamp) { surface, desk in does(place, surface, desk) }
        }

        private func recognisers() {
            let hover = UIHoverGestureRecognizer(target: self, action: #selector(hovered(_:)))
            let mouseOnly = [NSNumber(value: UITouch.TouchType.indirectPointer.rawValue)]
            hover.allowedTouchTypes = mouseOnly
            // A scroll alone: two fingers on a trackpad, or a mouse's wheel.
            let scroll = UIPanGestureRecognizer(target: self, action: #selector(scrolled(_:)))
            scroll.allowedScrollTypesMask = .all
            scroll.allowedTouchTypes = []

            let fingers = [
                NSNumber(value: UITouch.TouchType.direct.rawValue),
                NSNumber(value: UITouch.TouchType.pencil.rawValue),
            ]
            let touches = FingerGesture.all.map(recogniser(of:))
            for recogniser in touches {
                recogniser.allowedTouchTypes = fingers
            }
            for recogniser in [hover, scroll] + touches {
                recogniser.delegate = self
                addGestureRecognizer(recogniser)
            }
        }

        /// The system's recogniser of a gesture of fingers, which says it to `pressed` or
        /// `slid`. Each is the system's own, with its own times and distances: a hold is as
        /// long, and as still, as the system's long press. No two of them recognise one
        /// touch: a finger that moves before its hold is recognised is a slide, and one
        /// whose hold is recognised presses no button but the hold's.
        private func recogniser(of gesture: FingerGesture) -> UIGestureRecognizer {
            switch gesture {
            case .press(let fingers, .tap, let button):
                let tap = UITapGestureRecognizer(target: self, action: #selector(pressed(_:)))
                tap.numberOfTouchesRequired = fingers
                presses[tap] = (.tap, button)
                return tap
            case .press(let fingers, .hold, let button):
                let hold = UILongPressGestureRecognizer(
                    target: self, action: #selector(pressed(_:)))
                hold.numberOfTouchesRequired = fingers
                presses[hold] = (.hold, button)
                return hold
            case .slide(let fingers, let slide):
                let pan = UIPanGestureRecognizer(target: self, action: #selector(slid(_:)))
                pan.minimumNumberOfTouches = fingers
                pan.maximumNumberOfTouches = fingers
                slides[pan] = slide
                return pan
            }
        }

        @objc private func hovered(_ hover: UIHoverGestureRecognizer) {
            switch hover.state {
            case .began, .changed:
                let at = hover.location(in: self)
                hovering = .at(at)
                point(at: at) { place, surface, desk in
                    pointer.move(to: place, on: surface, of: desk)
                }
            case .ended, .cancelled, .failed: hovering = .away
            case .possible: break
            @unknown default: break
            }
            drawCursor()
        }

        /// A mouse's touch: it is there while a button of the mouse's is down, and its
        /// event says which are.
        private func mouseTouch(in touches: Set<UITouch>) -> UITouch? {
            touches.first { $0.type == .indirectPointer }
        }

        private func mouseMoved(
            _ touches: Set<UITouch>, _ event: UIEvent?, _ stamp: Stamp = .untimed
        ) {
            guard let touch = mouseTouch(in: touches), let event else { return }
            let at = touch.location(in: self)
            pressing = .at(at)
            let held = PointerButton.down(inMask: event.buttonMask.rawValue)
            point(at: at, stamp) { place, surface, desk in
                mouse.at(place, holding: held, &pointer, on: surface, of: desk)
            }
            drawCursor()
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
            takeKeys()
            // A mouse's touch begins as one of its buttons goes down.
            mouseMoved(touches, event, event.map { .event(.pointer, $0.timestamp) } ?? .untimed)
        }

        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
            mouseMoved(touches, event)
        }

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
            guard let touch = mouseTouch(in: touches) else { return }
            let at = touch.location(in: self)
            pressing = .away
            hovering = .at(at)
            point(at: at) { place, surface, desk in
                mouse.at(place, holding: [], &pointer, on: surface, of: desk)
            }
            drawCursor()
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
            guard mouseTouch(in: touches) != nil else { return }
            pressing = .away
            say(mouse.cancelled(pointer).map(Say.command))
            drawCursor()
        }

        /// Fingers were recognised where they came down: their button is clicked there,
        /// once, as they are recognised. A tap is recognised as its fingers lift, and a hold
        /// while they are still down; what the system says of a hold after that clicks
        /// nothing.
        @objc private func pressed(_ recogniser: UIGestureRecognizer) {
            guard case let (press, button)? = presses[recogniser] else { return }
            let stamp: Stamp
            switch (press, recogniser.state) {
            case (.tap, .ended):
                // A tap is said as the fingers lift: the system's time for that is the tap's.
                switch measuring {
                case .off: stamp = .untimed
                case .on(_, _, let witness): stamp = .event(.pointer, witness.lifted)
                }
            case (.hold, .began): stamp = .untimed
            case (.tap, _), (.hold, _): return
            }
            point(at: recogniser.location(in: self), stamp) { place, surface, desk in
                pointer.tap(button, at: place, on: surface, of: desk)
            }
        }

        /// Fingers moved: they drag a button, or pan the desktop's content.
        @objc private func slid(_ pan: UIPanGestureRecognizer) {
            switch slides[pan] {
            case .drag(let button)?: drag(button, pan)
            case .pan?: panned(pan)
            case nil: break
            }
        }

        private func drag(_ button: PointerButton, _ slide: UIPanGestureRecognizer) {
            let at = slide.location(in: self)
            switch slide.state {
            case .began:
                // The system says a slide once the finger moved: where it came down is
                // where it is, less how far it moved.
                let moved = slide.translation(in: self)
                point(at: at) { place, surface, desk in
                    guard let start = try? place.before(dx: moved.x, dy: moved.y) else { return [] }
                    return pointer.slideBegan(button, from: start, to: place, on: surface, of: desk)
                }
            case .changed:
                point(at: at) { place, surface, desk in
                    pointer.move(to: place, on: surface, of: desk)
                }
            case .ended:
                point(at: at) { place, surface, desk in
                    pointer.button(button, .up, at: place, on: surface, of: desk)
                }
            case .cancelled, .failed: say(pointer.cancel().map(Say.command))
            case .possible: break
            @unknown default: break
            }
        }

        /// How far a pan has moved the desktop's content since it last said; none for a
        /// pan that says nothing more.
        private func moved(by pan: UIPanGestureRecognizer) -> CGPoint? {
            switch pan.state {
            case .began, .changed, .ended:
                let moved = pan.translation(in: self)
                pan.setTranslation(.zero, in: self)
                return moved
            case .cancelled, .failed, .possible: return nil
            @unknown default: return nil
            }
        }

        /// Fingers on the screen pan: the desktop's content follows them, under the place
        /// the fingers were as the pan began (the system's place for a pan moves with it).
        private func panned(_ pan: UIPanGestureRecognizer) {
            if pan.state == .began { fingersPanAt = .at(pan.location(in: self)) }
            guard let moved = moved(by: pan), case .at(let began) = fingersPanAt else { return }
            point(at: began, .event(.scroll, Stopwatch.began())) { place, surface, desk in
                pointer.pan(dx: moved.x, dy: moved.y, at: place, on: surface, of: desk)
            }
        }

        /// Two fingers on a trackpad, or a mouse's wheel: the desktop's content follows,
        /// where the mouse's pointer is.
        @objc private func scrolled(_ pan: UIPanGestureRecognizer) {
            guard let moved = moved(by: pan) else { return }
            desktop(.event(.scroll, Stopwatch.began())) { surface, desk in
                pointer.scroll(dx: moved.x, dy: moved.y, on: surface, of: desk)
            }
        }
    }
#endif
