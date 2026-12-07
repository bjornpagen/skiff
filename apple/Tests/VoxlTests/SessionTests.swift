// The session's state machine against the relay's own tests of its session
// (`the_page_is_given_one_frame_at_a_time_and_the_daemon_is_told` and
// `a_fault_ends_the_session_for_its_cause` in src/relay/session.rs): the same generated
// sessions and the same faults, with the same outcomes asserted, and what the page does with
// what the relay gives it (web/src/session.ts, web/src/frames.ts) asserted with them, since
// the viewer is both.
//
// Nothing here waits or runs beside anything: a fake daemon and a fake transport are values
// the test steps, and which of the things that could happen next does happen is drawn from
// the test's seed.
import Testing

@testable import Voxl

/// What a fake daemon does once the session has begun, in its order (`Does` in the relay's
/// test).
private enum Does {
    /// Writes a frame on the lane.
    case frame(Frame)
    /// Confirms the lane.
    case attach
    /// Writes the session's hello on the control stream.
    case hello
    /// Sends the viewer a text or a binary message on the control stream: the message, and
    /// what it is.
    case tell(Down, Tell)
    /// Ends the lane, once the viewer was handed every frame written on it.
    case endLane
}

/// What a control message for the viewer is, as the plan made it.
private enum Tell {
    case clip(String)
    case mic(Bool)
    case open(Opened)
    case cursor(Cursor)
    case image([UInt8])
}

/// A control message for the viewer, with what it is.
private func tell(_ rng: inout Xorshift, _ i: Int) -> Does {
    switch rng.below(6) {
    case 4:
        let path = "/home/v/\(rng.pick(["a", "b c", "d"]))/\(i).html"
        let file = try! DesktopFile(path: path, type: "text/html")
        return .tell(.text(#"{"t":"open","file":"\#(path)","type":"text/html"}"#), .open(.file(file)))
    case 0:
        let text = rng.pick(["same", "again", "\(i)"])
        return .tell(.text(#"{"t":"clip","d":"\#(text)"}"#), .clip(text))
    case 1:
        let on = rng.once(in: 2)
        return .tell(.text(#"{"t":"mic","on":\#(on)}"#), .mic(on))
    case 2:
        // A cursor of no size: the type byte, a byte of padding, and twelve of zeroes.
        return .tell(.binary([Bin.cursor.rawValue] + Array(repeating: 0, count: 13)), .cursor(.hidden))
    case 3:
        let (serial, rgba) = (UInt32(truncatingIfNeeded: rng.next()), rng.bytes(8))
        let image = Cursor.Image(width: 2, height: 1, hotX: 1, hotY: 0, serial: serial, rgba: rgba)
        let header: [UInt8] = [Bin.cursor.rawValue, 0, 0, 2, 0, 1, 0, 1, 0, 0]
        return .tell(.binary(header + bigEndian(serial) + rgba), .cursor(.image(image)))
    default:
        let png = rng.bytes(rng.below(30))
        return .tell(.binary([Bin.clipImage.rawValue] + png), .image(png))
    }
}

/// How a fake session starts: what the session has when (`Start` in the relay's test).
private enum Start: CaseIterable {
    /// The lane's stream comes before the capability does.
    case answerFirst
    /// The capability comes before the lane's stream.
    case capabilityFirst
    /// The capability and the hello come, and the lane's stream only once the host has the
    /// hello.
    case helloBeforeTheAnswer
}

func update(_ rng: inout Xorshift, _ coding: Coding, most: Int) -> VideoUpdate {
    try! VideoUpdate(
        coding: coding, version: Version(UInt32(truncatingIfNeeded: rng.next())),
        pipe: PipeTime(tenthsOfAMillisecond: UInt32(truncatingIfNeeded: rng.next() >> 40)),
        picture: rng.bytes(rng.range(1, most)))
}

let helloText =
    #"{"t":"hello","codec":"av01.0.08M.08","audio":true,"files":{"root":"/r","dir":"d"},"resize":{"scale":1.5}}"#
let greeting = Hello(
    codec: "av01.0.08M.08", files: Hello.Files(root: "/r", dir: "d"),
    resize: Hello.Resize(scale: 1.5))

/// A session between a fake daemon and a fake host, all values: what the session did is
/// held to what a session may do as it does it, and kept to be read at the end.
private struct Rig {
    var session: Session
    let key: Capability

    // The transport, as the session's actions left it.
    /// The lane's stream is asked for, and has not come.
    var asked = false
    /// The stream came, and nothing was written on it.
    var connected = false
    /// The lane is attached: its first bytes were written.
    var attached = false
    /// A read of the lane is asked.
    var reading = false
    /// The update the decoder holds.
    var decoding: VideoUpdate?
    var greeted = false
    var ended: End?

    // What the daemon wrote and the session has not been given.
    var controlOut: [UInt8] = []
    /// The control messages among it that are for the viewer, each with how many of
    /// `controlOut`'s bytes end it.
    var controlPending: [(end: Int, tell: Tell?, hello: Bool)] = []
    var laneOut: [UInt8] = []
    /// The daemon's end of the lane is closed.
    var laneClosed = false

    // What the session did.
    var openings: [LaneOpening] = []
    var decoded: [VideoUpdate] = []
    /// The updates the decoder was begun with.
    var begun: [VideoUpdate] = []
    /// Whether the lane's first bytes said the viewer holds nothing: the stream starts.
    var starts = false
    /// The lanes closed with their read out, to start the stream over.
    var drops = 0
    var played: [OpusPacket] = []
    var tooks: [FrameSequence] = []
    /// What went up the control stream, the tooks apart.
    var said: [Up] = []
    var told: [Action] = []
    var reads = 0

    // What the viewer wants, as the test said it: what the session is held to.
    var wants: Wants
    var window: WindowSize
    var size: DesktopSize?
    var echo = ClipboardEcho()
    var expectedSaid: [Up] = []
    var expectedTold: [Action] = []

    init(_ rng: inout Xorshift) {
        key = try! Capability(bytes: rng.bytes(Capability.length))
        wants = Wants(video: rng.once(in: 2), sound: rng.once(in: 2))
        window = WindowSize(width: Double(rng.below(3000)), height: Double(rng.below(2000)))
        let begun: [Action]
        (session, begun) = Session.begin(window: window, wants: wants)
        // The lane's stream is asked for at once, before anything has come from the daemon,
        // and the daemon is told what the viewer wants.
        #expect(begun.first == .connect)
        expectedSaid = [
            .text("v,\(wants.video ? 1 : 0)"), .text("au,\(wants.sound ? 1 : 0)"),
        ]
        apply(begun)
    }

    /// One event: the session's step, and what it did held to what it may do.
    @discardableResult
    mutating func handle(_ event: Event) -> [Action] {
        let actions = session.handle(event)
        apply(actions)
        return actions
    }

    mutating func apply(_ actions: [Action]) {
        /// The host was handed the hello earlier in this step.
        var heard = false
        for action in actions {
            guard ended == nil else {
                Issue.record("\(action) after the session ended")
                return
            }
            switch action {
            case .connect:
                #expect(!asked && !connected, "a lane asked for beside another")
                (asked, attached, reading) = (true, false, false)
                // A lane asked for again: the one before it ended, with nothing unread.
                (laneOut, laneClosed) = ([], false)
            case .attach(let opening):
                #expect(connected && !attached, "first bytes with no stream to write them on")
                // The lane's first bytes are the session's capability, on every lane.
                #expect(opening.capability == key)
                (connected, attached) = (false, true)
                starts = opening.holds == .nothing
                openings.append(opening)
            case .read:
                #expect(attached, "a read of no lane")
                #expect(greeted, "the lane read before the hello")
                #expect(decoding == nil, "the lane read while the decoder holds an update")
                #expect(!reading, "a second read beside the first")
                reading = true
                reads += 1
            case .drop:
                #expect(attached && reading, "a lane closed that has no read out")
                #expect(decoding == nil, "a lane closed while the decoder holds its update")
                drops += 1
            case .send(.took(let sequence)):
                #expect(decoding == nil, "a frame taken while the decoder holds an update")
                tooks.append(sequence)
            case .send(let up):
                // What a hello makes the session say is said before the host is handed
                // the hello: the desktop's size waits for no host.
                #expect(!heard, "\(up) said only after the host was handed the hello")
                said.append(up)
            case .begin(let codec, let update):
                #expect(greeted, "an update before the hello")
                #expect(codec == greeting.codec)
                // The decoder is begun with the first update of a lane that said its
                // viewer holds nothing, a keyframe, and with no other.
                #expect(starts, "the decoder begun again in a stream that goes on")
                #expect(update.coding == .key, "the decoder begun with a delta")
                starts = false
                #expect(decoding == nil, "an update while the decoder holds one")
                decoding = update
                decoded.append(update)
                begun.append(update)
            case .decode(let update):
                #expect(!starts, "an update before the decoder was begun")
                #expect(decoding == nil, "an update while the decoder holds one")
                decoding = update
                decoded.append(update)
            case .play(let packet):
                #expect(greeted, "a packet before the hello")
                #expect(wants.sound, "a packet played unwanted")
                played.append(packet)
            case .hello:
                #expect(!greeted)
                greeted = true
                heard = true
                told.append(action)
            case .cursor, .clipboard, .microphone, .open: told.append(action)
            case .end(let cause): ended = cause
            }
        }
    }

    /// The viewer says something, as a host does: input, what it wants, its window.
    mutating func viewerSays(_ rng: inout Xorshift) {
        switch rng.below(6) {
        case 0:
            let say = Say.command(.key(Keysym(UInt32(rng.below(1000))), .down))
            expectedSaid.append(say.up)
            handle(.say(say))
        case 1:
            let say = Say.micOpus(try! Payload(rng.bytes(rng.range(1, 20))))
            expectedSaid.append(say.up)
            handle(.say(say))
        case 2:
            let text = rng.pick(["same", "again", "more"])
            let say = Say.command(.clipboard(try! ClipboardText(text)))
            echo.local(text)
            expectedSaid.append(say.up)
            handle(.say(say))
        case 3:
            let on = rng.once(in: 2)
            if on != wants.video { expectedSaid.append(.text("v,\(on ? 1 : 0)")) }
            wants.video = on
            handle(.wantsVideo(on))
        case 4:
            let on = rng.once(in: 2)
            if on != wants.sound { expectedSaid.append(.text("au,\(on ? 1 : 0)")) }
            wants.sound = on
            handle(.wantsSound(on))
        default:
            window = WindowSize(width: Double(rng.below(3000)), height: Double(rng.below(2000)))
            expectedSaid += (size?.ask(for: window) ?? []).map { Say.command($0).up }
            handle(.window(window))
        }
    }

    /// The daemon writes a message on the control stream.
    mutating func write(_ down: Down, _ tell: Tell? = nil, hello: Bool = false) {
        controlOut += down.framed
        controlPending.append((controlOut.count, tell, hello))
    }

    /// The control stream brings some of what the daemon wrote on it, or all of it. What
    /// the messages it ends are to the viewer is what the session is held to: the hello,
    /// then the window's ask for its desktop; a clipboard's text unless it is the text taken
    /// or pasted last; every other as it is.
    @discardableResult
    mutating func deliverControl(_ rng: inout Xorshift, all: Bool = false) -> [Action] {
        let count = all ? controlOut.count : min(controlOut.count, rng.range(1, 200))
        let bytes = Array(controlOut.prefix(count))
        controlOut.removeFirst(count)
        for (end, tell, hello) in controlPending where end <= count {
            if hello {
                var size = DesktopSize(scale: greeting.resize.scale)
                expectedSaid += size.ask(for: window).map { Say.command($0).up }
                self.size = size
                expectedTold.append(.hello(greeting))
            }
            switch tell {
            case .clip(let text)?:
                if echo.remote(text) { expectedTold.append(.clipboard(.text(text))) }
            case .mic(let on)?: expectedTold.append(.microphone(on: on))
            case .open(let opened)?: expectedTold.append(.open(opened))
            case .cursor(let cursor)?: expectedTold.append(.cursor(cursor))
            case .image(let png)?: expectedTold.append(.clipboard(.image(png)))
            case nil: break
            }
        }
        controlPending = controlPending.filter { $0.end > count }.map { ($0.end - count, $0.tell, $0.hello) }
        return handle(.control(bytes))
    }

    /// The lane's read comes back with some of what the daemon wrote on it.
    mutating func deliverLane(_ rng: inout Xorshift, all: Bool = false) {
        let count = all ? laneOut.count : min(laneOut.count, rng.range(1, 4096))
        let bytes = Array(laneOut.prefix(count))
        laneOut.removeFirst(count)
        reading = false
        handle(.lane(bytes))
    }

    /// The lane's stream comes.
    @discardableResult
    mutating func answer() -> [Action] {
        (asked, connected) = (false, true)
        return handle(.laneConnected)
    }

    /// A session that goes well: the lane's stream and the capability come, then the
    /// hello, the lane is confirmed (or not), and `frames` updates are each handed to the
    /// decoder and taken. It ends with the lane being read.
    mutating func goWell(_ rng: inout Xorshift, confirmed: Bool, frames: Int) {
        answer()
        write(.capability(key))
        write(.text(helloText), hello: true)
        if confirmed { write(.attached) }
        deliverControl(&rng, all: true)
        for i in 0..<frames {
            let frame = Frame(
                sequence: FrameSequence(UInt32(i)),
                message: .video(update(&rng, i == 0 ? .key : .delta, most: 2000)))
            laneOut += frame.framed
            while reading, !laneOut.isEmpty { deliverLane(&rng) }
            #expect(decoding != nil, "frame \(i) did not come")
            decoding = nil
            handle(.decoded)
        }
        #expect(ended == nil && reading, "it ended early")
    }

    /// An answer nothing waits for changes nothing: no action, and (by everything asserted
    /// after it) no state.
    mutating func unawaited(_ rng: inout Xorshift) {
        var answers: [Event] = []
        if !asked { answers += [.laneConnected, .laneRefused("unasked")] }
        if !reading { answers += [.lane(rng.bytes(rng.below(9))), .laneEnded("unread")] }
        if decoding == nil { answers.append(.decoded) }
        if !attached { answers.append(.laneUnattached("unattached")) }
        guard !answers.isEmpty else { return }
        let answer = rng.pick(answers)
        #expect(session.handle(answer) == [], "\(answer), which nothing waits for")
    }
}

@Suite struct SessionProperties {
    /// Everything the host is handed and the daemon is told, over generated sessions (the
    /// relay's test of the same name's sessions). The lane's stream comes before the
    /// capability or after it, or only after the host has the hello. The daemon writes
    /// updates of generated sizes and Opus packets on the lane, each named the next of a
    /// sequence that starts anywhere and wraps, confirms each lane before its frames or
    /// among them, writes the hello on the control stream before the lane's first frames or
    /// after some of them, sends texts and binary messages, and ends the lane at drawn
    /// places, after which the session asks for it again. The decoder takes each update
    /// when the test lets it, and the viewer says other things all along. What happens next,
    /// of all that could, is drawn. In every session:
    /// - the lane's stream is asked for at once; its first bytes are the session's
    ///   capability, on every lane, once for each asking; and the hello reaches the host
    ///   though the lane's stream has not come;
    /// - nothing of the lane is handed on, and the lane is not read, before the hello,
    ///   whichever stream brought its own first;
    /// - the decoder is handed one update at a time, and the lane is not read while it
    ///   holds one;
    /// - every frame is handed on whole, in the lane's order, each once: an update to the
    ///   decoder, a packet to the audio decoder when the sound is wanted; and every control
    ///   message as what it is, in the control stream's order;
    /// - the daemon is told what the viewer said, in order, and, once for each frame and in
    ///   the lane's order, that frame's name: an update's only after its picture is out;
    /// - a confirmed lane that ends is asked for again, and loses nothing it carried whole;
    ///   a frame its end cut is the old lane's, and the next lane begins at a frame;
    ///   a session's first lane says its viewer holds nothing, and each lane opened again
    ///   says the last update handed to the decoder before it, on any lane;
    /// - an answer nothing waits for changes nothing;
    /// - the session goes on until the viewer closes it, ends for that, and does nothing
    ///   after.
    @Test func theDecoderIsHandedOneUpdateAtATimeAndTheDaemonIsTold() throws {
        var rng = Xorshift(0x3c6e_f372_fe94_f82b)
        var (reopened, heldThrough, laneFirst, toldInHand, tooks) = (0, 0, 0, 0, 0)
        var (unread, readsHeldBack, unwantedPackets, cut) = (0, 0, 0, 0)
        // Where each lane's confirmation is met: before the hello, with the decoder free,
        // with the decoder holding an update.
        var confirmedWhile = [0, 0, 0]
        for run in 0..<300 {
            let start = Start.allCases[run % 3]
            var sequence = FrameSequence(UInt32(truncatingIfNeeded: rng.next() >> UInt64(rng.below(64))))
            var plan: [Does] = []
            var (attachedSaid, framesOnLane, begun) = (false, 0, false)
            let steps = rng.range(4, 50)
            let helloAt: Int? = start == .helloBeforeTheAnswer ? nil : rng.below(min(steps, 5))
            var met = helloAt == nil
            for i in 0..<steps {
                if helloAt == i {
                    if framesOnLane > 0 { laneFirst += 1 }
                    plan.append(.hello)
                    met = true
                }
                if !attachedSaid && (framesOnLane > 0 || rng.once(in: 2)) {
                    plan.append(.attach)
                    attachedSaid = true
                }
                if rng.once(in: 5) { plan.append(tell(&rng, i)) }
                sequence = sequence.next
                if rng.once(in: 3) {
                    plan.append(.frame(Frame(sequence: sequence, message: .audio(OpusPacket(rng.bytes(rng.range(1, 300)))))))
                } else {
                    // A session's first update is a keyframe; a lane opened again goes on
                    // with deltas or begins with a keyframe, as the daemon decides.
                    let coding: Coding = !begun || (framesOnLane == 0 && rng.once(in: 2)) ? .key : .delta
                    begun = true
                    let most = rng.once(in: 4) ? 20_000 : 3_000
                    plan.append(.frame(Frame(sequence: sequence, message: .video(update(&rng, coding, most: most)))))
                }
                framesOnLane += 1
                // A lane ends only once the viewer has all it carried, so only after the hello.
                if attachedSaid && met && rng.once(in: 8) {
                    plan.append(.endLane)
                    (attachedSaid, framesOnLane) = (false, 0)
                    reopened += 1
                }
            }
            // For each place in the plan, how many lanes ended and how many control
            // messages were said before it.
            var before: [(ended: Int, said: Int)] = []
            var seen = (ended: 0, said: 0)
            for does in plan {
                before.append(seen)
                switch does {
                case .frame: break
                case .endLane: seen.ended += 1
                case .attach, .hello, .tell: seen.said += 1
                }
            }
            let frames: [Frame] = plan.compactMap { if case .frame(let frame) = $0 { frame } else { nil } }

            var rig = Rig(&rng)
            // What the viewer says goes up from the session's start, before any capability.
            for _ in 0..<rng.below(3) { rig.viewerSays(&rng) }
            rig.write(.capability(rig.key))
            switch start {
            case .answerFirst:
                rig.answer()
                #expect(rig.openings.isEmpty, "first bytes before the capability")
                rig.deliverControl(&rng, all: true)
            case .capabilityFirst:
                rig.deliverControl(&rng, all: true)
                #expect(rig.openings.isEmpty)
                rig.answer()
            case .helloBeforeTheAnswer:
                rig.write(.text(helloText), hello: true)
                rig.deliverControl(&rng, all: true)
                // The hello reaches the host though the lane's stream has not come.
                #expect(rig.greeted && rig.openings.isEmpty, "run \(run)")
                rig.answer()
            }
            // A session's first lane says its viewer holds nothing.
            #expect(rig.openings.map(\.holds) == [.nothing], "run \(run)")

            // The fake daemon: where its lane and its control stream each are in the plan.
            // What ties them is what a daemon's own order ties: a lane ends only after what
            // the control stream said before it, and the control stream speaks of a lane
            // only once it is attached.
            var (onLane, onControl, lanesEnded, controlSaid, written) = (0, 0, 0, 0, 0)
            // The daemon's end of the lane is closed, until the lane is attached again.
            var closed = false
            // The last update written, on any lane.
            var shown = Holds.nothing
            while rig.ended == nil {
                while onLane < plan.count, !isLanes(plan[onLane]) { onLane += 1 }
                while onControl < plan.count, isLanes(plan[onControl]) { onControl += 1 }

                var moves: [Move] = []
                if onLane < plan.count, !closed {
                    switch plan[onLane] {
                    case .frame(let frame): moves.append(.write(frame))
                    case .endLane:
                        // Once the control stream said what the plan has before it and the
                        // session has it, and the viewer was handed all the lane carried.
                        if controlSaid >= before[onLane].said, rig.controlOut.isEmpty, rig.laneOut.isEmpty,
                            rig.tooks.count + (rig.decoding == nil ? 0 : 1) == written
                        {
                            moves.append(.endLane)
                        }
                    case .attach, .hello, .tell: break
                    }
                }
                if onControl < plan.count, lanesEnded >= before[onControl].ended { moves.append(.say) }
                if !rig.controlOut.isEmpty { moves.append(.deliverControl) }
                if rig.reading, !rig.laneOut.isEmpty { moves.append(.deliverLane) }
                // What the control stream has is taken before the lane's end is (the
                // relay's biased wait, which is the driver's here).
                if rig.reading, rig.laneOut.isEmpty, rig.laneClosed, rig.controlOut.isEmpty {
                    moves.append(.laneEnds)
                }
                if rig.asked { moves.append(.answer) }
                if rig.decoding != nil { moves.append(.decoded) }
                guard !moves.isEmpty else { break }
                // The lane is not read before the hello, whatever it brought.
                if !rig.greeted, !rig.laneOut.isEmpty { unread += 1 }
                if rng.once(in: 6) { rig.viewerSays(&rng) }
                if rng.once(in: 6) { rig.unawaited(&rng) }
                switch rng.pick(moves) {
                case .write(let frame):
                    rig.laneOut += frame.framed
                    written += 1
                    if case .video(let update) = frame.message { shown = update.holds }
                    onLane += 1
                case .endLane:
                    // A lane's end may cut a frame: what came of it is the old lane's, and
                    // the lane opened in its place begins at a frame.
                    if rng.once(in: 2) {
                        let whole = Frame(sequence: sequence, message: .audio(OpusPacket(rng.bytes(40)))).framed
                        rig.laneOut += whole.prefix(rng.range(1, whole.count))
                        cut += 1
                    }
                    (closed, rig.laneClosed) = (true, true)
                case .say:
                    switch plan[onControl] {
                    case .attach:
                        confirmedWhile[!rig.greeted ? 0 : rig.decoding == nil ? 1 : 2] += 1
                        rig.write(.attached)
                    case .hello: rig.write(.text(helloText), hello: true)
                    case .tell(let down, let tell): rig.write(down, tell)
                    case .frame, .endLane: Issue.record("the lane's, not the control stream's")
                    }
                    controlSaid += 1
                    onControl += 1
                case .deliverControl:
                    let (held, told) = (rig.decoding != nil, rig.told.count)
                    rig.deliverControl(&rng)
                    // While the decoder holds an update, the control stream's still come.
                    if held && rig.told.count > told { toldInHand += 1 }
                case .deliverLane: rig.deliverLane(&rng)
                case .laneEnds:
                    rig.reading = false
                    rig.handle(.laneEnded("its other end closed it"))
                    #expect(rig.asked, "run \(run): a confirmed lane that ended was not asked for again")
                case .answer:
                    rig.answer()
                    // Each lane opened again says the last update written before it, which
                    // the decoder was handed.
                    #expect(rig.openings.last?.holds == shown, "run \(run): what a lane opened again says")
                    heldThrough += shown == .nothing ? 0 : 1
                    lanesEnded += 1
                    closed = false
                    onLane += 1
                case .decoded:
                    // While the decoder holds an update the lane is not read, whatever it
                    // has to carry.
                    if !rig.laneOut.isEmpty { readsHeldBack += 1 }
                    rig.decoding = nil
                    rig.handle(.decoded)
                    tooks += 1
                }
            }
            #expect(rig.ended == nil, "run \(run): it ended for \(String(describing: rig.ended))")
            #expect(onLane == plan.count && onControl == plan.count, "run \(run): the plan stopped")
            #expect(rig.openings.count == lanesEnded + 1, "run \(run)")

            // Every frame was handed on whole, in the lane's order, each once: the updates
            // to the decoder, and the daemon told each frame's name.
            let updates: [VideoUpdate] = frames.compactMap {
                if case .video(let update) = $0.message { update } else { nil }
            }
            #expect(rig.decoded == updates, "run \(run)")
            #expect(rig.tooks == frames.map(\.sequence), "run \(run)")
            // The packets played are among the lane's, in its order: those that came while
            // the sound was wanted.
            let packets: [OpusPacket] = frames.compactMap {
                if case .audio(let packet) = $0.message { packet } else { nil }
            }
            #expect(rig.played.isSubsequence(of: packets), "run \(run)")
            unwantedPackets += packets.count - rig.played.count
            // Every control message came as what it is, in the control stream's order.
            #expect(rig.told == rig.expectedTold, "run \(run)")

            // The session goes on until the viewer closes it, and then ends for that.
            #expect(rig.handle(.close) == [.end(.closed)], "run \(run)")
            #expect(rig.said == rig.expectedSaid, "run \(run): what the daemon was told the viewer said")
            let after: [Event] = [
                .control([1, 2, 3]), .laneConnected, .decoded, .close, .say(.command(.releaseAll)),
                .window(WindowSize(width: 1, height: 1)),
            ]
            for event in after {
                #expect(rig.session.handle(event) == [], "run \(run): \(event) after the end")
            }
        }
        #expect(reopened > 100 && heldThrough > 50 && laneFirst > 20 && toldInHand > 50 && tooks > 2000, "\(reopened) \(heldThrough) \(laneFirst) \(toldInHand) \(tooks)")
        #expect(unread > 50 && readsHeldBack > 500 && unwantedPackets > 100 && cut > 50, "\(unread) \(readsHeldBack) \(unwantedPackets) \(cut)")
        #expect(confirmedWhile.allSatisfy { $0 > 20 }, "the standing and the turn: \(confirmedWhile)")
    }

    /// What a stream is when it starts over.
    private enum Over: CaseIterable {
        /// The viewer no longer trusts what it holds.
        case viewer
        /// The decoder lost what it held, at the update it holds.
        case decoder
    }

    /// A stream that starts over comes again from a keyframe on a lane that says its
    /// viewer holds nothing, which is the wire's only way to ask for one: over generated
    /// sessions that go well for a drawn number of updates, with the daemon's confirmation
    /// of the lane come or still to come, the decoder free or holding an update, and then
    /// the viewer's word that it no longer trusts what it holds, or the decoder's that it
    /// lost the stream.
    /// - A viewer that holds nothing has nothing to start over, and nothing is done.
    /// - The lane is closed and asked for again only once the daemon confirmed it, and
    ///   only when nothing waits on it: with its read out it is closed first, and asked
    ///   for when that read is over, whatever it brought; with the decoder holding an
    ///   update, when that update's picture is out (which the daemon is told) or lost
    ///   (which it is not).
    /// - The lane that comes says the viewer holds nothing; the decoder is begun again
    ///   with its first update, and what the lane before carried and was not handed over
    ///   never is.
    /// - A decoder that loses the stream on a lane the daemon has not confirmed ends the
    ///   session: its confirmation could not be told from the next lane's.
    @Test func aStreamThatStartsOverComesAgainFromAKeyframe() {
        var rng = Xorshift(0xA54F_F53A_5F1D_36F1)
        var (nothingHeld, closedReading, afterItsPicture, lost, awaited, refused) = (0, 0, 0, 0, 0, 0)
        for run in 0..<600 {
            var rig = Rig(&rng)
            var confirmed = rng.once(in: 2)
            let frames = rng.below(4)
            rig.goWell(&rng, confirmed: confirmed, frames: frames)
            var sequence = FrameSequence(UInt32(frames))
            func frame(_ rng: inout Xorshift, _ coding: Coding) -> Frame {
                defer { sequence = sequence.next }
                return Frame(sequence: sequence, message: .video(update(&rng, coding, most: 400)))
            }

            // The decoder is free, the lane being read; or it holds one more update.
            let holding = rng.once(in: 2)
            if holding {
                rig.laneOut += frame(&rng, frames == 0 ? .key : .delta).framed
                rig.deliverLane(&rng, all: true)
                #expect(rig.decoding != nil, "run \(run)")
            }
            let handed = rig.decoded.count
            let cause = holding ? rng.pick(Over.allCases) : .viewer
            let (tooks, lanes) = (rig.tooks.count, rig.openings.count)

            // The cause comes. Until the lane may be asked for again, nothing is.
            switch cause {
            case .viewer: #expect(rig.handle(.startOver) == (holding || frames == 0 || !confirmed ? [] : [.drop]), "run \(run)")
            case .decoder:
                rig.decoding = nil
                let did = rig.handle(.decoderLost)
                guard confirmed else {
                    #expect(did.count == 1, "run \(run)")
                    guard case .screen(.decoder)? = rig.ended else {
                        Issue.record("run \(run): it ended for \(String(describing: rig.ended))")
                        continue
                    }
                    refused += 1
                    continue
                }
                #expect(did == [.connect], "run \(run)")
                lost += 1
            }
            if !holding, frames == 0 {
                // It holds nothing: its lane goes on, and its first update begins it.
                nothingHeld += 1
                rig.laneOut += frame(&rng, .key).framed
                rig.deliverLane(&rng, all: true)
                #expect(rig.begun.count == 1 && rig.openings.count == lanes, "run \(run)")
                continue
            }
            if rng.once(in: 2) { rig.unawaited(&rng) }
            if holding, cause == .viewer {
                // The update it holds is decoded first, and the daemon told.
                rig.decoding = nil
                let did = rig.handle(.decoded)
                #expect(rig.tooks.count == tooks + 1, "run \(run)")
                #expect(did.contains(.connect) == confirmed, "run \(run)")
                if confirmed { afterItsPicture += 1 }
            }
            if !confirmed {
                // The lane goes on until the daemon confirms it: then it is closed.
                awaited += 1
                #expect(!rig.asked && rig.reading && rig.drops == 0, "run \(run)")
                rig.write(.attached)
                #expect(rig.deliverControl(&rng, all: true) == [.drop], "run \(run)")
                confirmed = true
            }
            if rig.drops == 1 {
                // Its read is over, with bytes of the old stream or with its end: only
                // then is the lane asked for again.
                closedReading += 1
                #expect(!rig.asked, "run \(run)")
                if rng.once(in: 2) { rig.unawaited(&rng) }
                rig.reading = false
                let old = frame(&rng, .delta).framed
                let over: Event = rng.once(in: 2) ? .lane(Array(old.prefix(rng.range(1, old.count + 1)))) : .laneEnded("closed")
                #expect(rig.handle(over) == [.connect], "run \(run)")
            }
            #expect(rig.asked && rig.drops <= 1, "run \(run)")
            #expect(rig.tooks.count == tooks + (holding && cause == .viewer ? 1 : 0), "run \(run)")

            // The lane that comes says the viewer holds nothing, and the decoder is begun
            // again with its keyframe; the stream then goes on.
            rig.answer()
            #expect(rig.openings.count == lanes + 1 && rig.openings.last?.holds == .nothing, "run \(run)")
            rig.write(.attached)
            rig.deliverControl(&rng, all: true)
            let (keyframe, delta) = (frame(&rng, .key), frame(&rng, .delta))
            rig.laneOut += keyframe.framed + delta.framed
            while rig.reading, !rig.laneOut.isEmpty { rig.deliverLane(&rng) }
            #expect(rig.decoded.count == handed + 1 && rig.begun.last == rig.decoded.last, "run \(run)")
            rig.decoding = nil
            rig.handle(.decoded)
            while rig.reading, !rig.laneOut.isEmpty { rig.deliverLane(&rng) }
            #expect(rig.decoded.count == handed + 2 && rig.begun.count == (frames > 0 || holding ? 2 : 1), "run \(run)")
            #expect(rig.tooks.last == keyframe.sequence, "run \(run)")
            #expect(rig.ended == nil, "run \(run): it ended for \(String(describing: rig.ended))")
        }
        #expect(
            nothingHeld > 20 && closedReading > 100 && afterItsPicture > 20 && lost > 20 && awaited > 50 && refused > 20,
            "\(nothingHeld) \(closedReading) \(afterItsPicture) \(lost) \(awaited) \(refused)")
    }

    /// What ends a session, each for its cause (the relay's test of the same name's
    /// faults, and what ends a page's session): over generated sessions that go well for a
    /// drawn number of frames and then meet one fault. The lane's stream refused, at the
    /// start and when a lane is opened again; a first message that is not the capability,
    /// or a second capability; a lane that ends before the daemon confirmed it, or whose
    /// first bytes cannot be written; a confirmation of a lane already confirmed, or of
    /// one not open yet; a frame shorter than its name, a frame of no track, an update
    /// shorter than its header, one with no picture after it, one whose flags set a bit no
    /// reader knows, a control message of no tag, and a length over the longest on either
    /// stream, which are malformed; text that is none of the daemon's messages, by the
    /// relay's rule or the page's, and a binary message that is none; a second hello, a
    /// delta before any keyframe, and a decoder that cannot go on; the daemon's word that
    /// the session ends; the control stream's end, before the capability and after it; and
    /// the viewer's closing. What a stream brought whole before its fault is done first;
    /// the session ends once, and does nothing after.
    @Test func aFaultEndsTheSessionForItsCause() throws {
        enum Fault: CaseIterable {
            case laneRefused, notTheCapability, endedUnopened, confirmedUnopened, refused, unattached
            case confirmedTwice, secondCapability, unnamed, noTrack, shortUpdate, noPicture, otherFlags
            case noTag, longMessage, longFrame, notAMessage, notThePages, notABinary, controlEnded
            case closed, secondHello, deltaFirst, decoderFailed, told, refusedAgain
        }
        var rng = Xorshift(0x1F83_D9AB_FB41_BD6B)
        for run in 0..<(Fault.allCases.count * 20) {
            let fault = Fault.allCases[run % Fault.allCases.count]
            var rig = Rig(&rng)
            let flags = UInt8(2 << rng.below(7) | rng.below(2))
            let named = FrameSequence(9)
            let header: [UInt8] = [Coding.delta.rawValue, 0, 0, 0, 9, 0, 0, 0, 0]
            /// A frame of the lane with its length before it, whatever it carries.
            func lane(_ track: Track, _ bytes: [UInt8]) -> [UInt8] {
                framed(bigEndian(named.value) + [track.rawValue] + bytes)
            }
            let (ended, cause): ([Action], End)
            switch fault {
            // Before the session's capability: nothing else has happened.
            case .laneRefused:
                (ended, cause) = (rig.handle(.laneRefused("no way there")), .laneUnopened("no way there"))
            case .notTheCapability:
                let first: Down = rng.pick([
                    .attached, .text(helloText), .text(#"{"t":"clip","d":"x"}"#), .binary([3, 1]),
                ])
                (ended, cause) = (rig.handle(.control(first.framed)), .capability)
            case .endedUnopened:
                (ended, cause) = (rig.handle(.controlEnded("before the capability")), .controlEnded("before the capability"))
            case .confirmedUnopened:
                // The capability came and the lane's stream has not: nothing waits to be
                // confirmed.
                let hello = rng.once(in: 2) ? Down.text(helloText).framed : []
                if !hello.isEmpty { rig.expectedTold.append(.hello(greeting)) }
                (ended, cause) = (rig.handle(.control(Down.capability(rig.key).framed + hello + Down.attached.framed)), .capability)
            case .unattached:
                rig.answer()
                rig.handle(.control(Down.capability(rig.key).framed))
                (ended, cause) = (rig.handle(.laneUnattached("broken pipe")), .laneEnded("writing its first bytes: broken pipe"))
            case .deltaFirst:
                // The session's first update is a delta, with packets before it or none.
                rig.goWell(&rng, confirmed: rng.once(in: 2), frames: 0)
                let packet = OpusPacket(rng.bytes(rng.range(1, 30)))
                let before = rng.once(in: 2) ? Frame(sequence: FrameSequence(8), message: .audio(packet)).framed : []
                rig.laneOut = before + lane(.video, header + [7])
                (ended, cause) = (rig.deliverAll(&rng), .screen(.deltaBeforeItsKeyframe))
                #expect(ended.count == (before.isEmpty ? 1 : rig.wants.sound ? 3 : 2), "run \(run): \(ended)")
            case .refused, .confirmedTwice, .secondCapability, .unnamed, .noTrack, .shortUpdate, .noPicture,
                .otherFlags, .noTag, .longMessage, .longFrame, .notAMessage, .notThePages, .notABinary,
                .controlEnded, .closed, .secondHello, .decoderFailed, .told, .refusedAgain:
                rig.goWell(&rng, confirmed: fault != .refused, frames: rng.below(4))
                // What the control stream brings whole before its fault is done first.
                let told = Does.cursorHidden
                func control(_ broken: [UInt8]) -> [Action] {
                    rig.write(told.down, told.tell)
                    rig.controlOut += broken
                    return rig.deliverControl(&rng, all: true)
                }
                // And what the lane brings whole before its own: a packet, taken.
                let packet = Frame(sequence: FrameSequence(8), message: .audio(OpusPacket(rng.bytes(rng.range(1, 30)))))
                func onLane(_ broken: [UInt8]) -> [Action] {
                    rig.laneOut = packet.framed + broken
                    let ended = rig.deliverAll(&rng)
                    #expect(Array(ended.dropLast()) == (rig.wants.sound ? [.play(OpusPacket(Array(packet.encoded.dropFirst(5))))] : []) + [.send(.took(packet.sequence))], "run \(run): \(ended)")
                    return ended
                }
                switch fault {
                case .laneRefused, .notTheCapability, .endedUnopened, .confirmedUnopened, .unattached, .deltaFirst:
                    fatalError("met before the session goes well")
                case .refused:
                    rig.reading = false
                    (ended, cause) = (rig.handle(.laneEnded("its other end closed it")), .laneEnded("its other end closed it"))
                case .confirmedTwice: (ended, cause) = (control(Down.attached.framed), .capability)
                case .secondCapability: (ended, cause) = (control(Down.capability(rig.key).framed), .capability)
                case .unnamed:
                    (ended, cause) = (onLane(framed(Array(repeating: 0, count: rng.below(Wire.prefix)))), .lane(.truncated))
                case .noTrack:
                    (ended, cause) = (onLane(framed(bigEndian(named.value) + [9, 0, 0])), .lane(.track(9)))
                case .shortUpdate:
                    (ended, cause) = (onLane(lane(.video, Array(header.prefix(rng.below(VideoUpdate.headerLength))))), .lane(.truncated))
                case .noPicture: (ended, cause) = (onLane(lane(.video, header)), .lane(.noPicture))
                case .otherFlags:
                    (ended, cause) = (onLane(lane(.video, [flags] + header.dropFirst() + [7, 7, 7])), .lane(.flags(flags)))
                case .noTag: (ended, cause) = (control(framed([99, 1])), .control(.tag(99)))
                case .longMessage:
                    let length = Wire.maxMessage + rng.range(1, 1000)
                    (ended, cause) = (control(bigEndian(UInt32(length))), .control(.long(length)))
                case .longFrame:
                    let length = Wire.maxMessage + rng.range(1, 1000)
                    (ended, cause) = (onLane(bigEndian(UInt32(length))), .lane(.long(length)))
                case .notAMessage:
                    // What the relay refuses: no JSON, no kind, a hello with no files.
                    let (text, fault): (String, Said.Fault) = rng.pick([
                        ("not JSON", .notAMessage), (#"{"d":"no kind"}"#, .notAMessage),
                        (#"{"t":"hello","codec":"no files"}"#, .helloWithoutItsFiles),
                    ])
                    (ended, cause) = (control(Down.text(text).framed), .text(fault))
                case .notThePages:
                    // What the relay passes on and the page refuses.
                    let (text, fault): (String, Said.Fault) = rng.pick([
                        (#"{"t":"clip"}"#, .clipboardWithoutItsText), (#"{"t":"other","d":"x"}"#, .kind("other")),
                        (#"{"t":"mic","on":1}"#, .microphoneWithoutItsWord), (#"{"t":"close"}"#, .closeWithoutItsCause),
                    ])
                    (ended, cause) = (control(Down.text(text).framed), .text(fault))
                case .notABinary:
                    let (bytes, fault): ([UInt8], Shown.Fault) = rng.pick([
                        ([], .untyped), ([Bin.video.rawValue, 1, 0, 0, 0, 1, 0, 0, 0, 0, 7], .notTheControlStreams(.video)),
                        ([Bin.took.rawValue], .notTheControlStreams(.took)), ([99, 1], .type(99)),
                        ([Bin.cursor.rawValue, 0, 0, 1], .cursor(.truncated)),
                    ])
                    (ended, cause) = (control(Down.binary(bytes).framed), .binary(fault))
                case .controlEnded:
                    (ended, cause) = (rig.handle(.controlEnded("after the capability")), .controlEnded("after the capability"))
                case .closed: (ended, cause) = (rig.handle(.close), .closed)
                case .secondHello: (ended, cause) = (control(Down.text(helloText).framed), .screen(.secondHello))
                case .decoderFailed:
                    (ended, cause) = (rig.handle(.decoderFailed("no decoder for av01")), .screen(.decoder("no decoder for av01")))
                case .told:
                    (ended, cause) = (control(Down.text(#"{"t":"close","why":"the ssh session ended"}"#).framed), .told("the ssh session ended"))
                case .refusedAgain:
                    // A confirmed lane ends, is asked for again, and cannot be got.
                    rig.reading = false
                    #expect(rig.handle(.laneEnded("reset")) == [.connect], "run \(run)")
                    (ended, cause) = (rig.handle(.laneRefused("no way there")), .laneUnopened("no way there"))
                }
            }
            #expect(ended.last == .end(cause), "run \(run) (\(fault)): \(ended)")
            #expect(rig.ended == cause && rig.session.ended, "run \(run) (\(fault))")
            #expect(rig.told == rig.expectedTold, "run \(run) (\(fault))")
            let after: [Event] = [
                .control(Down.attached.framed), .controlEnded("again"), .laneConnected, .lane([0]),
                .laneEnded("again"), .decoded, .decoderFailed("again"), .close, .wantsVideo(true),
                .wantsVideo(false), .say(.command(.releaseAll)), .window(WindowSize(width: 9, height: 9)),
            ]
            for event in after {
                #expect(rig.session.handle(event) == [], "run \(run) (\(fault)): \(event) after the end")
            }
        }
    }
}

/// Whether a step of the plan is the lane's to do (a frame, the lane's end) and not the
/// control stream's.
private func isLanes(_ does: Does) -> Bool {
    switch does {
    case .frame, .endLane: true
    case .attach, .hello, .tell: false
    }
}

/// What can happen next in a generated session.
private enum Move {
    /// The daemon writes the plan's next frame on the lane.
    case write(Frame)
    /// The daemon ends the lane.
    case endLane
    /// The daemon says the plan's next control message.
    case say
    case deliverControl
    case deliverLane
    /// The lane's read finds its end.
    case laneEnds
    /// The lane's stream that was asked for comes.
    case answer
    /// The decoder's picture is out.
    case decoded
}

extension Array where Element: Equatable {
    /// Whether these come, in this order, among `other`.
    fileprivate func isSubsequence(of other: [Element]) -> Bool {
        var rest = other[...]
        for element in self {
            guard let at = rest.firstIndex(of: element) else { return false }
            rest = rest[(at + 1)...]
        }
        return true
    }
}

extension Does {
    /// The daemon hiding its cursor: a control message for the viewer, and what it is.
    fileprivate static let cursorHidden: (down: Down, tell: Tell) = (
        .binary([Bin.cursor.rawValue] + Array(repeating: 0, count: 13)), .cursor(.hidden)
    )
}

extension Rig {
    /// The lane's read comes back with everything the daemon wrote on it.
    fileprivate mutating func deliverAll(_ rng: inout Xorshift) -> [Action] {
        let bytes = laneOut
        laneOut = []
        reading = false
        return handle(.lane(bytes))
    }
}
