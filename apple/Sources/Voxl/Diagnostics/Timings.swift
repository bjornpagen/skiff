// How long an input takes to be answered by a picture, taken apart into the stretches a
// viewer can tell: a diagnostic a host may turn on, which nothing in a session depends on.
// It reads no clock: whoever feeds it says when each thing happened, in seconds on the
// clock the system stamps its input events with.
//
// An input the screen said (a key going down, a pointer's button going down, text from a
// keyboard on the screen) is followed through four moments: the screen said it; its bytes were written on the control stream;
// the lane next brought bytes; the next picture was shown. The first picture after an input
// is taken for its answer, which it is on a desktop that was at rest and may not be on one
// that was already changing: the wire does not say which input a picture answers.

/// What is being timed.
public struct Timings: Sendable {
    /// What kind of input one was.
    public enum Kind: CaseIterable, Sendable {
        /// A hardware keyboard's key going down.
        case key
        /// A pointer's button going down: a mouse's, or a finger's tap.
        case pointer
        /// Text from a keyboard on the screen, which comes with no event of its own: its
        /// event's time is the moment the screen was handed the text.
        case typed
    }

    /// One input's moments, in the order they came.
    public struct Sample: Equatable, Sendable {
        public let kind: Kind
        /// The system's own time for the event.
        public let event: Double
        /// The screen was handed the event, and said it.
        public let said: Double
        /// Its bytes were written on the control stream.
        public let written: Double
        /// The lane next brought bytes.
        public let arrived: Double
        /// The next picture was shown.
        public let shown: Double
        /// How long that picture's update was in the daemon's pipe, as the daemon said.
        public let pipe: PipeTime

        /// The stretches between the moments, in seconds: the system delivering the event,
        /// the viewer writing it, everything beyond the viewer until something comes back,
        /// and the viewer decoding and showing that.
        public var stretches: [Double] {
            [said - event, written - said, arrived - written, shown - arrived]
        }
    }

    private struct Said: Sendable {
        let kind: Kind
        let event: Double
        let said: Double
        let bytes: [UInt8]
    }

    private struct Written: Sendable {
        let was: Said
        let written: Double
    }

    private struct Arrived: Sendable {
        let was: Written
        let arrived: Double
    }

    /// The inputs said and not yet written, in the order said, which is the order the
    /// session writes them in.
    private var said: [Said] = []
    private var written: [Written] = []
    private var arrived: [Arrived] = []

    public init() {}

    /// The screen said an input, as `bytes` on the control stream, at `at`; the system's
    /// time for its event was `event`.
    public mutating func said(_ kind: Kind, event: Double, at: Double, as bytes: [UInt8]) {
        said.append(Said(kind: kind, event: event, said: at, bytes: bytes))
    }

    /// `bytes` were written on the control stream, whole, at `at`: the oldest input said
    /// and not yet written, if they are its bytes.
    public mutating func wrote(_ bytes: [UInt8], at: Double) {
        guard let first = said.first, first.bytes == bytes else { return }
        said.removeFirst()
        written.append(Written(was: first, written: at))
    }

    /// The lane brought bytes at `at`.
    public mutating func arrived(at: Double) {
        arrived += written.map { Arrived(was: $0, arrived: at) }
        written = []
    }

    /// A picture was shown at `at`: every input written before the lane last brought bytes
    /// has its answer.
    public mutating func showed(pipe: PipeTime, at: Double) -> [Sample] {
        defer { arrived = [] }
        return arrived.map {
            Sample(
                kind: $0.was.was.kind, event: $0.was.was.event, said: $0.was.was.said,
                written: $0.was.written, arrived: $0.arrived, shown: at, pipe: pipe)
        }
    }

    /// The least, the middle and the most of some durations: how far apart they lie.
    public struct Spread: Equatable, Sendable {
        public let least: Double
        public let median: Double
        public let most: Double

        /// None for no durations.
        public init?(of durations: [Double]) {
            let sorted = durations.sorted()
            guard let least = sorted.first, let most = sorted.last else { return nil }
            self.least = least
            self.most = most
            median = sorted[sorted.count / 2]
        }
    }
}
