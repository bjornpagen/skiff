import Foundation
import SkiffWire

/// Tracks input-to-picture latency stretches and per-coding video decode histograms.
///
/// Reads no clock directly; callers supply monotonic event and observation timestamps in seconds.
public struct Timings: Sendable {
    public enum Kind: CaseIterable, Sendable {
        case key
        case pointer
        case typed
        case scroll
    }

    public struct Sample: Equatable, Sendable {
        public let kind: Kind
        public let event: Double
        public let said: Double
        public let written: Double
        public let arrived: Double
        public let shown: Double
        /// Daemon capture-to-lane-send duration in microseconds (`Frame.pipeUs`).
        public let pipeUs: UInt32

        public var stretches: [Double] {
            [said - event, written - said, arrived - written, shown - arrived]
        }

        /// Daemon pipe duration in seconds.
        public var pipeSeconds: Double {
            Double(pipeUs) / 1_000_000.0
        }
    }

    private struct Said: Sendable {
        let kind: Kind
        let event: Double
        let said: Double
        let bytes: Data
    }

    private struct Written: Sendable {
        let was: Said
        let written: Double
    }

    private struct Arrived: Sendable {
        let was: Written
        let arrived: Double
    }

    private var said: [Said] = []
    private var written: [Written] = []
    private var arrived: [Arrived] = []
    private var keys = Histogram()
    private var deltas = Histogram()

    public init() {}

    public mutating func decoded(_ coding: Coding, handed: Double, at: Double) {
        switch coding {
        case .key: keys.add(seconds: at - handed)
        case .delta: deltas.add(seconds: at - handed)
        }
    }

    public func decodes(_ coding: Coding) -> Histogram {
        switch coding {
        case .key: keys
        case .delta: deltas
        }
    }

    public mutating func said(_ kind: Kind, event: Double, at: Double, as bytes: Data) {
        said.append(Said(kind: kind, event: event, said: at, bytes: bytes))
    }

    public mutating func wrote(_ bytes: Data, at: Double) {
        guard let first = said.first, first.bytes == bytes else { return }
        said.removeFirst()
        written.append(Written(was: first, written: at))
    }

    public mutating func arrived(at: Double) {
        arrived += written.map { Arrived(was: $0, arrived: at) }
        written = []
    }

    public mutating func showed(pipeUs: UInt32, at: Double) -> [Sample] {
        defer { arrived = [] }
        return arrived.map {
            Sample(
                kind: $0.was.was.kind,
                event: $0.was.was.event,
                said: $0.was.was.said,
                written: $0.was.written,
                arrived: $0.arrived,
                shown: at,
                pipeUs: pipeUs)
        }
    }

    /// 4-bit log-linear microsecond histogram matching the daemon's `src/histogram.rs`.
    public struct Histogram: Equatable, Sendable {
        static let bits = 4
        private static let steps = UInt64(1) << bits
        private static let buckets = (UInt64.bitWidth - bits + 1) << bits

        private var counts = [UInt64](repeating: 0, count: Histogram.buckets)
        public private(set) var count: UInt64 = 0
        public private(set) var least: UInt64?
        public private(set) var most: UInt64?

        public init() {}

        static func bucket(_ micros: UInt64) -> Int {
            let place = UInt64.bitWidth - 1 - (micros | 1).leadingZeroBitCount
            let shift = max(0, place - bits)
            return (shift << bits) + Int(micros >> UInt64(shift))
        }

        static func least(of index: Int) -> UInt64 {
            let (octave, step) = (UInt64(index) >> UInt64(bits), UInt64(index) & (steps - 1))
            return octave == 0 ? step : (steps + step) << (octave - 1)
        }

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

        public func within(_ share: UInt64, in inAll: UInt64) -> UInt64? {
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

    public struct Spread: Equatable, Sendable {
        public let least: Double
        public let median: Double
        public let most: Double

        public init?(of durations: [Double]) {
            let sorted = durations.sorted()
            guard let least = sorted.first, let most = sorted.last else { return nil }
            self.least = least
            self.most = most
            median = sorted[sorted.count / 2]
        }
    }
}
