import Foundation
import Testing

@testable import Skiff
@testable import SkiffWire

private actor Line<T: Sendable> {
    private var items: [T] = []
    private var takers: [CheckedContinuation<T, Never>] = []

    func put(_ item: T) {
        if takers.isEmpty {
            items.append(item)
        } else {
            takers.removeFirst().resume(returning: item)
        }
    }

    func next() async -> T {
        if !items.isEmpty { return items.removeFirst() }
        return await withCheckedContinuation { takers.append($0) }
    }
}

private actor FarStream: ByteStream {
    enum Writes {
        case taken
        case fail(String)
    }

    private let writes: Writes
    private var incoming: [Arrived] = []
    private var readers: [CheckedContinuation<Arrived, Never>] = []
    private var written = Data()
    private var writtenFramer = Framer()
    private var messageWaiters: [CheckedContinuation<Data, Never>] = []
    private var closers: [CheckedContinuation<Void, Never>] = []
    private(set) var closed = false
    private(set) var readTwice = 0

    init(writes: Writes = .taken) {
        self.writes = writes
    }

    func read() async -> Arrived {
        if closed { return .ended("closed") }
        if !incoming.isEmpty { return incoming.removeFirst() }
        readTwice += readers.count
        return await withCheckedContinuation { readers.append($0) }
    }

    func write(_ data: Data) async throws(StreamFault) {
        if case .fail(let why) = writes { throw StreamFault(why) }
        written.append(data)
        writtenFramer.push(data)
        serveMessages()
    }

    func close() {
        closed = true
        for reader in readers { reader.resume(returning: .ended("closed")) }
        readers = []
        for closer in closers { closer.resume() }
        closers = []
    }

    func feed(_ arrived: Arrived) {
        if readers.isEmpty {
            incoming.append(arrived)
        } else {
            readers.removeFirst().resume(returning: arrived)
        }
    }

    func takeFramedMessage() async -> Data {
        if let ready = try? writtenFramer.nextFrame() {
            return ready
        }
        return await withCheckedContinuation { messageWaiters.append($0) }
    }

    func whenClosed() async {
        if closed { return }
        await withCheckedContinuation { closers.append($0) }
    }

    private func serveMessages() {
        while !messageWaiters.isEmpty, let msg = try? writtenFramer.nextFrame() {
            messageWaiters.removeFirst().resume(returning: msg)
        }
    }
}

private final class FarTransport: Transport {
    enum Lanes {
        case open
        case refused(String)
        case gated
        case unwritable(String)
    }

    let far: FarStream
    let lanes: Lanes
    let opened = Line<FarStream>()
    let gate = Line<Void>()

    var control: any ByteStream { far }

    init(lanes: Lanes = .open, control: FarStream = FarStream()) {
        self.lanes = lanes
        self.far = control
    }

    func openLane() async throws(StreamFault) -> any ByteStream {
        let lane: FarStream
        switch lanes {
        case .open:
            lane = FarStream()
        case .refused(let why):
            throw StreamFault(why)
        case .gated:
            lane = FarStream()
            await opened.put(lane)
            await gate.next()
            return lane
        case .unwritable(let why):
            lane = FarStream(writes: .fail(why))
        }
        await opened.put(lane)
        return lane
    }
}

private actor FakeDecoder: VideoDecoder {
    enum Verdict: Sendable {
        case shown
        case lost
        case fail(String)
    }

    enum ConfigBehavior: Sendable {
        case ok
        case fail(String)
        case gated
    }

    let configBehavior: ConfigBehavior
    let handed = Line<Frame>()
    let verdicts = Line<Verdict>()
    let configuring = Line<Codec>()
    let allowConfigure = Line<Void>()
    private(set) var configured: [Codec] = []

    init(configBehavior: ConfigBehavior = .ok) {
        self.configBehavior = configBehavior
    }

    func configure(codec: Codec) async throws(DecoderFault) {
        configured.append(codec)
        switch configBehavior {
        case .ok:
            break
        case .fail(let why):
            throw DecoderFault(why)
        case .gated:
            await configuring.put(codec)
            await allowConfigure.next()
        }
    }

    func decode(_ frame: Frame) async throws(DecoderFault) -> Decoded {
        await handed.put(frame)
        switch await verdicts.next() {
        case .shown: return .shown
        case .lost: return .lost
        case .fail(let why): throw DecoderFault(why)
        }
    }
}

private actor FakeSpeaker: AudioOutput {
    private(set) var packets: [AudioPacket] = []
    let received = Line<AudioPacket>()

    func play(_ packet: AudioPacket) async {
        packets.append(packet)
        await received.put(packet)
    }
}

private actor FakeViewer: Viewer {
    enum Saw: Equatable, Sendable {
        case opened(Open)
        case cursor(Cursor)
        case selection(Selection)
        case openTarget(OpenTarget)
        case audioStatus(AudioStatus)
        case micStatus(AudioStatus)
    }

    private(set) var saw: [Saw] = []
    let openedGate = Line<Open>()

    func opened(_ open: Open) async {
        saw.append(.opened(open))
        await openedGate.put(open)
    }
    func cursor(_ cursor: Cursor) async { saw.append(.cursor(cursor)) }
    func selection(_ selection: Selection) async { saw.append(.selection(selection)) }
    func openTarget(_ target: OpenTarget) async { saw.append(.openTarget(target)) }
    func audioStatus(_ status: AudioStatus) async { saw.append(.audioStatus(status)) }
    func micStatus(_ status: AudioStatus) async { saw.append(.micStatus(status)) }
}

@Suite struct DriverTests {
    @Test func driverRunsFullLifecycleWithDecoderLostResyncAndAudio() async throws {
        let transport = FarTransport()
        let decoder = FakeDecoder()
        let speaker = FakeSpeaker()
        let viewer = FakeViewer()
        let (inputStream, inputs) = AsyncStream.makeStream(of: SessionInput.self)
        let wish = try DisplayWish(width: 1920, height: 1080, scale120: 240)

        let task = Task {
            await Driver.run(
                over: transport,
                video: decoder,
                audio: speaker,
                viewer: viewer,
                initialDisplay: wish,
                watch: true,
                wantsAudio: true,
                inputs: inputStream)
        }

        let cap = try Capability(bytes: [UInt8](repeating: 0x33, count: capabilityLength))
        let open = Open(capability: cap, codec: try Codec("av01.0.08M.08"), schema: .current)
        await transport.far.feed(.data(try Down.open(open).encodeFramed()))
        let lane = await transport.opened.next()

        // Control receives DisplayWish BEFORE Watch(nothing) and Audio(on) so the very first
        // keyframe matches the viewer's resolution & scale; lane opens AFTER Open and writes LaneOpening.
        let laneOpening = try LaneOpening.decode(await lane.takeFramedMessage())
        #expect(laneOpening == LaneOpening(capability: cap, holds: .nothing))
        await transport.far.feed(.data(try Down.laneAttached.encodeFramed()))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .display(wish))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .watch(.watching(.nothing)))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .audio(.on))
        #expect(await viewer.openedGate.next() == open)

        // Audio packet plays immediately decoupled from video.
        let pkt = try AudioPacket(
            ptsUs: 10_000, samples: .ms10, channels: .stereo, opus: Data([0xFC, 0x11, 0x22]))
        await transport.far.feed(.data(try Down.audio(pkt).encodeFramed()))
        #expect(await speaker.received.next() == pkt)

        // Keyframe v1 decoded cleanly.
        let f1 = try Frame(version: 1, coding: .key, pipeUs: 250, av1: Data([0x12, 0x00, 0x01]))
        await lane.feed(.data(try f1.encodeFramed()))
        #expect(await decoder.handed.next() == f1)

        // Keep the old decoder blocked. Both rotations must reach control before its first Took,
        // and the duplicate layout between them must not trigger another write.
        let portrait = try DisplayWish(width: wish.height, height: wish.width, scale120: 240)
        inputs.yield(.display(portrait))
        inputs.yield(.display(portrait))
        inputs.yield(.display(wish))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .display(portrait))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .display(wish))

        await decoder.verdicts.put(.shown)
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .took(1))

        // Delta v2 triggers decoderLost -> Took(2) + Watch(.watching(.nothing)), NO lane reopen!
        let f2 = try Frame(version: 2, coding: .delta, pipeUs: 300, av1: Data([0x12, 0x00, 0x02]))
        await lane.feed(.data(try f2.encodeFramed()))
        #expect(await decoder.handed.next() == f2)
        await decoder.verdicts.put(.lost)
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .took(2))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .watch(.watching(.nothing)))

        // Stale delta v3 discarded without reaching decoder, still answered with Took(3).
        let f3 = try Frame(version: 3, coding: .delta, pipeUs: 350, av1: Data([0x12, 0x00, 0x03]))
        await lane.feed(.data(try f3.encodeFramed()))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .took(3))

        // Recovery keyframe v4 decoded normally on the SAME lane.
        let f4 = try Frame(version: 4, coding: .key, pipeUs: 400, av1: Data([0x12, 0x00, 0x04]))
        await lane.feed(.data(try f4.encodeFramed()))
        #expect(await decoder.handed.next() == f4)
        await decoder.verdicts.put(.shown)
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .took(4))

        inputs.finish()
        #expect(await task.value == .closed)
        #expect(await transport.far.closed)
        #expect(await lane.closed)
        #expect(await decoder.configured == [open.codec])
    }

    @Test func displayTraceRequiresMatchingKeyAndAcknowledgement() throws {
        let clip = try decodeFixtureProto(
            Skiff_Fixtures_Av1Clip.self, from: try loadFixture("av1.binpb"))
        let sample = try #require(clip.streams.first)
        let key = try Frame(version: 1, coding: .key, pipeUs: 0, av1: sample.key)
        let delta = try Frame(version: 2, coding: .delta, pipeUs: 0, av1: sample.delta)
        // The server aligns width down to a multiple of eight and height to a multiple of two.
        let a = try DisplayWish(width: sample.width + 7, height: sample.height + 1, scale120: 240)
        let b = try DisplayWish(width: sample.width + 8, height: sample.height, scale120: 240)
        var trace = Driver.DisplayTrace.idle
        trace.sent(b, began: .now, decodeInFlight: false)
        let before = trace
        trace.handing(key)
        #expect(trace == before)
        trace.sent(a, began: .now, decodeInFlight: false)
        let pending = trace
        trace.handing(delta)
        #expect(trace == pending)
        trace.handing(key)
        guard case .decoding(let request, .matching, _) = trace else {
            Issue.record("the first aligned key was missed")
            return
        }
        #expect(request.wish == a)
        trace.lost()
        #expect(trace == pending)
        trace.handing(key)

        // A → B → A while the old A is still held. Its completion cannot finish the new A.
        trace.sent(b, began: .now, decodeInFlight: true)
        trace.sent(a, began: .now, decodeInFlight: true)
        guard case .decoding(let replacement, .previous, _) = trace else {
            Issue.record("the previous decode should be pending")
            return
        }
        trace.decoded(actions: [.send(.took(1))])
        trace.acknowledged()
        #expect(trace == .waiting(replacement))
        trace.handing(key)
        trace.decoded(actions: [.send(.took(1))])
        guard case .acknowledging = trace else {
            Issue.record("the matching decode must wait for the control write")
            return
        }
        trace.acknowledged()
        #expect(trace == .idle)
        trace.sent(a, began: .now, decodeInFlight: false)
        trace.handing(key)
        trace.decoded(actions: [.connectLane])
        #expect(trace == .idle)
        trace.sent(b, began: .now, decodeInFlight: true)
        trace.close()
        trace.decoded(actions: [.send(.took(1))])
        trace.acknowledged()
        #expect(trace == .idle)
    }

    @Test func terminalTagsNeverContainStreamOrDecoderDetails() {
        let detail = "private details"
        let failures: [End] = [
            .refused(detail), .controlEnded(detail), .laneRefused(detail),
            .laneUnattached(detail), .laneEnded(detail), .decoder(detail),
            .controlMalformed(.outOfRange(detail)), .laneMalformed(.outOfRange(detail)),
        ]
        for failure in failures {
            #expect(!failure.tag.rawValue.contains(detail))
            #expect(failure.code.hasPrefix(failure.tag.rawValue + ":"))
        }
    }

    @Test func driverWaitsForDecoderConfigureBeforeDecodingFramesButForwardsControl() async throws {
        let transport = FarTransport()
        let decoder = FakeDecoder(configBehavior: .gated)
        let speaker = FakeSpeaker()
        let viewer = FakeViewer()
        let (inputStream, inputs) = AsyncStream.makeStream(of: SessionInput.self)
        let wish = try DisplayWish(width: 1280, height: 720, scale120: 120)

        let task = Task {
            await Driver.run(
                over: transport,
                video: decoder,
                audio: speaker,
                viewer: viewer,
                initialDisplay: wish,
                watch: true,
                wantsAudio: false,
                inputs: inputStream)
        }

        let cap = try Capability(bytes: [UInt8](repeating: 0x55, count: capabilityLength))
        let open = Open(capability: cap, codec: try Codec("av01.0.08M.08"), schema: .current)
        await transport.far.feed(.data(try Down.open(open).encodeFramed()))
        let lane = await transport.opened.next()

        // Even while configure() is gated, DisplayWish (first!) and user input flow freely.
        _ = await lane.takeFramedMessage()
        await transport.far.feed(.data(try Down.laneAttached.encodeFramed()))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .display(wish))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .watch(.watching(.nothing)))
        #expect(await decoder.configuring.next() == open.codec)

        inputs.yield(.say(.leave))
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .leave)

        // Feed frame before configure finishes; it decodes once configure unblocks.
        let f1 = try Frame(version: 1, coding: .key, pipeUs: 100, av1: Data([0x12, 0x00, 0x09]))
        await lane.feed(.data(try f1.encodeFramed()))
        await decoder.allowConfigure.put(())
        #expect(await decoder.handed.next() == f1)
        await decoder.verdicts.put(.shown)
        #expect(try Up.decode(await transport.far.takeFramedMessage()) == .took(1))

        inputs.finish()
        #expect(await task.value == .closed)
    }

    @Test func driverStopsCleanlyOnEveryFaultAndClosesGatedLanes() async throws {
        // 1. Displaced by daemon.
        do {
            let transport = FarTransport()
            let (stream, _) = AsyncStream.makeStream(of: SessionInput.self)
            let task = Task {
                await Driver.run(
                    over: transport,
                    video: FakeDecoder(),
                    audio: FakeSpeaker(),
                    viewer: FakeViewer(),
                    initialDisplay: nil,
                    watch: true,
                    wantsAudio: false,
                    inputs: stream)
            }
            let open = Open(
                capability: try Capability(bytes: [UInt8](repeating: 1, count: 32)),
                codec: try Codec("av01.0.04M.08"),
                schema: .current)
            await transport.far.feed(.data(try Down.open(open).encodeFramed()))
            let lane = await transport.opened.next()
            await transport.far.feed(.data(try Down.ended(.displaced).encodeFramed()))
            #expect(await task.value == .displaced)
            #expect(await transport.far.closed)
            #expect(await lane.closed)
        }

        // 2. Malformed control bytes before Open end with .controlMalformed without ever opening a lane.
        do {
            let transport = FarTransport(lanes: .refused("lane must not open before Down.open"))
            let (stream, _) = AsyncStream.makeStream(of: SessionInput.self)
            let task = Task {
                await Driver.run(
                    over: transport,
                    video: FakeDecoder(),
                    audio: FakeSpeaker(),
                    viewer: FakeViewer(),
                    initialDisplay: nil,
                    watch: true,
                    wantsAudio: false,
                    inputs: stream)
            }
            await transport.far.feed(.data(Data([UInt8](repeating: 0x80, count: 10))))
            guard case .controlMalformed(.overlongVarint) = await task.value else {
                Issue.record("expected .controlMalformed(.overlongVarint)")
                return
            }
            #expect(await transport.far.closed)
        }

        // 3. Gated lane arriving after close is immediately closed.
        do {
            let transport = FarTransport(lanes: .gated)
            let (stream, inputs) = AsyncStream.makeStream(of: SessionInput.self)
            let task = Task {
                await Driver.run(
                    over: transport,
                    video: FakeDecoder(),
                    audio: FakeSpeaker(),
                    viewer: FakeViewer(),
                    initialDisplay: nil,
                    watch: true,
                    wantsAudio: false,
                    inputs: stream)
            }
            let open = Open(
                capability: try Capability(bytes: [UInt8](repeating: 2, count: 32)),
                codec: try Codec("av01.0.04M.08"),
                schema: .current)
            await transport.far.feed(.data(try Down.open(open).encodeFramed()))
            let lane = await transport.opened.next()
            inputs.finish()
            await transport.far.whenClosed()
            await transport.gate.put(())
            #expect(await task.value == .closed)
            #expect(await lane.closed)
        }
    }

    @Test func mailboxPrioritizesControlStreamInOrder() async {
        var rng = Xorshift(0x1F83_D9AB_FB41_BD6B)
        let mailbox = Mailbox<Int>()
        var (control, rest, overtook) = ([Int](), [Int](), 0)
        for item in 0..<2000 {
            if (control.isEmpty && rest.isEmpty) || rng.once(in: 2) {
                let fromControl = rng.once(in: 3)
                if fromControl { control.append(item) } else { rest.append(item) }
                mailbox.put(item, from: fromControl ? .control : .elsewhere)
            } else {
                if let first = control.first, let waiting = rest.first, waiting < first {
                    overtook += 1
                }
                let next = control.isEmpty ? rest.removeFirst() : control.removeFirst()
                #expect(await mailbox.take() == next)
            }
        }
        #expect(overtook > 50)
        #expect(mailbox.left() == control + rest)
        #expect(mailbox.left().isEmpty)
    }
}
