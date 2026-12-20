import SkiffWire

// Map Swift payloads to the Rust policy's input alphabet. No network input
// is interpreted as a raw enum tag or an address.
extension Event {
    func signal(held: UInt32?, watching: Bool, audio: Bool) -> ViewerSignal {
        switch self {
        case .down(let message):
            switch message {
            case .open(let open): open.schema.isCurrent ? .open : .wrongSchema
            case .laneAttached: .confirm
            case .ended: .endedByPeer
            case .cursor, .selection, .openTarget, .audio, .audioStatus, .micStatus: .down
            }
        case .controlEnded, .decoderFailed, .close: .stop
        case .laneConnected: .connected
        case .laneRefused: .refused
        case .laneUnattached: .unattached
        case .laneEnded: .laneEnded
        case .frame(let frame): frame.coding == .key ? .key : .delta
        case .decoded(let v): held == v ? .decoded : .stale
        case .decoderLost(let v): held == v ? .lost : .stale
        case .say: .say
        case .wantsVideo(let on): watching == on ? .stale : .videoChanged
        case .wantsAudio(let on): audio == on ? .stale : .audioChanged
        }
    }

    func terminal(_ effect: ViewerEffect) -> End {
        switch effect {
        case .mismatch: return .mismatch
        case .beforeOpen: return .beforeOpen
        case .duplicateOpen: return .unexpectedOpen
        case .badConfirmation: return .unexpectedLaneAttached
        case .earlyDelta: return .deltaBeforeKeyframe
        default: break
        }
        switch self {
        case .controlEnded(let why): return .controlEnded(why)
        case .laneRefused(let why): return .laneRefused(why)
        case .laneUnattached(let why): return .laneUnattached(why)
        case .laneEnded(let why): return .laneEnded(why)
        case .decoderFailed(let why): return .decoder(why)
        case .down(.ended(.displaced)): return .displaced
        case .down(.ended(.refused(let failure))): return .refused(failure.detail)
        case .close: return .closed
        default: return .controlEnded("invalid session transition")
        }
    }

    func forwarded(audio: Bool) -> [Action] {
        switch self {
        case .say(let up): [.send(up)]
        case .down(.cursor(let cursor)): [.cursor(cursor)]
        case .down(.selection(let selection)): [.selection(selection)]
        case .down(.openTarget(let target)): [.openTarget(target)]
        case .down(.audio(let packet)): audio ? [.play(packet)] : []
        case .down(.audioStatus(let status)): [.audioStatus(status)]
        case .down(.micStatus(let status)): [.micStatus(status)]
        default: []
        }
    }
}
