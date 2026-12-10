import SkiffWire

/// Pure viewer session state machine: decoded events in, ordered actions out.
///
/// No I/O, no framing, no tasks, and no clocks live here. The same state machine is
/// exercised directly by `Driver` and shared via `apple/Fixtures/sessions.binpb`.
public struct Session: Equatable, Sendable {
    private enum Unkeyed: Equatable, Sendable {
        case asking
        case connected
    }

    private enum State: Equatable, Sendable {
        case unkeyed(Unkeyed)
        case keyed(capability: Capability, expecting: Expecting, lane: SessionLaneState)
        case ended
    }

    private var state: State
    private var watching: Bool
    private var wantsAudio: Bool

    private init(watch: Bool, audio: Bool) {
        state = .unkeyed(.asking)
        watching = watch
        wantsAudio = audio
    }

    /// Starts a new session.
    ///
    /// Asks for the lane immediately; nothing is written on the control stream until
    /// `Down.open` arrives and its `SchemaDigest` is verified.
    public static func begin(watch: Bool, audio: Bool) -> (Session, [Action]) {
        (Session(watch: watch, audio: audio), [.connectLane])
    }

    public var ended: Bool {
        if case .ended = state { true } else { false }
    }

    public var expecting: Expecting? {
        if case .keyed(_, let expecting, _) = state { expecting } else { nil }
    }

    public var readyForLaneFrame: Bool {
        if case .keyed(_, _, .open) = state { true } else { false }
    }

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
        case .down(let message):
            try handleDown(message, &actions)

        case .controlEnded(let detail):
            throw .controlEnded(detail)

        case .laneConnected:
            handleLaneConnected(&actions)

        case .laneRefused(let detail):
            switch state {
            case .unkeyed(.asking), .keyed(_, _, .asking):
                throw .laneRefused(detail)
            case .unkeyed(.connected), .keyed(_, _, .open), .keyed(_, _, .decoding),
                .keyed(_, _, .drainingDecoding), .ended:
                break
            }

        case .laneUnattached(let detail):
            switch state {
            case .keyed(_, _, .open), .keyed(_, _, .decoding):
                throw .laneUnattached(detail)
            case .unkeyed, .keyed(_, _, .asking), .keyed(_, _, .drainingDecoding), .ended:
                break
            }

        case .frame(let frame):
            try handleFrame(frame, &actions)

        case .laneEnded(let detail):
            try handleLaneEnded(detail, &actions)

        case .decoded(let version):
            switch state {
            case .keyed(let cap, _, .decoding(let standing, version: let expected))
                where version == expected:
                state = .keyed(
                    capability: cap,
                    expecting: .any(version),
                    lane: .open(standing: standing))
                actions.append(.send(.took(Took(version: version))))
            case .keyed(let cap, _, .drainingDecoding(version: let expected))
                where version == expected:
                state = .keyed(
                    capability: cap,
                    expecting: .any(version),
                    lane: .asking)
                actions.append(.send(.took(Took(version: version))))
                actions.append(.connectLane)
            default:
                break
            }

        case .decoderLost(let version):
            switch state {
            case .keyed(let cap, _, .decoding(let standing, version: let expected))
                where version == expected:
                state = .keyed(
                    capability: cap,
                    expecting: .resyncKey,
                    lane: .open(standing: standing))
                actions.append(.send(.took(Took(version: version))))
                if watching {
                    actions.append(.send(.watch(Watch(holds: .nothing))))
                }
            case .keyed(let cap, _, .drainingDecoding(version: let expected))
                where version == expected:
                state = .keyed(
                    capability: cap,
                    expecting: .firstKey,
                    lane: .asking)
                actions.append(.send(.took(Took(version: version))))
                if watching {
                    actions.append(.send(.watch(Watch(holds: .nothing))))
                }
                actions.append(.connectLane)
            default:
                break
            }

        case .decoderFailed(let detail):
            throw .decoder(detail)

        case .say(let up):
            guard case .keyed = state else { return }
            actions.append(.send(up))

        case .wantsVideo(let on):
            guard watching != on else { return }
            watching = on
            guard case .keyed(_, let expecting, _) = state else { return }
            actions.append(.send(on ? .watch(Watch(holds: expecting.holds)) : .unwatch))

        case .wantsAudio(let on):
            guard wantsAudio != on else { return }
            wantsAudio = on
            guard case .keyed = state else { return }
            actions.append(.send(.audio(on ? .on : .off)))

        case .close:
            throw .closed
        }
    }

    private mutating func handleDown(_ message: Down, _ actions: inout [Action]) throws(End) {
        switch (state, message) {
        case (.ended, _):
            break
        case (.unkeyed(let unkeyed), .open(let open)):
            guard open.schema.isCurrent else { throw .mismatch }
            let lane: SessionLaneState
            switch unkeyed {
            case .asking:
                lane = .asking
            case .connected:
                lane = .open(standing: .unconfirmed)
                actions.append(.attachLane(LaneOpening(capability: open.capability, holds: .nothing)))
            }
            state = .keyed(capability: open.capability, expecting: .firstKey, lane: lane)
            if watching {
                actions.append(.send(.watch(Watch(holds: .nothing))))
            }
            if wantsAudio {
                actions.append(.send(.audio(.on)))
            }
            actions.append(.opened(open))
        case (.unkeyed, _):
            throw .beforeOpen
        case (.keyed, .open):
            throw .unexpectedOpen
        case (.keyed(let cap, let expecting, let lane), .laneAttached):
            state = .keyed(capability: cap, expecting: expecting, lane: try lane.confirmed())
        case (.keyed, .cursor(let cursor)):
            actions.append(.cursor(cursor))
        case (.keyed, .selection(let selection)):
            actions.append(.selection(selection))
        case (.keyed, .link(let link)):
            actions.append(.link(link))
        case (.keyed, .ended(.displaced)):
            throw .displaced
        case (.keyed, .ended(.refused(let failure))):
            throw .refused(failure.detail)
        case (.keyed, .audio(let packet)):
            if wantsAudio { actions.append(.play(packet)) }
        case (.keyed, .audioStatus(let status)):
            actions.append(.audioStatus(status))
        case (.keyed, .micStatus(let status)):
            actions.append(.micStatus(status))
        }
    }

    private mutating func handleLaneConnected(_ actions: inout [Action]) {
        switch state {
        case .unkeyed(.asking):
            state = .unkeyed(.connected)
        case .keyed(let cap, let expecting, .asking):
            state = .keyed(
                capability: cap,
                expecting: expecting,
                lane: .open(standing: .unconfirmed))
            actions.append(.attachLane(LaneOpening(capability: cap, holds: expecting.holds)))
        case .unkeyed(.connected), .keyed(_, _, .open), .keyed(_, _, .decoding),
            .keyed(_, _, .drainingDecoding), .ended:
            break
        }
    }

    private mutating func handleFrame(_ frame: Frame, _ actions: inout [Action]) throws(End) {
        guard case .keyed(let cap, let expecting, .open(let standing)) = state else { return }
        switch (expecting, frame.coding) {
        case (.firstKey, .delta):
            throw .deltaBeforeKeyframe
        case (.resyncKey, .delta):
            actions.append(.send(.took(Took(version: frame.version))))
        case (.firstKey, .key), (.resyncKey, .key), (.any, .key), (.any, .delta):
            state = .keyed(
                capability: cap,
                expecting: expecting,
                lane: .decoding(standing: standing, version: frame.version))
            actions.append(.decode(frame))
        }
    }

    private mutating func handleLaneEnded(_ detail: String, _ actions: inout [Action]) throws(End) {
        guard case .keyed(let cap, let expecting, let lane) = state else { return }
        switch lane {
        case .open(standing: .unconfirmed), .decoding(standing: .unconfirmed, _):
            throw .laneEnded(detail)
        case .open(standing: .attached):
            let nextExpecting: Expecting = expecting == .resyncKey ? .firstKey : expecting
            state = .keyed(capability: cap, expecting: nextExpecting, lane: .asking)
            actions.append(.connectLane)
        case .decoding(standing: .attached, version: let version):
            state = .keyed(
                capability: cap,
                expecting: expecting,
                lane: .drainingDecoding(version: version))
        case .asking, .drainingDecoding:
            break
        }
    }
}
