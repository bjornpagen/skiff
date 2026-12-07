// A viewer's session, as a state machine: events in, actions out, and nothing else. It does
// no I/O, reads no clock and starts no task: whoever runs it (`Driver`) does what its actions
// say and tells it what came of them.
//
// It is the relay's session (src/relay/session.rs) and the page's (web/src/session.ts and
// web/src/frames.ts) in one, since a native viewer is both ends of the socket the two share.
//
// **The start.** Nothing waits for what it does not need. The lane's stream is asked for as
// the session begins, beside the control stream: it needs nothing of the session. The
// session's capability, the control stream's first message, is written on the lane as soon as
// both are there, and the hello is the host's as soon as it comes, whether the lane is open
// yet or not. What the viewer says goes up the control stream from the first.
//
// **The hand-off.** The decoder is given one update at a time, and the lane is not read while
// it holds one: a viewer that falls behind backs up the lane, which is how the daemon sees it.
// Each lane message taken, an update decoded and its picture handed on, or an Opus packet
// handed to the audio decoder, is told to the daemon by its name (`Up.took`), in the lane's
// order.
//
// **The hello comes first.** The hello crosses the control stream and the first keyframe the
// lane, and either may arrive first: the lane is not read before the hello.
//
// **A lane that ends.** One the daemon confirmed (`Down.attached`) was closed by its
// transport, and is opened again, saying what the viewer holds of the stream: the last update
// handed to the decoder, which was taken before any lane is opened again. One that ends
// unconfirmed is the daemon or the transport refusing it, and ends the session.
//
// A session ends once, for one cause (`End`), and after that nothing is done: an event that
// arrives then, or an answer nothing waits for, changes nothing.

/// What the session's host does: each is done in the order given.
public enum Action: Equatable, Sendable {
    /// Ask for the lane's stream. A stream asked for before is done with.
    case connect
    /// Write the lane's first bytes on the stream that came: the only bytes ever sent on it.
    case attach(LaneOpening)
    /// Read the lane once: what arrives is `Event.lane`, and its end `Event.laneEnded`.
    case read
    /// Write a message on the control stream.
    case send(Up)
    /// Hand the video decoder an update: `Event.decoded` when its picture is out and handed
    /// on, `Event.decoderFailed` if it cannot be.
    case decode(VideoUpdate)
    /// Hand the audio decoder a packet of the desktop's sound.
    case play(OpusPacket)
    /// The session's hello came: its codec, its files, its scale.
    case hello(Hello)
    /// The desktop's cursor changed.
    case cursor(Cursor)
    /// The desktop's clipboard changed: it is the viewer's to take.
    case clipboard(Clipboard)
    /// Whether the desktop's microphone is this viewer's.
    case microphone(on: Bool)
    /// The session is over, for this: its streams are closed, and nothing follows.
    case end(End)
}

/// What the desktop's clipboard holds.
public enum Clipboard: Equatable, Sendable {
    case text(String)
    /// A PNG.
    case image([UInt8])
}

/// What happens to a session.
public enum Event: Equatable, Sendable {
    /// Bytes arrived on the control stream.
    case control([UInt8])
    /// The control stream ended, and how.
    case controlEnded(String)
    /// The lane's stream that was asked for came.
    case laneConnected
    /// The lane's stream that was asked for could not be got, and why.
    case laneRefused(String)
    /// The lane's first bytes could not be written, and why.
    case laneUnattached(String)
    /// Bytes arrived on the lane, for the read asked.
    case lane([UInt8])
    /// The lane ended where a read was asked, and how.
    case laneEnded(String)
    /// The video decoder took the update it was handed: its picture is out and handed on.
    case decoded
    /// The video decoder cannot go on, and why.
    case decoderFailed(String)
    /// The viewer says something to the daemon (input, a clipboard, the microphone).
    case say(Say)
    /// The viewer wants the picture, or does not (nobody can see it).
    case wantsVideo(Bool)
    /// The viewer wants the desktop's sound, or does not.
    case wantsSound(Bool)
    /// The viewer's window is this size now.
    case window(WindowSize)
    /// The viewer closes the session.
    case close
}

/// Why a session ended (`End` in src/relay/session.rs, with what ends a page's session).
public enum End: Error, Equatable, Sendable {
    /// The viewer closed it.
    case closed
    /// The control stream ended, and how.
    case controlEnded(String)
    /// The control stream carried something that is not a control message.
    case control(Malformed)
    /// The control stream carried text that is none of the daemon's messages.
    case text(Said.Fault)
    /// The control stream carried a binary message that is none of the daemon's.
    case binary(Shown.Fault)
    /// The control stream's first message was not the capability, a second one came, or the
    /// lane was confirmed when it was not waiting to be.
    case capability
    /// The lane's stream could not be got.
    case laneUnopened(String)
    /// The lane ended before it was attached: the daemon or the transport refuses it.
    case laneEnded(String)
    /// The lane carried something that is not a frame.
    case lane(Malformed)
    /// The daemon's side said the session ends, and why.
    case told(String)
    /// The screen cannot go on.
    case screen(ScreenFault)

    /// Why a screen cannot go on (`Frames` in web/src/frames.ts).
    public enum ScreenFault: Equatable, Sendable {
        case secondHello
        case deltaBeforeItsKeyframe
        /// The decoder cannot decode the stream, or failed.
        case decoder(String)
    }
}

extension End: CustomStringConvertible {
    public var description: String {
        switch self {
        case .closed: "the viewer closed"
        case .controlEnded(let how): "the control stream ended (\(how))"
        case .control(let error): "the control stream is broken: \(error)"
        case .text(let fault): "the server's voxl sent text that is no message: \(fault)"
        case .binary(let fault): "the server's voxl sent a message that is none: \(fault)"
        case .capability: "the server's voxl did not open the session as expected"
        case .laneUnopened(let why): "the lane: \(why)"
        case .laneEnded(let why): "the lane ended before it was attached: \(why)"
        case .lane(let error): "the lane is broken: \(error)"
        case .told(let why): why
        case .screen(.secondHello): "the screen cannot be shown: a second hello"
        case .screen(.deltaBeforeItsKeyframe):
            "the screen cannot be shown: a delta before its keyframe"
        case .screen(.decoder(let why)): "the screen cannot be shown: \(why)"
        }
    }
}

/// What a viewer wants of the daemon, said as the session begins and when it changes.
public struct Wants: Equatable, Sendable {
    /// The picture: somebody can see it.
    public var video: Bool
    /// The desktop's sound.
    public var sound: Bool

    public init(video: Bool, sound: Bool) {
        self.video = video
        self.sound = sound
    }
}

public struct Session: Sendable {
    private var state: State
    /// What has come of the control stream's messages.
    private var control = Framer()
    private var wants: Wants
    private var window: WindowSize
    private var echo = ClipboardEcho()

    /// Whether the daemon has confirmed an open lane (`Standing` in src/relay/session.rs).
    private enum Standing: Sendable {
        case unconfirmed
        case attached
    }

    /// The lane's stream, open: its first bytes were handed over to be written.
    private struct Open: Sendable {
        /// What has come of its frames.
        var framer = Framer()
        var standing = Standing.unconfirmed
    }

    /// What a session has once its hello came: whether its stream has begun (a keyframe
    /// was handed to the decoder), and the desktop its window asks for.
    private struct Met: Sendable {
        var begun = false
        var size: DesktopSize
    }

    /// The lane before the session's capability came: nothing can be written on it.
    private enum Unkeyed: Sendable {
        /// Its stream is asked for.
        case asking
        /// Its stream came, and waits for the capability.
        case connected
    }

    /// A session's lane once its capability came, with what the hello made, which are one
    /// state (`Lane` in src/relay/session.rs). Each case waits for exactly what is missing.
    private enum Lane: Sendable {
        /// The lane's stream is asked for, and the hello has not come.
        case attaching
        /// The lane is open and the hello has not come: the lane is not read.
        case unmet(Open)
        /// The hello came, and the lane's stream is asked for: for the first time still, or
        /// again after a confirmed lane ended. The decoder holds nothing.
        case opening(Met)
        /// The lane is open and the decoder holds nothing: one read of the lane is asked.
        case free(Open, Met)
        /// The decoder holds the update of this name, and the lane is not read until its
        /// picture is out.
        case held(Open, FrameSequence, Met)
    }

    private enum State: Sendable {
        case unkeyed(Unkeyed)
        /// The capability came. `holds` is what the viewer holds of the stream: nothing
        /// before its first update, then the last update handed to the decoder.
        case keyed(Capability, holds: Holds, Lane)
        case ended
    }

    private init(window: WindowSize, wants: Wants) {
        state = .unkeyed(.asking)
        self.window = window
        self.wants = wants
    }

    /// A session begins: the lane's stream is asked for at once, and the daemon is told
    /// what the viewer wants.
    public static func begin(window: WindowSize, wants: Wants) -> (Session, [Action]) {
        (
            Session(window: window, wants: wants),
            [
                .connect,
                .send(Say.command(.video(Switch(wants.video))).up),
                .send(Say.command(.audio(Switch(wants.sound))).up),
            ]
        )
    }

    /// Whether the session is over.
    public var ended: Bool {
        if case .ended = state { true } else { false }
    }

    /// One step: the session as it is, an event, the session as it is next; what it does
    /// for it is returned. A step that ends the session does what came before its cause
    /// (the messages read before a broken one), then ends.
    public mutating func handle(_ event: Event) -> [Action] {
        if case .ended = state { return [] }
        var actions: [Action] = []
        do throws(End) {
            try step(event, &actions)
        } catch {
            state = .ended
            actions.append(.end(error))
        }
        return actions
    }

    private mutating func step(_ event: Event, _ actions: inout [Action]) throws(End) {
        switch event {
        case .control(let bytes):
            control.push(bytes)
            while let message = try next(of: &control, else: End.control) {
                let down: Down
                do throws(Malformed) { down = try Down(decoding: message) } catch {
                    throw .control(error)
                }
                try said(down, &actions)
            }
        case .controlEnded(let how): throw .controlEnded(how)
        case .laneConnected: try connected(&actions)
        case .laneRefused(let why):
            switch state {
            case .unkeyed(.asking), .keyed(_, _, .attaching), .keyed(_, _, .opening):
                throw .laneUnopened(why)
            case .unkeyed(.connected), .keyed(_, _, .unmet), .keyed(_, _, .free),
                .keyed(_, _, .held), .ended:
                break
            }
        case .laneUnattached(let why):
            switch state {
            case .keyed(_, _, .unmet), .keyed(_, _, .free), .keyed(_, _, .held):
                throw .laneEnded("writing its first bytes: \(why)")
            case .unkeyed, .keyed(_, _, .attaching), .keyed(_, _, .opening), .ended: break
            }
        case .lane(let bytes):
            guard case .keyed(let key, let holds, .free(var open, let met)) = state else { return }
            open.framer.push(bytes)
            try resume(key, holds, open, met, &actions)
        case .laneEnded(let how):
            guard case .keyed(let key, let holds, .free(let open, let met)) = state else { return }
            switch open.standing {
            case .unconfirmed: throw .laneEnded(how)
            case .attached:
                // Its transport closed it: it opens again, saying what the viewer holds.
                state = .keyed(key, holds: holds, .opening(met))
                actions.append(.connect)
            }
        case .decoded:
            guard case .keyed(let key, let holds, .held(let open, let sequence, let met)) = state
            else { return }
            actions.append(.send(.took(sequence)))
            try resume(key, holds, open, met, &actions)
        case .decoderFailed(let why): throw .screen(.decoder(why))
        case .say(let say):
            if case .command(.clipboard(let pasted)) = say { echo.local(pasted.text) }
            actions.append(.send(say.up))
        case .wantsVideo(let on):
            guard wants.video != on else { return }
            wants.video = on
            actions.append(.send(Say.command(.video(Switch(on))).up))
        case .wantsSound(let on):
            guard wants.sound != on else { return }
            wants.sound = on
            actions.append(.send(Say.command(.audio(Switch(on))).up))
        case .window(let window):
            self.window = window
            ask(&actions)
        case .close: throw .closed
        }
    }

    /// The next whole message of a stream, or the stream's fault as the session's end.
    private func next(
        of framer: inout Framer, else end: (Malformed) -> End
    ) throws(End) -> [UInt8]? {
        do throws(Malformed) { return try framer.next() } catch { throw end(error) }
    }

    /// The window asks for its desktop, if the hello came: only a size that is one, and not
    /// the one asked last, is said.
    private mutating func ask(_ actions: inout [Action]) {
        guard case .keyed(let key, let holds, var lane) = state else { return }
        let says: [Command]
        switch lane {
        case .attaching, .unmet: return
        case .opening(var met):
            says = met.size.ask(for: window)
            lane = .opening(met)
        case .free(let open, var met):
            says = met.size.ask(for: window)
            lane = .free(open, met)
        case .held(let open, let sequence, var met):
            says = met.size.ask(for: window)
            lane = .held(open, sequence, met)
        }
        state = .keyed(key, holds: holds, lane)
        actions += says.map { .send(Say.command($0).up) }
    }

    /// The lane's stream came: the capability is written on it as soon as both are there.
    private mutating func connected(_ actions: inout [Action]) throws(End) {
        switch state {
        case .unkeyed(.asking): state = .unkeyed(.connected)
        case .keyed(let key, let holds, .attaching):
            state = .keyed(key, holds: holds, .unmet(Open()))
            actions.append(.attach(LaneOpening(capability: key, holds: holds)))
        case .keyed(let key, let holds, .opening(let met)):
            // The lane is the viewer's to read from its first byte: the hello came.
            actions.append(.attach(LaneOpening(capability: key, holds: holds)))
            try resume(key, holds, Open(), met, &actions)
        case .unkeyed(.connected), .keyed(_, _, .unmet), .keyed(_, _, .free), .keyed(_, _, .held),
            .ended:
            break
        }
    }

    /// A message of the control stream.
    private mutating func said(_ down: Down, _ actions: inout [Action]) throws(End) {
        switch (state, down) {
        case (.ended, _): break
        // The first message is the capability, and only the first.
        case (.unkeyed(.asking), .capability(let key)):
            state = .keyed(key, holds: .nothing, .attaching)
        case (.unkeyed(.connected), .capability(let key)):
            state = .keyed(key, holds: .nothing, .unmet(Open()))
            actions.append(.attach(LaneOpening(capability: key, holds: .nothing)))
        case (.unkeyed, .attached), (.unkeyed, .text), (.unkeyed, .binary),
            (.keyed, .capability):
            throw .capability
        case (.keyed(let key, let holds, let lane), .attached):
            state = .keyed(key, holds: holds, try confirmed(lane))
        case (.keyed, .text(let text)):
            let said: Said
            do throws(Said.Fault) { said = try Said(reading: text) } catch { throw .text(error) }
            switch said {
            case .hello(let hello): try greeted(hello, &actions)
            case .clip(let text):
                if echo.remote(text) { actions.append(.clipboard(.text(text))) }
            case .mic(let on): actions.append(.microphone(on: on))
            case .close(let why): throw .told(why)
            }
        case (.keyed, .binary(let bytes)):
            let shown: Shown
            do throws(Shown.Fault) { shown = try Shown(reading: bytes) } catch {
                throw .binary(error)
            }
            switch shown {
            case .cursor(let cursor): actions.append(.cursor(cursor))
            case .clipImage(let png): actions.append(.clipboard(.image(png)))
            }
        }
    }

    /// The daemon confirmed the lane: one that is open, and not yet confirmed.
    private func confirmed(_ lane: Lane) throws(End) -> Lane {
        func confirm(_ open: Open) throws(End) -> Open {
            switch open.standing {
            case .unconfirmed: return Open(framer: open.framer, standing: .attached)
            case .attached: throw .capability
            }
        }
        switch lane {
        case .attaching, .opening: throw .capability
        case .unmet(let open): return .unmet(try confirm(open))
        case .free(let open, let met): return .free(try confirm(open), met)
        case .held(let open, let sequence, let met):
            return .held(try confirm(open), sequence, met)
        }
    }

    /// The session's hello: the host's, then the window's ask, then the lane's frames, which
    /// were not read before it. A second ends the session.
    private mutating func greeted(_ hello: Hello, _ actions: inout [Action]) throws(End) {
        guard case .keyed(let key, let holds, let lane) = state else { return }
        var met = Met(size: DesktopSize(scale: hello.resize.scale))
        switch lane {
        case .opening, .free, .held: throw .screen(.secondHello)
        case .attaching:
            actions.append(.hello(hello))
            actions += met.size.ask(for: window).map { .send(Say.command($0).up) }
            state = .keyed(key, holds: holds, .opening(met))
        case .unmet(let open):
            actions.append(.hello(hello))
            actions += met.size.ask(for: window).map { .send(Say.command($0).up) }
            try resume(key, holds, open, met, &actions)
        }
    }

    /// The lane is open and the decoder holds nothing: the frames that are in are taken, up
    /// to an update, which the decoder then holds; with none in, the lane is read.
    private mutating func resume(
        _ key: Capability, _ holds: Holds, _ open: Open, _ met: Met, _ actions: inout [Action]
    ) throws(End) {
        var (open, met) = (open, met)
        while let bytes = try next(of: &open.framer, else: End.lane) {
            let frame: Frame
            do throws(Malformed) { frame = try Frame(decoding: bytes) } catch { throw .lane(error) }
            switch frame.message {
            case .audio(let packet):
                // A packet is taken at once: handed on, or dropped unwanted.
                if wants.sound { actions.append(.play(packet)) }
                actions.append(.send(.took(frame.sequence)))
            case .video(let update):
                guard met.begun || update.coding == .key else {
                    throw .screen(.deltaBeforeItsKeyframe)
                }
                met.begun = true
                state = .keyed(key, holds: update.holds, .held(open, frame.sequence, met))
                actions.append(.decode(update))
                return
            }
        }
        state = .keyed(key, holds: holds, .free(open, met))
        actions.append(.read)
    }
}
