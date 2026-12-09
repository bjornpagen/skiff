/// Internal lane confirmation and decoding state inside `Session`.
enum LaneStanding: Equatable, Sendable {
    case unconfirmed
    case attached
}

enum SessionLaneState: Equatable, Sendable {
    /// Waiting for a new lane connection from the transport.
    case asking
    /// Lane is open and `LaneOpening` was sent; decoder is idle.
    case open(standing: LaneStanding)
    /// Lane is open and the video decoder is decoding `version`.
    case decoding(standing: LaneStanding, version: UInt32)
    /// Confirmed lane ended while the video decoder was still decoding `version`; reconnects
    /// once `decoded(version)` or `decoderLost(version)` completes.
    case drainingDecoding(version: UInt32)

    func confirmed() throws(End) -> SessionLaneState {
        switch self {
        case .open(standing: .unconfirmed):
            .open(standing: .attached)
        case .decoding(standing: .unconfirmed, version: let version):
            .decoding(standing: .attached, version: version)
        case .asking, .open(standing: .attached), .decoding(standing: .attached, _),
            .drainingDecoding:
            throw .unexpectedLaneAttached
        }
    }
}
