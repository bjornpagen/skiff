// The screen of a native viewer on iOS: a view that runs one session and is everything the
// session meets of a viewer. It draws each picture the decoder puts out, is the session's
// `Viewer` (the cursor, the clipboard), and says what a keyboard on the screen, a hardware
// keyboard, a mouse or trackpad and fingers do, with its window's size and whether anybody
// can see it.
//
// It decides nothing: where the picture is drawn, what is seen, how the cursor is drawn and
// what each device says are Voxl's (`Fit`, `Sight`, `Cursor.Image.drawn`,
// `HardwareKeyboard`, `OnScreenKeyboard`, `Mouse`, `Pointer`), which tests hold; this file
// hands them UIKit's events and does what they say.
//
// It draws one thing of its own over the picture: a button in the system's glass that
// brings the on-screen keyboard and sends it away. That keyboard types into `TextEntry`.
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
// drawn only in the simulator; and two fingers panning, a mouse's buttons past the second
// and the desktop's clipboard image have not run at all.
#if canImport(UIKit)
    import AVFoundation
    import CoreMedia
    import CoreVideo
    import UIKit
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

        func hello(_ hello: Hello) async {}

        func cursor(_ cursor: Voxl.Cursor) async {
            screen?.cursor(cursor)
        }

        func clipboard(_ clipboard: Clipboard) async {
            screen?.clipboard(clipboard)
        }

        func microphone(on: Bool) async {}
    }

    @MainActor
    final class ScreenView: UIView, UIPointerInteractionDelegate, UIGestureRecognizerDelegate {
        typealias Picture = VideoToolboxAV1Decoder.Picture

        // MARK: The session

        private enum Running {
            /// The session runs, and hears what is put here.
            case running(AsyncStream<Input>.Continuation)
            /// The session was closed, or ended.
            case over
        }

        private var running: Running
        /// What the session was last told can be seen of the screen.
        private var sight = Sight.hidden
        /// Whether the view's scene is in the foreground, as the scene last said.
        private var inForeground = false

        // MARK: The picture

        private enum Drawn {
            /// The window is no size a picture fits.
            case nowhere
            case at(Fit)
        }

        private enum Showing {
            /// No picture has come: there is no desktop to point at.
            case nothing
            /// The picture last shown, the desktop it is of, and where it is drawn.
            case picture(CMSampleBuffer, Desk, Drawn)
        }

        private var showing = Showing.nothing
        private let pictureLayer = AVSampleBufferDisplayLayer()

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

        /// Apple's keyboards: Command is the shortcut key, as the page has it on an iPad.
        private var keyboard = HardwareKeyboard(shortcut: .command)
        /// What an on-screen keyboard types into: the first responder while the person
        /// wants that keyboard, in place of this view.
        private lazy var entry = TextEntry(
            say: { [weak self] says in self?.say(says) },
            firstResponder: { [weak self] isIt in self?.entryFocused(isIt) })
        /// The one control the screen draws over the picture: it brings the on-screen
        /// keyboard and sends it away, as the page's toolbar has one that does.
        private let keyboardControl = UIButton(configuration: .glass())
        /// The part of the view the picture is drawn in: all of it, but for what a
        /// keyboard on the screen covers.
        private let room = UILayoutGuide()
        private var pointer = Pointer()
        private var mouse = Mouse()
        /// Where the two fingers that pan were as their pan began.
        private var fingersPanAt = Pointing.away

        init(
            transport: any Transport,
            decoder: (@escaping @Sendable (Picture) async throws(DecoderFault) -> Void)
                -> any VideoDecoder,
            onEnd: @escaping @MainActor (End) -> Void
        ) {
            let (inputs, continuation) = AsyncStream.makeStream(of: Input.self)
            running = .running(continuation)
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

            let video = decoder { [weak self] (picture: Picture) async throws(DecoderFault) in
                try await self?.show(picture)
            }
            let viewer = Onlooker(self)
            let (window, wants) = (sight.window, Wants(video: sight.wantsVideo, sound: false))
            Task { [weak self] in
                let end = await Driver.run(
                    over: transport, video: video, audio: NoSound(), viewer: viewer,
                    window: window, wants: wants, inputs: inputs)
                self?.running = .over
                onEnd(end)
            }
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a screen is made with its transport")
        }

        deinit {
            // A screen let go closes its session.
            switch running {
            case .running(let inputs): inputs.finish()
            case .over: break
            }
        }

        /// Closes the session: its end is the viewer's close.
        func close() {
            switch running {
            case .running(let inputs):
                inputs.finish()
                running = .over
            case .over: break
            }
        }

        private func tell(_ inputs: [Input]) {
            switch running {
            case .running(let session): for input in inputs { session.yield(input) }
            case .over: break
            }
        }

        private func say(_ says: [Say]) {
            tell(says.map(Input.say))
        }

        // MARK: What is seen

        /// Tells the session what can be seen of the screen now, where that is news.
        private func see() {
            let next = Sight(
                inWindow: window != nil, inForeground: inForeground,
                size: WindowSize(width: bounds.width, height: bounds.height))
            tell(sight.inputs(becoming: next))
            let (was, now) = (sight.wantsVideo, next.wantsVideo)
            sight = next
            if !was, now { restore() }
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
                (UIScene.willDeactivateNotification, #selector(sceneLostFocus(_:))),
            ] {
                center.addObserver(self, selector: heard, name: name, object: nil)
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

        @objc private func sceneCame(_ notification: Notification) {
            guard isOurs(notification) else { return }
            inForeground = true
            see()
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
            showing = .picture(sample, desk, .nowhere)
            lay()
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

        /// The screen is seen again: the picture last shown is shown again, if the system
        /// took it from the layer while nobody saw it. A layer that fails at that has
        /// nobody to tell here: it stays failed, and the next picture's showing says so.
        private func restore() {
            guard case .picture(let sample, _, _) = showing,
                pictureLayer.sampleBufferRenderer.requiresFlushToResumeDecoding
            else { return }
            do throws(DecoderFault) { try enqueue(sample) } catch {}
        }

        /// Lays the picture out in the view as it is now, and the cursor over it.
        private func lay() {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            switch showing {
            case .nothing: break
            case .picture(let sample, let desk, _):
                // The desktop keeps the size it was asked to be while a keyboard is on the
                // screen (a new size would lay out every window on it again): its picture
                // is fitted into what the keyboard leaves, so none of it is under the keys.
                let left = room.layoutFrame.size
                let size = WindowSize(width: left.width, height: left.height)
                do throws(NotASize) {
                    let fit = try Fit(desk, in: size, pixelsPerPoint: traitCollection.displayScale)
                    let surface = fit.surface
                    pictureLayer.frame = CGRect(
                        x: surface.left, y: surface.top, width: surface.width,
                        height: surface.height)
                    pictureLayer.isHidden = false
                    showing = .picture(sample, desk, .at(fit))
                } catch {
                    pictureLayer.isHidden = true
                    showing = .picture(sample, desk, .nowhere)
                }
            }
            CATransaction.commit()
            drawCursor()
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
            case (.image(_, let image), .picture(_, _, .at(let fit))):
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
            case (.system, _), (.image, .nothing), (.image, .picture(_, _, .nowhere)):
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

        /// The desktop's clipboard is the device's: text, or an image as a PNG. The device's
        /// is not the desktop's: reading it asks the person each time (see `HardwareKeyboard`).
        fileprivate func clipboard(_ clipboard: Clipboard) {
            switch clipboard {
            case .text(let text): UIPasteboard.general.string = text
            case .image(let png):
                UIPasteboard.general.setData(Data(png), forPasteboardType: "public.png")
            }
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

        /// The modifiers of the page's key events, as UIKit's flags.
        private static let modifiers: [(UIKeyModifierFlags, Modifier)] = [
            (.control, .control), (.command, .meta), (.shift, .shift), (.alternate, .alt),
        ]

        private static func flags(_ held: UIKeyModifierFlags) -> Set<Modifier> {
            Set(modifiers.filter { held.contains($0.0) }.map(\.1))
        }

        /// The presses that are a keyboard's keys, in the order they came.
        private func keys(_ presses: Set<UIPress>) -> [UIKey] {
            presses.sorted { $0.timestamp < $1.timestamp }.compactMap(\.key)
        }

        // Every key is the desktop's, and is said as its press comes. The press is then
        // passed on, which is how the system comes to offer the key to `keyCommands`:
        // with nothing passed on it performs no command, and a held key is never said
        // again.
        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            for key in keys(presses) {
                say(
                    keyboard.pressed(
                        usage: key.keyCode.rawValue, typed: key.characters,
                        unmodified: key.charactersIgnoringModifiers,
                        flags: ScreenView.flags(key.modifierFlags)))
            }
            super.pressesBegan(presses, with: event)
        }

        override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            for key in keys(presses) { say(keyboard.released(usage: key.keyCode.rawValue)) }
            super.pressesEnded(presses, with: event)
        }

        override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            for key in keys(presses) { say(keyboard.released(usage: key.keyCode.rawValue)) }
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

        private static let keyboardShown = (symbol: "keyboard.chevron.compact.down", says: "Hide keyboard")
        private static let keyboardHidden = (symbol: "keyboard", says: "Show keyboard")

        /// The keyboard's control, in the system's glass, floating over the picture's
        /// corner at the system's margins and over a keyboard that is up; and the room
        /// the picture has.
        private func controls() {
            // The picture goes to the view's bottom edge while no keyboard is up.
            keyboardLayoutGuide.usesBottomSafeArea = false
            addLayoutGuide(room)
            keyboardControl.translatesAutoresizingMaskIntoConstraints = false
            keyboardControl.addTarget(self, action: #selector(toggleKeyboard), for: .primaryActionTriggered)
            addSubview(keyboardControl)
            control(keyboardUp: false)
            let resting = keyboardControl.bottomAnchor.constraint(
                equalTo: layoutMarginsGuide.bottomAnchor)
            resting.priority = .defaultHigh
            NSLayoutConstraint.activate([
                room.topAnchor.constraint(equalTo: topAnchor),
                room.leadingAnchor.constraint(equalTo: leadingAnchor),
                room.trailingAnchor.constraint(equalTo: trailingAnchor),
                room.bottomAnchor.constraint(equalTo: keyboardLayoutGuide.topAnchor),
                keyboardControl.trailingAnchor.constraint(equalTo: layoutMarginsGuide.trailingAnchor),
                keyboardControl.bottomAnchor.constraint(
                    lessThanOrEqualTo: layoutMarginsGuide.bottomAnchor),
                keyboardLayoutGuide.topAnchor.constraint(
                    greaterThanOrEqualToSystemSpacingBelow: keyboardControl.bottomAnchor,
                    multiplier: 1),
                resting,
            ])
        }

        @objc private func toggleKeyboard() {
            if entry.isFirstResponder { becomeFirstResponder() } else { entry.becomeFirstResponder() }
        }

        /// The control says which way it takes the keyboard now.
        private func control(keyboardUp: Bool) {
            let state = keyboardUp ? ScreenView.keyboardShown : ScreenView.keyboardHidden
            keyboardControl.configuration?.image = UIImage(systemName: state.symbol)
            keyboardControl.accessibilityLabel = state.says
        }

        /// The text entry became the first responder, or no longer is. As it leaves, the
        /// hardware keys held are let go, as when this view loses them: their releases
        /// may go unheard.
        private func entryFocused(_ isIt: Bool) {
            control(keyboardUp: isIt)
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

        /// Says what `does` says of the desktop as it is drawn. With no desktop drawn
        /// there is none to point at, and nothing is said.
        private func desktop(_ does: (Surface, Desk) -> [Command]) {
            guard case .picture(_, let desk, .at(let fit)) = showing else { return }
            say(does(fit.surface, desk).map(Say.command))
        }

        /// Says what `does` says of a place on the desktop as it is drawn.
        private func point(
            at point: CGPoint, _ does: (Place, Surface, Desk) -> [Command]
        ) {
            guard let place = try? Place(x: point.x, y: point.y) else { return }
            desktop { surface, desk in does(place, surface, desk) }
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
            let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
            let slide = UIPanGestureRecognizer(target: self, action: #selector(slid(_:)))
            slide.maximumNumberOfTouches = 1
            let twoTap = UITapGestureRecognizer(target: self, action: #selector(tappedWithTwo(_:)))
            twoTap.numberOfTouchesRequired = 2
            let twoPan = UIPanGestureRecognizer(
                target: self, action: #selector(pannedWithTwo(_:)))
            twoPan.minimumNumberOfTouches = 2
            twoPan.maximumNumberOfTouches = 2
            for recogniser in [tap, slide, twoTap, twoPan] {
                recogniser.allowedTouchTypes = fingers
            }
            for recogniser in [hover, scroll, tap, slide, twoTap, twoPan] {
                recogniser.delegate = self
                addGestureRecognizer(recogniser)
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

        private func mouseMoved(_ touches: Set<UITouch>, _ event: UIEvent?) {
            guard let touch = mouseTouch(in: touches), let event else { return }
            let at = touch.location(in: self)
            pressing = .at(at)
            let held = PointerButton.down(inMask: event.buttonMask.rawValue)
            point(at: at) { place, surface, desk in
                mouse.at(place, holding: held, &pointer, on: surface, of: desk)
            }
            drawCursor()
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
            takeKeys()
            mouseMoved(touches, event)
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

        @objc private func tapped(_ tap: UITapGestureRecognizer) {
            guard tap.state == .ended else { return }
            point(at: tap.location(in: self)) { place, surface, desk in
                pointer.tap(.left, at: place, on: surface, of: desk)
            }
        }

        @objc private func tappedWithTwo(_ tap: UITapGestureRecognizer) {
            guard tap.state == .ended else { return }
            point(at: tap.location(in: self)) { place, surface, desk in
                pointer.tap(.right, at: place, on: surface, of: desk)
            }
        }

        @objc private func slid(_ slide: UIPanGestureRecognizer) {
            let at = slide.location(in: self)
            switch slide.state {
            case .began:
                // The system says a slide once the finger moved: where it came down is
                // where it is, less how far it moved.
                let moved = slide.translation(in: self)
                point(at: at) { place, surface, desk in
                    guard let start = try? place.before(dx: moved.x, dy: moved.y) else { return [] }
                    return pointer.slideBegan(from: start, to: place, on: surface, of: desk)
                }
            case .changed:
                point(at: at) { place, surface, desk in
                    pointer.move(to: place, on: surface, of: desk)
                }
            case .ended:
                point(at: at) { place, surface, desk in
                    pointer.button(.left, .up, at: place, on: surface, of: desk)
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

        /// Two fingers on the screen pan: the desktop's content follows them, under the
        /// place the fingers were as the pan began (the system's place for a pan moves
        /// with it).
        @objc private func pannedWithTwo(_ pan: UIPanGestureRecognizer) {
            if pan.state == .began { fingersPanAt = .at(pan.location(in: self)) }
            guard let moved = moved(by: pan), case .at(let began) = fingersPanAt else { return }
            point(at: began) { place, surface, desk in
                pointer.pan(dx: moved.x, dy: moved.y, at: place, on: surface, of: desk)
            }
        }

        /// Two fingers on a trackpad, or a mouse's wheel: the desktop's content follows,
        /// where the mouse's pointer is.
        @objc private func scrolled(_ pan: UIPanGestureRecognizer) {
            guard let moved = moved(by: pan) else { return }
            desktop { surface, desk in
                pointer.scroll(dx: moved.x, dy: moved.y, on: surface, of: desk)
            }
        }
    }
#endif
