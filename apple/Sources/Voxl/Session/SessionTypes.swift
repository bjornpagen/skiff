import VoxlWire

/// What video frame coding the session currently expects from the lane.
///
/// The wire `Holds` value is derived directly from this state so recovery and
/// keyframe invariants cannot drift apart.
public enum Expecting: Equatable, Hashable, Sendable {
    /// A fresh lane opened with `Holds.nothing`: a delta here is a protocol fault.
    case firstKey
    /// Mid-lane recovery after `decoderLost` emitted `Watch(Holds.nothing)`:
    /// stale in-flight delta frames are discarded while still sending `Up.took(v)`
    /// until a recovery keyframe arrives.
    case resyncKey
    /// Cleanly holding the decoded stream through this frame version.
    case any(UInt64)

    /// The `Holds` value matching this expectation.
    public var holds: Holds {
        switch self {
        case .firstKey, .resyncKey: .nothing
        case .any(let version): .through(UInt32(truncatingIfNeeded: version))
        }
    }
}

/// Inputs to the pure `Session` state machine (1-to-1 with `voxl.fixtures.SessionEvent`).
public enum Event: Equatable, Sendable {
    case down(Down)
    case controlEnded(String)
    case laneConnected
    case laneRefused(String)
    case laneUnattached(String)
    case frame(Frame)
    case laneEnded(String)
    case decoded(UInt32)
    case decoderLost(UInt32)
    case decoderFailed(String)
    case say(Up)
    case wantsVideo(Bool)
    case wantsAudio(Bool)
    case close
}

/// Outputs emitted by the pure `Session` state machine (1-to-1 with `voxl.fixtures.SessionAction`).
public enum Action: Equatable, Sendable {
    case connectLane
    case attachLane(LaneOpening)
    case send(Up)
    case decode(Frame)
    case play(AudioPacket)
    case audioStatus(AudioStatus)
    case micStatus(AudioStatus)
    case cursor(Cursor)
    case selection(Selection)
    case link(Link)
    case end(End)
}
