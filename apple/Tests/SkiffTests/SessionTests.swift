import Foundation
import Testing

@testable import Skiff
@testable import SkiffWire

private func testCapability(_ byte: UInt8 = 0x42) throws -> Capability {
    try Capability(bytes: [UInt8](repeating: byte, count: capabilityLength))
}

private func testOpen(
    capabilityByte: UInt8 = 0x42,
    codec: String = "av01.0.08M.08",
    schema: SchemaDigest = .current
) throws -> Open {
    Open(capability: try testCapability(capabilityByte), codec: try Codec(codec), schema: schema)
}

private func testFrame(_ version: UInt32, _ coding: Coding, _ payload: [UInt8] = [0x12, 0x00, 0x0A])
    throws -> Frame
{
    try Frame(version: version, coding: coding, pipeUs: 150, av1: Data(payload))
}

private func testAudioPacket(ptsUs: UInt64, channels: AudioChannels = .stereo) throws -> AudioPacket
{
    try AudioPacket(
        ptsUs: ptsUs,
        samples: channels == .stereo ? .ms10 : .ms20,
        channels: channels,
        opus: Data([0xFC, 0x01, 0x02, 0x03]))
}

/// Records a trace by stepping `Session` through `events` and capturing exact emitted actions.
private func recordTrace(
    name: String,
    initialWatch: Bool,
    initialAudio: Bool,
    events: [Event]
) -> SessionTracesEncoder.Trace {
    var session = Session.begin(watch: initialWatch, audio: initialAudio)
    var steps: [(event: Event, actions: [Action])] = []
    for event in events {
        let actions = session.handle(event)
        steps.append((event: event, actions: actions))
    }
    return SessionTracesEncoder.Trace(
        name: name,
        initialWatch: initialWatch,
        initialAudio: initialAudio,
        steps: steps)
}

/// Builds the canonical suite of session traces committed as `apple/Fixtures/sessions.binpb`.
private func buildCanonicalSessionTraces() throws -> [SessionTracesEncoder.Trace] {
    let open = try testOpen()
    let mismatched = try testOpen(
        schema: try SchemaDigest(bytes: [UInt8](repeating: 0xAA, count: schemaDigestLength)))
    let key1 = try testFrame(1, .key)
    let delta2 = try testFrame(2, .delta)
    let delta3 = try testFrame(3, .delta)
    let staleDelta4 = try testFrame(4, .delta)
    let staleDelta5 = try testFrame(5, .delta)
    let recoveryKey6 = try testFrame(6, .key)
    let delta7 = try testFrame(7, .delta)
    let audio1 = try testAudioPacket(ptsUs: 10_000, channels: .stereo)
    let audio2 = try testAudioPacket(ptsUs: 20_000, channels: .stereo)
    let mic1 = try testAudioPacket(ptsUs: 20_000, channels: .mono)
    let cursorImg = try CursorImage(
        width: 2, height: 1, hotX: 1, hotY: 0, bgra: Data([0, 0, 0, 255, 255, 255, 255, 255]))
    let selection = try Selection(representations: [
        try Representation.text(mime: ClipboardMIME.plainText, "hello from desktop")
    ])
    let target = OpenTarget.external(try SkiffURL("https://example.com/docs"))
    let surfaceShow = OpenTarget.surface(
        .show(try SurfaceShow(url: try SkiffURL("https://example.com/preview"))))
    let surfaceDismiss = OpenTarget.surface(.dismiss)
    let display = try DisplayWish(width: 2388, height: 1668, scale120: 240)
    let unavail = try Failure("no audio device")
    let refused = try Failure("key already held")

    return [
        // 1. Open arrives -> connectLane -> laneConnected -> attachLane, watch=true, audio=false.
        recordTrace(
            name: "open_then_connect_basic",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .say(.display(display)),
                .frame(key1),
                .decoded(1),
                .frame(delta2),
                .decoded(2),
                .close,
            ]),

        // 2. Open arrives with control events (cursor/selection/openTarget) before lane connects.
        recordTrace(
            name: "open_before_connect_with_control_events",
            initialWatch: true,
            initialAudio: true,
            events: [
                .down(.open(open)),
                .down(.cursor(.image(cursorImg))),
                .down(.selection(selection)),
                .down(.openTarget(target)),
                .down(.openTarget(surfaceShow)),
                .down(.openTarget(surfaceDismiss)),
                .laneConnected,
                .down(.laneAttached),
                .frame(key1),
                .decoded(1),
                .down(.cursor(.hidden)),
                .close,
            ]),

        // 3. Decoder lost mid-stream -> Watch(Holds.nothing) + ResyncKey discards stale deltas with Took!
        recordTrace(
            name: "decoder_lost_resync_key_drains_stale_deltas",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .frame(key1),
                .decoded(1),
                .frame(delta2),
                .decoded(2),
                .frame(delta3),
                .decoderLost(3),
                .frame(staleDelta4),
                .frame(staleDelta5),
                .frame(recoveryKey6),
                .decoded(6),
                .frame(delta7),
                .decoded(7),
                .close,
            ]),

        // 4. Decoder lost while unwatched: emits Took only (no Watch), drains stale delta, later re-watches.
        recordTrace(
            name: "decoder_lost_while_unwatched",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .frame(key1),
                .decoded(1),
                .frame(delta2),
                .wantsVideo(false),
                .decoderLost(2),
                .frame(staleDelta4),
                .wantsVideo(true),
                .frame(recoveryKey6),
                .decoded(6),
                .close,
            ]),

        // 5. Confirmed lane ends after v2 -> reconnects preserving Holds.through(2) -> delta v3 succeeds.
        recordTrace(
            name: "lane_reconnect_preserves_holds",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .frame(key1),
                .decoded(1),
                .frame(delta2),
                .decoded(2),
                .laneEnded("transport reset"),
                .laneConnected,
                .down(.laneAttached),
                .frame(delta3),
                .decoded(3),
                .close,
            ]),

        // 6. Confirmed lane ends while in ResyncKey -> reconnects with Holds.nothing -> delta on fresh lane faults.
        recordTrace(
            name: "lane_reconnect_from_resync_requires_first_key",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .frame(key1),
                .decoded(1),
                .frame(delta2),
                .decoderLost(2),
                .laneEnded("reset during resync"),
                .laneConnected,
                .down(.laneAttached),
                .frame(delta3),
            ]),

        // 7. Audio & mic decoupled from video Expecting (audio plays before keyframe, during decode, during ResyncKey).
        recordTrace(
            name: "audio_and_mic_decoupled_from_video",
            initialWatch: false,
            initialAudio: true,
            events: [
                .down(.open(open)),
                .down(.audioStatus(.active)),
                .down(.audio(audio1)),
                .laneConnected,
                .down(.laneAttached),
                .wantsVideo(true),
                .frame(key1),
                .down(.audio(audio2)),
                .decoded(1),
                .say(.mic(.on)),
                .down(.micStatus(.active)),
                .say(.micPacket(mic1)),
                .wantsAudio(false),
                .down(.audio(audio1)),
                .down(.audioStatus(.unavailable(unavail))),
                .down(.micStatus(.off)),
                .say(.mic(.off)),
                .close,
            ]),

        // 8. Schema digest mismatch ends immediately and ignores subsequent events.
        recordTrace(
            name: "schema_mismatch_terminal",
            initialWatch: true,
            initialAudio: true,
            events: [
                .down(.open(mismatched)),
                .down(.laneAttached),
                .frame(key1),
            ]),

        // 9. Displaced by another viewer.
        recordTrace(
            name: "ended_displaced",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .down(.ended(.displaced)),
                .say(.leave),
            ]),

        // 10. Daemon refused invalid viewer input.
        recordTrace(
            name: "ended_refused",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.ended(.refused(refused))),
            ]),

        // 11. Delta before initial keyframe on a fresh lane is a protocol fault.
        recordTrace(
            name: "delta_before_first_key",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .frame(delta2),
            ]),

        // 12. Non-Open message before Open ends with beforeOpen.
        recordTrace(
            name: "message_before_open",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.laneAttached)
            ]),

        // 13. Second Open message ends with unexpectedOpen.
        recordTrace(
            name: "second_open_fault",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .down(.open(open)),
            ]),

        // 14. Duplicate LaneAttached ends with unexpectedLaneAttached.
        recordTrace(
            name: "duplicate_lane_attached",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .down(.laneAttached),
            ]),

        // 15. Unconfirmed lane ending ends the session; laneRefused / laneUnattached / decoderFailed / controlEnded.
        recordTrace(
            name: "unconfirmed_lane_ended",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .laneEnded("refused by daemon"),
            ]),

        recordTrace(
            name: "lane_refused_after_open",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneRefused("ECONNREFUSED"),
            ]),

        recordTrace(
            name: "lane_unattached_write_error",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .laneUnattached("broken pipe"),
            ]),

        recordTrace(
            name: "decoder_failed_fatal",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .down(.laneAttached),
                .frame(key1),
                .decoderFailed("hardware decoder unavailable"),
            ]),

        recordTrace(
            name: "control_ended_unexpectedly",
            initialWatch: true,
            initialAudio: false,
            events: [
                .down(.open(open)),
                .laneConnected,
                .controlEnded("eof"),
            ]),

        // 16. Pre-Open say and stray lane events suppressed; pre-Open watch/audio toggles settled into Open's initial sends.
        recordTrace(
            name: "pre_open_wishes_coalesced_and_say_suppressed",
            initialWatch: true,
            initialAudio: false,
            events: [
                .say(.leave),
                .laneConnected,
                .laneRefused("ignored before open"),
                .wantsVideo(false),
                .wantsVideo(false),
                .wantsAudio(true),
                .wantsAudio(true),
                .down(.open(open)),
                .laneConnected,
                .wantsVideo(true),
                .wantsVideo(true),
                .close,
            ]),
    ]
}

@Suite struct SessionTests {
    @Test func canonicalTracesGenerateAndVerifySessionsFixture() throws {
        let traces = try buildCanonicalSessionTraces()
        #expect(traces.count == 20)
        let encoded = SessionTracesEncoder.encode(traces)

        let fixtureURL = fixturesDirectory.appendingPathComponent("sessions.binpb")
        if ProcessInfo.processInfo.environment["SKIFF_WRITE_FIXTURES"] == "1"
            || !FileManager.default.fileExists(atPath: fixtureURL.path)
        {
            try encoded.write(to: fixtureURL, options: .atomic)
        }

        let onDisk = try loadFixture("sessions.binpb")
        #expect(onDisk == encoded, "apple/Fixtures/sessions.binpb is out of date")

        // Verify zero unknown fields recursively using SwiftProtobuf's generated fixture message.
        let decoded = try decodeFixtureProto(Skiff_Fixtures_SessionTraces.self, from: onDisk)
        #expect(!hasUnknownFields(decoded))
        #expect(decoded.traces.count == traces.count)
        for (index, traceProto) in decoded.traces.enumerated() {
            #expect(!hasUnknownFields(traceProto), "trace \(index) has unknown fields")
            #expect(traceProto.name == traces[index].name)
            #expect(traceProto.initialWatch == traces[index].initialWatch)
            #expect(traceProto.initialAudio == traces[index].initialAudio)
            #expect(traceProto.steps.count == traces[index].steps.count)
            for (stepIndex, stepProto) in traceProto.steps.enumerated() {
                #expect(!hasUnknownFields(stepProto), "trace \(index) step \(stepIndex) unknown")
                #expect(!hasUnknownFields(stepProto.event), "event unknown at \(index):\(stepIndex)")
                for actionProto in stepProto.actions {
                    #expect(
                        !hasUnknownFields(actionProto),
                        "action unknown at \(index):\(stepIndex)")
                }
            }
        }
    }

    @Test func decoderLostResyncDrainsStaleDeltasWithTookUntilKeyframe() throws {
        let open = try testOpen()
        var session = Session.begin(watch: true, audio: false)
        #expect(
            session.handle(.down(.open(open))) == [
                .connectLane,
                .send(.watch(.watching(.nothing))),
                .opened(open),
            ])
        #expect(
            session.handle(.laneConnected) == [
                .attachLane(LaneOpening(capability: open.capability, holds: .nothing))
            ])
        #expect(session.expecting == .firstKey)
        #expect(session.handle(.down(.laneAttached)) == [])

        let f1 = try testFrame(1, .key)
        #expect(session.handle(.frame(f1)) == [.decode(f1)])
        #expect(session.handle(.decoded(1)) == [.send(.took(1))])
        #expect(session.expecting == .any(1))

        let f2 = try testFrame(2, .delta)
        #expect(session.handle(.frame(f2)) == [.decode(f2)])
        #expect(
            session.handle(.decoderLost(2)) == [
                .send(.took(2)),
                .send(.watch(.watching(.nothing))),
            ])
        #expect(session.expecting == .resyncKey)

        // Stale deltas must be discarded without decoding while still emitting Up.took.
        for v: UInt32 in [3, 4, 5] {
            let stale = try testFrame(v, .delta)
            #expect(session.handle(.frame(stale)) == [.send(.took(v))])
            #expect(session.expecting == .resyncKey)
        }

        // Recovery keyframe restores normal decoding.
        let f6 = try testFrame(6, .key)
        #expect(session.handle(.frame(f6)) == [.decode(f6)])
        #expect(session.handle(.decoded(6)) == [.send(.took(6))])
        #expect(session.expecting == .any(6))

        let f7 = try testFrame(7, .delta)
        #expect(session.handle(.frame(f7)) == [.decode(f7)])
        #expect(session.handle(.decoded(7)) == [.send(.took(7))])
        #expect(session.expecting == .any(7))

        // A resize can retire wholly unwritten frames. A replacement key advances directly,
        // while a late completion cannot consume its acknowledgement.
        let resized = try testFrame(11, .key)
        #expect(session.handle(.frame(resized)) == [.decode(resized)])
        #expect(session.handle(.decoded(7)).isEmpty)
        #expect(session.decodeInFlight)
        #expect(session.handle(.decoded(11)) == [.send(.took(11))])
        #expect(session.expecting == .any(11))
    }

    @Test func randomizedSessionInvariantsOverThreeHundredRuns() throws {
        var rng = Xorshift(0x3C6E_F372_FE94_F82B)
        var (resyncRecoveries, staleDeltasDrained, reconnects, audioPlayed) = (0, 0, 0, 0)

        for run in 0..<300 {
            let open = try testOpen(capabilityByte: UInt8(run % 251 + 1))
            var watching = rng.once(in: 2)
            var wantsAudio = rng.once(in: 2)
            var session = Session.begin(watch: watching, audio: wantsAudio)

            // Lane connects only after Down.open delivers its Capability.
            let opened = session.handle(.down(.open(open)))
            #expect(opened.first == .connectLane)
            #expect(!opened.contains { if case .attachLane = $0 { true } else { false } })
            #expect(
                session.handle(.laneConnected)
                    == [.attachLane(LaneOpening(capability: open.capability, holds: .nothing))])

            var laneConfirmed = false
            var decodingVersion: UInt32?
            var nextVersion: UInt32 = 1
            var expectedHolds: Holds = .nothing
            var inResync = false

            for _ in 0..<rng.range(10, 50) {
                let roll = rng.below(10)
                if !laneConfirmed && roll == 0 {
                    #expect(session.handle(.down(.laneAttached)) == [])
                    laneConfirmed = true
                } else if let v = decodingVersion, roll < 4 {
                    decodingVersion = nil
                    if rng.once(in: 3) {
                        let actions = session.handle(.decoderLost(v))
                        var want: [Action] = [.send(.took(v))]
                        if watching { want.append(.send(.watch(.watching(.nothing)))) }
                        #expect(actions == want, "run \(run)")
                        expectedHolds = .nothing
                        inResync = true
                        resyncRecoveries += 1
                    } else {
                        #expect(session.handle(.decoded(v)) == [.send(.took(v))])
                        expectedHolds = .through(v)
                        inResync = false
                    }
                } else if decodingVersion == nil, roll < 6 {
                    let coding: Coding
                    if expectedHolds == .nothing && !inResync {
                        coding = .key
                    } else {
                        coding = rng.once(in: 3) ? .key : .delta
                    }
                    let frame = try testFrame(nextVersion, coding)
                    nextVersion &+= 1
                    let actions = session.handle(.frame(frame))
                    if inResync && coding == .delta {
                        #expect(actions == [.send(.took(frame.version))])
                        staleDeltasDrained += 1
                    } else {
                        #expect(actions == [.decode(frame)])
                        decodingVersion = frame.version
                    }
                } else if roll == 6 {
                    let pkt = try testAudioPacket(ptsUs: UInt64(nextVersion) * 10_000)
                    let actions = session.handle(.down(.audio(pkt)))
                    #expect(actions == (wantsAudio ? [.play(pkt)] : []))
                    if wantsAudio { audioPlayed += 1 }
                } else if roll == 7 {
                    wantsAudio.toggle()
                    #expect(session.handle(.wantsAudio(wantsAudio)) == [.send(.audio(wantsAudio ? .on : .off))])
                } else if roll == 8 {
                    watching.toggle()
                    let actions = session.handle(.wantsVideo(watching))
                    #expect(actions == [.send(.watch(watching ? .watching(expectedHolds) : .off))])
                } else if laneConfirmed && decodingVersion == nil {
                    #expect(session.handle(.laneEnded("drop")) == [.connectLane])
                    laneConfirmed = false
                    inResync = false
                    #expect(
                        session.handle(.laneConnected)
                            == [.attachLane(LaneOpening(capability: open.capability, holds: expectedHolds))])
                    reconnects += 1
                }
            }

            #expect(session.handle(.close) == [.end(.closed)])
            #expect(session.ended)
            #expect(session.handle(.down(.laneAttached)) == [])
            #expect(session.handle(.close) == [])
        }

        #expect(resyncRecoveries > 100)
        #expect(staleDeltasDrained > 50)
        #expect(reconnects > 50)
        #expect(audioPlayed > 100)
    }

    @Test func laneEndedWhileDecodingDrainsInFlightFrameBeforeReconnecting() throws {
        let open = try testOpen()
        // 1. Confirmed lane ends during decode -> drains, sends Took(v), then reconnects with Holds.through(v).
        do {
            var session = Session.begin(watch: true, audio: false)
            _ = session.handle(.down(.open(open)))
            _ = session.handle(.laneConnected)
            _ = session.handle(.down(.laneAttached))
            let f1 = try testFrame(1, .key)
            #expect(session.handle(.frame(f1)) == [.decode(f1)])
            #expect(session.handle(.laneEnded("reset during decode")) == [])
            #expect(
                session.handle(.decoded(1)) == [
                    .send(.took(1)),
                    .connectLane,
                ])
            #expect(
                session.handle(.laneConnected) == [
                    .attachLane(LaneOpening(capability: open.capability, holds: .through(1)))
                ])
        }

        // 2. Confirmed lane ends during decode and decoder reports lost -> reconnects with Holds.nothing.
        do {
            var session = Session.begin(watch: true, audio: false)
            _ = session.handle(.down(.open(open)))
            _ = session.handle(.laneConnected)
            _ = session.handle(.down(.laneAttached))
            let f1 = try testFrame(1, .key)
            _ = session.handle(.frame(f1))
            #expect(session.handle(.laneEnded("reset")) == [])
            #expect(
                session.handle(.decoderLost(1)) == [
                    .send(.took(1)),
                    .send(.watch(.watching(.nothing))),
                    .connectLane,
                ])
            #expect(
                session.handle(.laneConnected) == [
                    .attachLane(LaneOpening(capability: open.capability, holds: .nothing))
                ])
        }

        // 3. Unconfirmed lane ending while decoding terminates immediately with .laneEnded.
        do {
            var session = Session.begin(watch: true, audio: false)
            _ = session.handle(.down(.open(open)))
            _ = session.handle(.laneConnected)
            let f1 = try testFrame(1, .key)
            _ = session.handle(.frame(f1))
            #expect(session.handle(.laneEnded("unconfirmed reset")) == [.end(.laneEnded("unconfirmed reset"))])
            #expect(session.ended)
        }
    }
}
