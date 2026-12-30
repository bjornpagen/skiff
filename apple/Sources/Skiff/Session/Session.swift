import SkiffWire

/// Value-semantic adapter for the shared Rust session machine. Only tags cross
/// the native boundary. Swift retains the capability and in-flight frame IDs.
public struct Session: Equatable, Sendable {
    private var phase: ViewerPhase = .waiting
    private var capability: Capability?
    private var held: UInt32?
    private var watching: Bool
    private var wantsAudio: Bool
    public private(set) var expecting: Expecting?

    private init(watch: Bool, audio: Bool) {
        watching = watch
        wantsAudio = audio
    }

    public static func begin(watch: Bool, audio: Bool) -> Session {
        Session(watch: watch, audio: audio)
    }

    public var ended: Bool { phase == .ended }
    public var readyForLaneFrame: Bool { phase == .unconfirmed || phase == .ready }
    var decodeInFlight: Bool { held != nil }

    private mutating func finish(_ end: End) -> [Action] {
        phase = .ended
        capability = nil
        held = nil
        expecting = nil
        return [.end(end)]
    }

    public mutating func handle(_ event: Event) -> [Action] {
        guard !ended else { return [] }
        let expectation: ViewerExpectation = switch expecting {
        case nil, .firstKey: .first
        case .resyncKey: .resync
        case .any: .through
        }
        let signal = event.signal(held: held, watching: watching, audio: wantsAudio)
        let word = ViewerPolicy.step(phase, expectation, signal)
        guard let next = ViewerPhase(rawValue: word & 15),
              let expected = ViewerExpectation(rawValue: (word >> 4) & 15),
              let effect = ViewerEffect(rawValue: (word >> 8) & 255)
        else { return finish(.controlEnded("invalid session transition")) }
        if next == .ended { return finish(event.terminal(effect)) }
        phase = next
        let previous = held
        if phase != .waiting {
            switch expected {
            case .first: expecting = .firstKey
            case .resync: expecting = .resyncKey
            case .through:
                if case .decoded(let version) = event, signal == .decoded {
                    expecting = .any(version)
                }
            }
        }
        if phase != .busy && phase != .unconfirmedBusy && phase != .draining {
            held = nil
        }

        switch event {
        case .down(.open(let open)): capability = open.capability
        case .wantsVideo(let on): watching = on
        case .wantsAudio(let on): wantsAudio = on
        default: break
        }

        var actions: [Action] = []
        var commands = word >> 16
        while commands != 0 {
            guard let command = ViewerCommand(rawValue: commands & 15) else {
                return finish(.controlEnded("invalid session command"))
            }
            commands >>= 4
            switch command {
            case .done: return actions
            case .connect: actions.append(.connectLane)
            case .attach:
                guard let capability, let expecting else {
                    return finish(.controlEnded("missing lane opening"))
                }
                actions.append(.attachLane(LaneOpening(capability: capability, holds: expecting.holds)))
            case .decode:
                guard case .frame(let frame) = event else {
                    return finish(.controlEnded("missing frame"))
                }
                held = frame.version
                actions.append(.decode(frame))
            case .take:
                if case .frame(let frame) = event {
                    actions.append(.send(.took(frame.version)))
                } else if let previous {
                    actions.append(.send(.took(previous)))
                } else {
                    return finish(.controlEnded("missing frame version"))
                }
            case .watch, .ifWatching:
                if command == .ifWatching && !watching { continue }
                guard let expecting else { return finish(.controlEnded("missing watch state")) }
                actions.append(.send(.watch(watching ? .watching(expecting.holds) : .off)))
            case .audio, .ifListening:
                if command == .ifListening && !wantsAudio { continue }
                actions.append(.send(.audio(wantsAudio ? .on : .off)))
            case .opened:
                guard case .down(.open(let open)) = event else {
                    return finish(.controlEnded("missing opening"))
                }
                actions.append(.opened(open))
            case .forward: actions.append(contentsOf: event.forwarded(audio: wantsAudio))
            }
        }
        return actions
    }
}
