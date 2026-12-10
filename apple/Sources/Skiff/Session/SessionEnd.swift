import SkiffWire

/// Why a viewer session ended.
public enum End: Error, Equatable, Hashable, Sendable, CustomStringConvertible {
    /// The viewer closed the session.
    case closed
    /// Another viewer took the daemon's seat: never retried automatically.
    case displaced
    /// The daemon refused a control message the viewer sent.
    case refused(String)
    /// `Open.schema` did not match `SchemaDigest.current`: never retried automatically.
    case mismatch
    /// The control byte stream ended unexpectedly.
    case controlEnded(String)
    /// The control byte stream violated wire framing or schema validation.
    case controlMalformed(ProtocolError)
    /// Opening a lane connection failed.
    case laneRefused(String)
    /// Writing `LaneOpening` on a newly connected lane failed.
    case laneUnattached(String)
    /// A lane ended before the daemon confirmed it with `Down.laneAttached`.
    case laneEnded(String)
    /// The lane byte stream violated wire framing or schema validation.
    case laneMalformed(ProtocolError)
    /// A control message arrived before the required initial `Down.open`.
    case beforeOpen
    /// A second `Down.open` arrived after the session was already open.
    case unexpectedOpen
    /// `Down.laneAttached` arrived when no unconfirmed lane awaited confirmation.
    case unexpectedLaneAttached
    /// A delta frame arrived on a fresh lane before its initial keyframe.
    case deltaBeforeKeyframe
    /// The video decoder failed irrecoverably.
    case decoder(String)

    /// Stable machine-readable tag recorded in `apple/Fixtures/sessions.binpb`.
    public var code: String {
        switch self {
        case .closed: "closed"
        case .displaced: "displaced"
        case .refused(let detail): "refused:\(detail)"
        case .mismatch: "mismatch"
        case .controlEnded(let detail): "control_ended:\(detail)"
        case .controlMalformed(let error): "control_malformed:\(error)"
        case .laneRefused(let detail): "lane_refused:\(detail)"
        case .laneUnattached(let detail): "lane_unattached:\(detail)"
        case .laneEnded(let detail): "lane_ended:\(detail)"
        case .laneMalformed(let error): "lane_malformed:\(error)"
        case .beforeOpen: "before_open"
        case .unexpectedOpen: "unexpected_open"
        case .unexpectedLaneAttached: "unexpected_lane_attached"
        case .deltaBeforeKeyframe: "delta_before_keyframe"
        case .decoder(let detail): "decoder:\(detail)"
        }
    }

    /// Whether starting a fresh session may recover from this end.
    ///
    /// Displacement, schema mismatch, protocol refusals, and decoder faults are never
    /// retried automatically.
    public var isRetryable: Bool {
        switch self {
        case .closed, .controlEnded, .laneRefused, .laneUnattached, .laneEnded:
            true
        case .displaced, .refused, .mismatch, .controlMalformed, .laneMalformed,
            .beforeOpen, .unexpectedOpen, .unexpectedLaneAttached, .deltaBeforeKeyframe, .decoder:
            false
        }
    }

    public var description: String {
        switch self {
        case .closed: "the viewer closed the session"
        case .displaced: "another viewer took over the desktop"
        case .refused(let detail): "the desktop refused input: \(detail)"
        case .mismatch: "this viewer and the desktop speak different protocol schemas"
        case .controlEnded(let how): "the control stream ended (\(how))"
        case .controlMalformed(let error): "the control stream is broken: \(error)"
        case .laneRefused(let why): "the lane could not be opened: \(why)"
        case .laneUnattached(let why): "the lane opening could not be sent: \(why)"
        case .laneEnded(let why): "the lane ended before attachment: \(why)"
        case .laneMalformed(let error): "the lane is broken: \(error)"
        case .beforeOpen: "the desktop sent a control message before Open"
        case .unexpectedOpen: "the desktop sent a second Open"
        case .unexpectedLaneAttached: "the desktop sent an unexpected LaneAttached"
        case .deltaBeforeKeyframe: "a delta frame arrived before the first keyframe"
        case .decoder(let why): "the video decoder failed: \(why)"
        }
    }
}
