// The driver against streams, decoders and a viewer that are the test's: what it writes on
// the control stream and on each lane is read as bytes, as the daemon would read them, and
// each thing the test does waits for what the driver does about it, never for time.
import Testing

@testable import Voxl

/// Things handed from one task to another, in order: taking one waits for it.
private actor Line<T: Sendable> {
    private var items: [T] = []
    private var takers: [CheckedContinuation<T, Never>] = []

    func put(_ item: T) {
        if takers.isEmpty { items.append(item) } else { takers.removeFirst().resume(returning: item) }
    }

    func next() async -> T {
        if !items.isEmpty { return items.removeFirst() }
        return await withCheckedContinuation { takers.append($0) }
    }
}

/// A stream whose far end is the test's.
private actor FarStream: ByteStream {
    enum Writes {
        case taken
        case fail(String)
    }

    private let writes: Writes
    private var incoming: [Arrived] = []
    private var readers: [CheckedContinuation<Arrived, Never>] = []
    private var written: [UInt8] = []
    private var takers: [(count: Int, CheckedContinuation<[UInt8], Never>)] = []
    private var idlers: [CheckedContinuation<Void, Never>] = []
    private var closers: [CheckedContinuation<Void, Never>] = []
    private(set) var closed = false
    /// Reads asked while one waited: a stream is read once at a time.
    private(set) var readTwice = 0

    init(writes: Writes = .taken) {
        self.writes = writes
    }

    func read() async -> Arrived {
        if closed { return .ended("closed") }
        if !incoming.isEmpty { return incoming.removeFirst() }
        readTwice += readers.count
        for idler in idlers { idler.resume() }
        idlers = []
        return await withCheckedContinuation { readers.append($0) }
    }

    func write(_ bytes: [UInt8]) async throws(StreamFault) {
        if case .fail(let why) = writes { throw StreamFault(why) }
        written += bytes
        serve()
    }

    func close() {
        closed = true
        for reader in readers { reader.resume(returning: .ended("closed")) }
        readers = []
        serve()
        for closer in closers { closer.resume() }
        closers = []
    }

    private func serve() {
        while let (count, taker) = takers.first, written.count >= count || closed {
            takers.removeFirst()
            taker.resume(returning: Array(written.prefix(count)))
            written.removeFirst(min(count, written.count))
        }
    }

    // The far end.

    /// What a read comes to next.
    func feed(_ arrived: Arrived) {
        if readers.isEmpty { incoming.append(arrived) } else { readers.removeFirst().resume(returning: arrived) }
    }

    /// The next `count` bytes written: fewer only if the stream was closed first.
    func take(_ count: Int) async -> [UInt8] {
        await withCheckedContinuation {
            takers.append((count, $0))
            serve()
        }
    }

    /// Returns once a read waits and there is nothing for it: everything fed was read, and
    /// the reader came back for more.
    func idle() async {
        if incoming.isEmpty, !readers.isEmpty { return }
        await withCheckedContinuation { idlers.append($0) }
    }

    /// Returns once the stream is closed.
    func whenClosed() async {
        if closed { return }
        await withCheckedContinuation { closers.append($0) }
    }

    /// Whether a read waits.
    var isRead: Bool { !readers.isEmpty }
    /// What was written and not taken.
    var untaken: [UInt8] { written }
}

private final class FarTransport: Transport {
    enum Lanes {
        /// Each lane asked for comes at once.
        case open
        case refused(String)
        /// A lane asked for comes when the test lets it.
        case gated
        /// Each lane comes, and cannot be written.
        case unwritable(String)
    }

    let far: FarStream
    let lanes: Lanes
    /// The lanes opened, for the test to be the far end of.
    let opened = Line<FarStream>()
    let gate = Line<Void>()

    var control: any ByteStream { far }

    init(lanes: Lanes = .open, control: FarStream = FarStream()) {
        self.lanes = lanes
        far = control
    }

    func openLane() async throws(StreamFault) -> any ByteStream {
        let lane: FarStream
        switch lanes {
        case .open: lane = FarStream()
        case .refused(let why): throw StreamFault(why)
        case .gated:
            lane = FarStream()
            await opened.put(lane)
            await gate.next()
            return lane
        case .unwritable(let why): lane = FarStream(writes: .fail(why))
        }
        await opened.put(lane)
        return lane
    }
}

private actor Screen: VideoDecoder {
    enum Verdict {
        case out
        /// The decoder no longer holds the stream.
        case lost
        case fails(String)
    }
    enum Codecs {
        case decoded
        case refused(String)
        /// The decoder begins once the test lets it (`begins`).
        case slow
    }

    let codecs: Codecs
    /// The updates handed over, for the test to say what comes of each.
    let handed = Line<VideoUpdate>()
    let verdicts = Line<Verdict>()
    private(set) var begun: [String] = []
    /// A slow decoder's beginnings, each waiting for the test's word.
    let beginning = Line<String>()
    let begins = Line<Void>()

    init(codecs: Codecs = .decoded) {
        self.codecs = codecs
    }

    func begin(codec: String) async throws(DecoderFault) {
        begun.append(codec)
        switch codecs {
        case .decoded: break
        case .refused(let why): throw DecoderFault(why)
        case .slow:
            await beginning.put(codec)
            await begins.next()
        }
    }

    func decode(_ update: VideoUpdate) async throws(DecoderFault) -> Decoded {
        await handed.put(update)
        switch await verdicts.next() {
        case .out: return .shown
        case .lost: return .lost
        case .fails(let why): throw DecoderFault(why)
        }
    }
}

private actor Speaker: AudioDecoder {
    private(set) var packets: [OpusPacket] = []

    func play(_ packet: OpusPacket) {
        packets.append(packet)
    }
}

private actor Watcher: Viewer {
    enum Saw: Equatable {
        case hello(Hello)
        case cursor(Cursor)
        case clipboard(Clipboard)
        case microphone(Bool)
        case open(Opened)
    }

    enum Hears {
        case atOnce
        /// The viewer is handed the hello and keeps the session waiting until the test
        /// lets it go (`heard`).
        case slowly
    }

    let hears: Hears
    private(set) var saw: [Saw] = []
    let hearing = Line<Void>()
    let heard = Line<Void>()

    init(hears: Hears = .atOnce) {
        self.hears = hears
    }

    func hello(_ hello: Hello) async {
        saw.append(.hello(hello))
        switch hears {
        case .atOnce: break
        case .slowly:
            await hearing.put(())
            await heard.next()
        }
    }
    func cursor(_ cursor: Cursor) { saw.append(.cursor(cursor)) }
    func clipboard(_ clipboard: Clipboard) { saw.append(.clipboard(clipboard)) }
    func microphone(on: Bool) { saw.append(.microphone(on)) }
    func open(_ opened: Opened) { saw.append(.open(opened)) }
}

/// A session being run, with the test at every far end.
private struct Run {
    let transport: FarTransport
    let screen: Screen
    let speaker = Speaker()
    let watcher: Watcher
    let inputs: AsyncStream<Input>.Continuation
    let ending: Task<End, Never>

    init(
        _ transport: FarTransport = FarTransport(), screen: Screen = Screen(),
        watcher: Watcher = Watcher(),
        window: WindowSize = WindowSize(width: 0, height: 0), wants: Wants = Wants(video: true, sound: true)
    ) {
        self.transport = transport
        self.screen = screen
        self.watcher = watcher
        let (stream, inputs) = AsyncStream<Input>.makeStream()
        self.inputs = inputs
        ending = Task { [speaker, watcher] in
            await Driver.run(
                over: transport, video: screen, audio: speaker, viewer: watcher, window: window,
                wants: wants, inputs: stream)
        }
    }

    var control: FarStream { transport.far }

    /// The next message the driver wrote on the control stream, as the daemon reads it.
    func up() async throws -> Up {
        let prefix = await control.take(Wire.prefix)
        try #require(prefix.count == Wire.prefix, "the control stream closed")
        let length = prefix.reduce(0) { $0 << 8 | Int($1) }
        return try Up(decoding: await control.take(length))
    }

    /// The daemon writes on the control stream, cut wherever the seed says.
    func down(_ messages: [Down], _ rng: inout Xorshift) async {
        await cut(messages.flatMap(\.framed), onto: control, &rng)
    }

    func cut(_ bytes: [UInt8], onto stream: FarStream, _ rng: inout Xorshift) async {
        var rest = bytes[...]
        while !rest.isEmpty {
            let chunk = rest.prefix(rng.once(in: 3) ? rest.count : rng.range(1, rest.count + 1))
            rest = rest.dropFirst(chunk.count)
            await stream.feed(.bytes(Array(chunk)))
        }
    }

    /// The session as it is once its first two messages are read: what it wants.
    func begun(_ wants: Wants = Wants(video: true, sound: true)) async throws {
        #expect(try await up() == Say.command(.video(Switch(wants.video))).up)
        #expect(try await up() == Say.command(.audio(Switch(wants.sound))).up)
    }
}

@Suite struct TheDriver {
    /// Whole sessions, each a generated one, over streams: what the daemon would read is
    /// what the relay and the page together would have written.
    ///
    /// - Every message on the control stream is one whole framed message, in the order the
    ///   session said them.
    /// - Each lane's only bytes are the capability and what the viewer holds: the last
    ///   update handed to the decoder. The lane before it was closed.
    /// - While the decoder holds an update the lane is not read, and its took follows the
    ///   picture, never the hand-over.
    /// - When the session ends, every stream it had is closed.
    @Test func aSessionOverStreamsWritesWhatTheDaemonReads() async throws {
        var rng = Xorshift(0x9B05_688C_2B3E_6C1F)
        var (lanesEnded, heldUnread, packets) = (0, 0, 0)
        for run in 0..<60 {
            let wants = Wants(video: rng.once(in: 2), sound: rng.once(in: 2))
            let window = WindowSize(width: Double(rng.range(1, 2000)), height: Double(rng.range(1, 2000)))
            let session = Run(window: window, wants: wants)
            let control = session.control
            try await session.begun(wants)

            // The start, in any of its orders: the lane's stream is asked for at once.
            let key = try Capability(bytes: rng.bytes(Capability.length))
            var lane = await session.transport.opened.next()
            var holds = Holds.nothing
            let greets = rng.once(in: 2)
            await session.down([.capability(key)] + (greets ? [.text(helloText)] : []), &rng)
            var opening = LaneOpening(capability: key, holds: holds).encoded
            #expect(await lane.take(opening.count) == opening, "run \(run)")
            if !greets { await session.down([.text(helloText)], &rng) }
            var size = DesktopSize(scale: greeting.resize.scale)
            for ask in size.ask(for: window) { #expect(try await session.up() == Say.command(ask).up) }
            var confirmed = rng.once(in: 2)
            if confirmed { await session.down([.attached], &rng) }

            var sequence = FrameSequence(UInt32(truncatingIfNeeded: rng.next()))
            var (keyed, played, wantsSound) = (false, [OpusPacket](), wants.sound)
            var saw: [Watcher.Saw] = [.hello(greeting)]
            for step in 0..<rng.range(5, 40) {
                switch rng.below(8) {
                case 0, 1:
                    // A video update: handed over, held, then taken.
                    let update = update(&rng, keyed ? rng.pick(Coding.allCases) : .key, most: 300)
                    keyed = true
                    await session.cut(Frame(sequence: sequence, message: .video(update)).framed, onto: lane, &rng)
                    #expect(await session.screen.handed.next() == update, "run \(run) step \(step)")
                    holds = update.holds
                    // Something said now is written before the took: the driver has done
                    // all the hand-over made it do, and the lane is not read.
                    let says = Say.command(.move(x: Int16(truncatingIfNeeded: step), y: 0))
                    session.inputs.yield(.say(says))
                    #expect(try await session.up() == says.up)
                    #expect(await !lane.isRead, "run \(run) step \(step): read while an update is held")
                    heldUnread += 1
                    await session.screen.verdicts.put(.out)
                    #expect(try await session.up() == .took(sequence))
                    sequence = sequence.next
                case 2, 3:
                    let packet = OpusPacket(rng.bytes(rng.range(0, 60)))
                    await session.cut(Frame(sequence: sequence, message: .audio(packet)).framed, onto: lane, &rng)
                    #expect(try await session.up() == .took(sequence))
                    if wantsSound { played.append(packet) }
                    sequence = sequence.next
                    packets += 1
                case 4:
                    let on = rng.once(in: 2)
                    await session.down([.text(#"{"t":"mic","on":\#(on)}"#)], &rng)
                    saw.append(.microphone(on))
                case 5:
                    wantsSound.toggle()
                    session.inputs.yield(.wantsSound(wantsSound))
                    #expect(try await session.up() == Say.command(.audio(Switch(wantsSound))).up)
                case 6:
                    let png = rng.bytes(rng.below(40))
                    await session.down([.binary([Bin.clipImage.rawValue] + png)], &rng)
                    saw.append(.clipboard(.image(png)))
                default:
                    // The lane's transport closes it: one the daemon confirmed is asked
                    // for again, saying what the viewer holds, and the old one is closed.
                    if !confirmed {
                        confirmed = true
                        await session.down([.attached], &rng)
                    }
                    await control.idle()
                    await lane.feed(.ended("closed"))
                    let next = await session.transport.opened.next()
                    opening = LaneOpening(capability: key, holds: holds).encoded
                    #expect(await next.take(opening.count) == opening, "run \(run) step \(step)")
                    #expect(await lane.untaken.isEmpty, "run \(run) step \(step)")
                    await next.idle()
                    #expect(await lane.closed, "run \(run) step \(step)")
                    lane = next
                    confirmed = false
                    lanesEnded += 1
                }
            }

            // The viewer closes: everything the daemon sent first was shown, and nothing is
            // left open or written.
            await control.idle()
            session.inputs.finish()
            #expect(await session.ending.value == .closed)
            #expect(await session.watcher.saw == saw, "run \(run)")
            #expect(await session.speaker.packets == played, "run \(run)")
            // The decoder is begun with the stream's first update, once, and never without one.
            #expect(await session.screen.begun == (keyed ? [greeting.codec] : []), "run \(run)")
            #expect(await control.closed)
            #expect(await lane.closed)
            #expect(await control.untaken.isEmpty, "run \(run)")
            #expect(await control.readTwice == 0, "run \(run)")
            #expect(await lane.readTwice == 0, "run \(run)")
            #expect(await lane.untaken.isEmpty, "run \(run)")
        }
        #expect(lanesEnded > 50 && heldUnread > 100 && packets > 100, "\(lanesEnded) \(heldUnread) \(packets)")
    }

    /// How a session that cannot go on ends, by what stops it.
    private enum Stopped: CaseIterable {
        case controlUnwritable, laneRefused, laneUnwritable, codecRefused, decoderFails
        case cancelled, daemonCloses, controlEnds, controlBroken, laneBroken
    }

    /// What stops a session over streams ends it for that cause, whichever seam it came
    /// through, and every stream the session had is closed: the control stream, and the
    /// lane if one came.
    @Test func whatStopsASessionEndsItAndClosesItsStreams() async throws {
        var rng = Xorshift(0x5BE0_CD19_137E_2179)
        let key = try Capability(bytes: rng.bytes(Capability.length))
        let first = Frame(sequence: FrameSequence(7), message: .video(update(&rng, .key, most: 50)))
        for stopped in Stopped.allCases {
            let session: Run
            let cause: End
            var lanes: [FarStream] = []
            switch stopped {
            case .controlUnwritable:
                session = Run(FarTransport(control: FarStream(writes: .fail("a broken pipe"))))
                cause = .controlEnded("writing: a broken pipe")
            case .laneRefused:
                session = Run(FarTransport(lanes: .refused("no way there")))
                cause = .laneUnopened("no way there")
            case .laneUnwritable:
                session = Run(FarTransport(lanes: .unwritable("reset")))
                await session.down([.capability(key)], &rng)
                cause = .laneEnded("writing its first bytes: reset")
            case .codecRefused:
                // A decoder is begun with its first update, and refuses there.
                session = Run(screen: Screen(codecs: .refused("no decoder for it")))
                await session.down([.capability(key), .text(helloText)], &rng)
                lanes.append(await session.transport.opened.next())
                await session.cut(first.framed, onto: lanes[0], &rng)
                cause = .screen(.decoder("no decoder for it"))
            case .decoderFails:
                session = Run()
                await session.down([.capability(key), .text(helloText)], &rng)
                lanes.append(await session.transport.opened.next())
                await session.cut(first.framed, onto: lanes[0], &rng)
                _ = await session.screen.handed.next()
                await session.screen.verdicts.put(.fails("a picture it cannot decode"))
                cause = .screen(.decoder("a picture it cannot decode"))
            case .cancelled:
                session = Run()
                try await session.begun()
                session.ending.cancel()
                cause = .closed
            case .daemonCloses:
                session = Run()
                await session.down([.capability(key), .text(#"{"t":"close","why":"taken over"}"#)], &rng)
                cause = .told("taken over")
            case .controlEnds:
                session = Run()
                await session.control.feed(.ended("exit status 255"))
                cause = .controlEnded("exit status 255")
            case .controlBroken:
                session = Run()
                await session.down([.capability(key)], &rng)
                await session.control.feed(.bytes(framed([9])))
                cause = .control(.tag(9))
            case .laneBroken:
                session = Run()
                await session.down([.capability(key), .text(helloText)], &rng)
                lanes.append(await session.transport.opened.next())
                await lanes[0].feed(.bytes(framed([0, 0, 0, 1, 3, 0])))
                cause = .lane(.track(3))
            }
            #expect(await session.ending.value == cause, "\(stopped)")
            #expect(await session.control.closed, "\(stopped)")
            switch stopped {
            // No lane came, or the one that did was taken above.
            case .laneRefused, .codecRefused, .decoderFails, .laneBroken: break
            case .controlUnwritable, .laneUnwritable, .cancelled, .daemonCloses,
                .controlEnds, .controlBroken:
                lanes.append(await session.transport.opened.next())
            }
            for lane in lanes { #expect(await lane.closed, "\(stopped)") }
        }
    }

    /// The desktop's size is asked as the hello comes, whatever the host does with the
    /// hello; and a decoder that is slow to begin holds back its own picture and nothing
    /// else: what the viewer says, a new window among it, goes up while it begins.
    @Test func aSlowHostOrDecoderHoldsBackNeitherTheSizeNorWhatTheViewerSays() async throws {
        var rng = Xorshift(0x6C62_272E_07BB_0142)
        for _ in 0..<30 {
            var window = WindowSize(
                width: Double(rng.range(1, 3000)), height: Double(rng.range(1, 3000)))
            let session = Run(
                screen: Screen(codecs: .slow), watcher: Watcher(hears: .slowly), window: window)
            try await session.begun()
            let key = try Capability(bytes: rng.bytes(Capability.length))
            let lane = await session.transport.opened.next()
            await session.down([.capability(key), .text(helloText)], &rng)

            // The host is handed the hello and keeps it. The size is asked all the same.
            await session.watcher.hearing.next()
            var size = DesktopSize(scale: greeting.resize.scale)
            for ask in size.ask(for: window) { #expect(try await session.up() == Say.command(ask).up) }
            await session.watcher.heard.put(())

            // The stream's first update: the decoder is begun with it, and takes its time.
            let opening = LaneOpening(capability: key, holds: .nothing).encoded
            #expect(await lane.take(opening.count) == opening)
            let keyframe = update(&rng, .key, most: 50)
            let first = Frame(
                sequence: FrameSequence(UInt32(truncatingIfNeeded: rng.next())),
                message: .video(keyframe))
            await session.cut(first.framed, onto: lane, &rng)
            #expect(await session.screen.beginning.next() == greeting.codec)
            for _ in 0..<rng.range(1, 8) {
                if rng.once(in: 2) {
                    let say = Say.command(.key(Keysym(UInt32(rng.below(1000))), .down))
                    session.inputs.yield(.say(say))
                    #expect(try await session.up() == say.up)
                } else {
                    window = WindowSize(
                        width: Double(rng.range(1, 3000)), height: Double(rng.range(1, 3000)))
                    session.inputs.yield(.window(window))
                    for ask in size.ask(for: window) {
                        #expect(try await session.up() == Say.command(ask).up)
                    }
                }
            }

            // Its picture is out once it has begun, and is then taken.
            await session.screen.begins.put(())
            #expect(await session.screen.handed.next() == keyframe)
            await session.screen.verdicts.put(.out)
            #expect(try await session.up() == .took(first.sequence))
            session.inputs.finish()
            #expect(await session.ending.value == .closed)
        }
    }

    /// A stream starts over on another lane, over streams: the decoder says it lost the
    /// stream at a delta, or the viewer says it no longer trusts what it holds while the
    /// lane is being read. Either way the lane the daemon confirmed is closed, the next
    /// one's only bytes are the capability and that the viewer holds nothing, and the
    /// decoder is begun again with the keyframe it brings; an update the decoder lost is
    /// not said to be taken.
    @Test func aStreamThatStartsOverIsAnotherLaneHoldingNothing() async throws {
        var rng = Xorshift(0x510E_527F_ADE6_82D1)
        for run in 0..<40 {
            let session = Run()
            try await session.begun()
            let key = try Capability(bytes: rng.bytes(Capability.length))
            var lane = await session.transport.opened.next()
            await session.down([.capability(key), .text(helloText)], &rng)
            let opening = LaneOpening(capability: key, holds: .nothing).encoded
            #expect(await lane.take(opening.count) == opening, "run \(run)")
            // The daemon confirms a lane once it has its first bytes, and the session has
            // that before anything else here: a decoder that loses the stream on a lane
            // not yet confirmed ends the session.
            await session.down([.attached], &rng)
            await session.control.idle()
            var sequence = FrameSequence(UInt32(truncatingIfNeeded: rng.next()))
            func show(_ coding: Coding, _ verdict: Screen.Verdict) async throws {
                let update = update(&rng, coding, most: 80)
                await session.cut(Frame(sequence: sequence, message: .video(update)).framed, onto: lane, &rng)
                #expect(await session.screen.handed.next() == update, "run \(run)")
                await session.screen.verdicts.put(verdict)
                if case .out = verdict { #expect(try await session.up() == .took(sequence), "run \(run)") }
                sequence = sequence.next
            }
            try await show(.key, .out)
            for _ in 0..<rng.range(1, 4) {
                for _ in 0..<rng.below(3) { try await show(.delta, .out) }
                if rng.once(in: 2) {
                    try await show(.delta, .lost)
                } else {
                    await lane.idle()
                    session.inputs.yield(.startOver)
                }
                let next = await session.transport.opened.next()
                #expect(await next.take(opening.count) == opening, "run \(run)")
                #expect(await lane.closed, "run \(run)")
                #expect(await lane.untaken.isEmpty, "run \(run)")
                lane = next
                await session.down([.attached], &rng)
                await session.control.idle()
                try await show(.key, .out)
                let begun = await session.screen.begun
                #expect(begun.allSatisfy { $0 == greeting.codec }, "run \(run)")
            }
            let begun = await session.screen.begun.count
            session.inputs.finish()
            #expect(await session.ending.value == .closed, "run \(run)")
            #expect(begun >= 2, "run \(run)")
        }
    }

    /// A lane's stream that comes once the session is over is closed, not left open with
    /// nobody to read it.
    @Test func aLaneThatComesAfterTheEndIsClosed() async throws {
        let session = Run(FarTransport(lanes: .gated))
        try await session.begun()
        let lane = await session.transport.opened.next()
        session.inputs.finish()
        await session.control.whenClosed()
        #expect(await !lane.closed)
        await session.transport.gate.put(())
        #expect(await session.ending.value == .closed)
        #expect(await lane.closed)
    }

    /// What the control stream brought is taken before anything else that is in, each in
    /// the order put, and nothing put is lost: generated puts and takes against two queues.
    /// What was never taken is handed back at the end, once.
    @Test func whatTheControlStreamBroughtIsTakenFirst() async {
        var rng = Xorshift(0x1F83_D9AB_FB41_BD6B)
        let mailbox = Mailbox<Int>()
        var (control, rest, overtook) = ([Int](), [Int](), 0)
        for item in 0..<4000 {
            if (control.isEmpty && rest.isEmpty) || rng.once(in: 2) {
                let fromControl = rng.once(in: 3)
                if fromControl { control.append(item) } else { rest.append(item) }
                mailbox.put(item, from: fromControl ? .control : .elsewhere)
            } else {
                if let first = control.first, let waiting = rest.first, waiting < first { overtook += 1 }
                let next = control.isEmpty ? rest.removeFirst() : control.removeFirst()
                #expect(await mailbox.take() == next)
            }
        }
        #expect(overtook > 100, "\(overtook)")
        #expect(mailbox.left() == control + rest)
        #expect(mailbox.left().isEmpty)
    }
}
