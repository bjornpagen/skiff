// How long an input takes to be answered by a picture, taken apart into the stretches a
// viewer can tell: a diagnostic a host may turn on, which nothing in a session depends on.
// It reads no clock: whoever feeds it says when each thing happened, in seconds on the
// clock the system stamps its input events with.
//
// An input the screen said (a key going down, a pointer's button going down, text from a
// keyboard on the screen, a scroll) is followed through four moments: the screen said it; its bytes were written on the control stream;
// the lane next brought bytes; the next picture was shown. The first picture after an input
// is taken for its answer, which it is on a desktop that was at rest and may not be on one
// that was already changing: the wire does not say which input a picture answers.
//
// Beside the inputs, it keeps how long the decoder took over each update it showed, from
// its being handed the update to its picture handed on (the session's `decoded`), as a
// distribution: the part of a picture's way that is the viewer's own.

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
        /// A scroll: two fingers on a trackpad, a mouse's wheel, or fingers panning the
        /// screen, each of whose moves is said as it is recognised, with no event time the
        /// screen can read: its event's time is the moment the screen was handed the move.
        case scroll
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
    /// The decoder's time over each update it showed: a keyframe's, and the rest's.
    private var keys = Histogram()
    private var deltas = Histogram()

    public init() {}

    /// The decoder was handed an update coded as `coding` at `handed`, and its picture was
    /// handed on at `at`.
    public mutating func decoded(_ coding: Coding, handed: Double, at: Double) {
        switch coding {
        case .key: keys.add(seconds: at - handed)
        case .delta: deltas.add(seconds: at - handed)
        }
    }

    /// How long the decoder took over each update coded as `coding` it showed.
    public func decodes(_ coding: Coding) -> Histogram {
        switch coding {
        case .key: keys
        case .delta: deltas
        }
    }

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

    /// Durations as a distribution, as the daemon's `voxl stats` keeps its times
    /// (src/histogram.rs): each is counted in the bucket of its whole microseconds' leading
    /// bits, so a bucket is never wider than a sixteenth of the times in it, and keeping and
    /// reading it costs the same however many were counted. The least and the most are kept
    /// as they were.
    public struct Histogram: Equatable, Sendable {
        /// The bits of a time, below its leading one, that pick its bucket: a bucket is at
        /// most 2^-bits of its times wide.
        ///
        /// @limitKind derived
        /// @evidence the daemon's own (`BITS` in src/histogram.rs, which says why 4), so a
        /// time read here and one read in `voxl stats` fall in buckets of one scale
        static let bits = 4
        /// The buckets an octave has, and the times under it that each have their own.
        private static let steps = UInt64(1) << bits
        /// Every bucket: `steps` for the times under `steps`, and `steps` for each of the
        /// 64 - `bits` octaves from there to `UInt64.max`.
        private static let buckets = (UInt64.bitWidth - bits + 1) << bits

        private var counts = [UInt64](repeating: 0, count: Histogram.buckets)
        /// How many durations were counted.
        public private(set) var count: UInt64 = 0
        /// The least and the most counted, in microseconds; none of none.
        public private(set) var least: UInt64?
        public private(set) var most: UInt64?

        public init() {}

        /// The bucket of a time of `micros`.
        static func bucket(_ micros: UInt64) -> Int {
            // How far its leading bits are shifted down: none under two octaves of steps.
            let place = UInt64.bitWidth - 1 - (micros | 1).leadingZeroBitCount
            let shift = max(0, place - bits)
            return (shift << bits) + Int(micros >> UInt64(shift))
        }

        /// The least time of bucket `index`, in microseconds.
        static func least(of index: Int) -> UInt64 {
            let (octave, step) = (UInt64(index) >> UInt64(bits), UInt64(index) & (steps - 1))
            return octave == 0 ? step : (steps + step) << (octave - 1)
        }

        /// A duration of `seconds` counted, in whole microseconds: one under a microsecond
        /// as 0, and one past `UInt64.max` of them as that, as the daemon counts a time.
        public mutating func add(seconds: Double) {
            let micros = seconds * 1_000_000
            add(micros: micros >= 0x1p64 ? .max : micros >= 1 ? UInt64(micros) : 0)
        }

        mutating func add(micros: UInt64) {
            counts[Histogram.bucket(micros)] += 1
            count += 1
            least = min(least ?? micros, micros)
            most = max(most ?? micros, micros)
        }

        /// The least time, in microseconds, of the bucket that holds the time `share` in
        /// every `inAll` of them are within: of `n` times in order, the one at place
        /// `ceil(n * share / inAll)`, counted from 1. None of no times.
        public func within(_ share: UInt64, in inAll: UInt64) -> UInt64? {
            // ceil(n * share / inAll), which `n * share` alone could overflow.
            let (whole, part) = count.quotientAndRemainder(dividingBy: inAll)
            let place = whole * share + (part * share + inAll - 1) / inAll
            var before: UInt64 = 0
            for (index, n) in counts.enumerated() where n > 0 {
                before += n
                if before >= place { return Histogram.least(of: index) }
            }
            return nil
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
