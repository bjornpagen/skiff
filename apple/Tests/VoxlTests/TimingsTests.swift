// The timings a host may turn on: fed moments on a clock that is the test's, never the
// system's.
import Testing

@testable import Voxl

@Suite struct TheTimings {
    /// Over generated runs of inputs said, writes (of an input's bytes and of others),
    /// lane bytes and pictures, at moments that only go forward: every input whose bytes
    /// were written, then followed by lane bytes, then by a picture, comes out once, in the
    /// order said, with its own event's time and its moments in order; one still short of
    /// any of the three does not come out; and a write of bytes that are no input's
    /// changes nothing.
    @Test func eachInputComesOutOnceWithItsMomentsInOrder() {
        var rng = Xorshift(0x2545_F491_4F6C_DD1D)
        var (out, others) = (0, 0)
        for _ in 0..<200 {
            var timings = Timings()
            var now = 0.0
            // The inputs said and not written; written and no lane bytes since; and with
            // lane bytes since and no picture: each by its event's time.
            var (said, written, arrived) = ([(Double, [UInt8])](), [Double](), [Double]())
            var expected: [Double] = []
            var got: [Timings.Sample] = []
            for step in 0..<rng.range(1, 80) {
                now += Double(rng.below(50)) / 1000
                switch rng.below(5) {
                case 0:
                    let (event, bytes) = (now - Double(rng.below(20)) / 1000, [UInt8(step % 251)] + rng.bytes(3))
                    timings.said(rng.pick(Timings.Kind.allCases), event: event, at: now, as: bytes)
                    said.append((event, bytes))
                case 1:
                    guard let first = said.first else { continue }
                    timings.wrote(first.1, at: now)
                    said.removeFirst()
                    written.append(first.0)
                case 2:
                    // Bytes that are not the oldest unwritten input's.
                    timings.wrote([251] + rng.bytes(rng.below(4)), at: now)
                    others += 1
                case 3:
                    timings.arrived(at: now)
                    arrived += written
                    written = []
                default:
                    let samples = timings.showed(pipe: PipeTime(tenthsOfAMillisecond: 0), at: now)
                    #expect(samples.allSatisfy { $0.shown == now })
                    got += samples
                    expected += arrived
                    arrived = []
                }
            }
            #expect(got.map(\.event) == expected)
            for sample in got {
                #expect(sample.event <= sample.said && sample.said <= sample.written)
                #expect(sample.written <= sample.arrived && sample.arrived <= sample.shown)
                #expect(sample.stretches.reduce(0, +).isApproximatelyEqual(to: sample.shown - sample.event))
            }
            out += got.count
        }
        #expect(out > 500 && others > 500, "\(out) \(others)")
    }

    /// A time's bucket is its five leading bits, as the daemon's are (src/histogram.rs). Over
    /// every time under 4,096 microseconds, the times either side of every power of two, and
    /// generated times of every size: the bucket's least time is the time's leading bits, so
    /// the time is in its bucket and over the least by less than a sixteenth of itself; the
    /// next bucket begins past the time; and every bucket is reached by its own least time.
    @Test func aBucketIsATimesLeadingBits() {
        var rng = Xorshift(0x7F4A_7C15_9E37_79B9)
        let edges = (0..<64).flatMap { b -> [UInt64] in
            let p = UInt64(1) << UInt64(b)
            return [p - 1, p, p &+ 1]
        }
        let times = Array(0..<4096) + edges + (0..<50_000).map { _ in anyTime(&rng) } + [.max]
        // The last bucket: `UInt64.max`'s.
        let last = Timings.Histogram.bucket(.max)
        for t in times {
            let b = Timings.Histogram.bucket(t)
            #expect(Timings.Histogram.least(of: b) == leading(t), "\(t)")
            #expect(t - Timings.Histogram.least(of: b) <= t >> 4, "\(t)")
            if b < last { #expect(Timings.Histogram.least(of: b + 1) > t, "\(t)") }
        }
        #expect(last == (64 - 4 + 1) * 16 - 1)
        for index in 0...last { #expect(Timings.Histogram.bucket(Timings.Histogram.least(of: index)) == index) }
    }

    /// What a histogram says is what was counted. Over generated runs of durations of every
    /// size (none, one, and up to 400, some all in a narrow band), in seconds: the count is
    /// theirs, the least and the most theirs in whole microseconds, and the median and the
    /// time 99 in 100 are within are the leading bits of the times at places `ceil(n/2)`
    /// and `ceil(99n/100)` in order, none of none.
    @Test func aHistogramSaysWhatWasCounted() {
        var rng = Xorshift(0x1B87_3593_CC9E_2D51)
        var (empty, narrow) = (0, 0)
        for run in 0..<1_000 {
            var h = Timings.Histogram()
            let n = [0, 1, rng.range(2, 401)][min(rng.below(8), 2)]
            let band = rng.once(in: 3)
            let micros: [UInt64] = (0..<n).map { _ in
                band ? UInt64(rng.range(8_000, 12_000)) : anyTime(&rng) >> 24
            }
            // Each as seconds, with a part of a microsecond that is dropped.
            for m in micros { h.add(seconds: (Double(m) + 0.25) / 1_000_000) }
            let sorted = micros.sorted()
            func at(_ share: Int, _ inAll: Int) -> UInt64? {
                let place = (n * share + inAll - 1) / inAll
                return place == 0 ? nil : leading(sorted[place - 1])
            }
            #expect(h.count == UInt64(n), "run \(run)")
            #expect(h.least == sorted.first && h.most == sorted.last, "run \(run)")
            #expect(h.within(1, in: 2) == at(1, 2), "run \(run)")
            #expect(h.within(99, in: 100) == at(99, 100), "run \(run)")
            empty += n == 0 ? 1 : 0
            narrow += band && n > 1 ? 1 : 0
        }
        #expect(empty > 50 && narrow > 150, "\(empty) \(narrow)")
    }

    /// Each decode is counted with its coding and no other. Over generated runs of updates
    /// decoded, keyframes and the rest, each handed at a moment and its picture out at a
    /// later one: each coding's histogram is what the durations of its updates alone make.
    @Test func eachDecodeIsCountedWithItsCoding() {
        var rng = Xorshift(0x3C6E_F372_FE94_F82B)
        var both = 0
        for _ in 0..<300 {
            var timings = Timings()
            var want = [Coding.key: Timings.Histogram(), .delta: Timings.Histogram()]
            var now = Double(rng.below(1_000_000)) / 1000
            for _ in 0..<rng.range(0, 60) {
                let coding: Coding = rng.once(in: 4) ? .key : .delta
                let handed = now
                now += Double(rng.below(200_000)) / 1_000_000
                timings.decoded(coding, handed: handed, at: now)
                want[coding]?.add(seconds: now - handed)
            }
            for coding in Coding.allCases { #expect(timings.decodes(coding) == want[coding]) }
            both += Coding.allCases.allSatisfy { timings.decodes($0).count > 0 } ? 1 : 0
        }
        #expect(both > 200, "\(both)")
    }

    /// A spread's least, middle and most are among the durations, in that order, with as
    /// many at or under the middle as at or over it, to within one.
    @Test func aSpreadLiesAmongItsDurations() {
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        #expect(Timings.Spread(of: []) == nil)
        for _ in 0..<300 {
            let durations = (0..<rng.range(1, 40)).map { _ in Double(rng.below(1000)) / 10 }
            let spread = try! #require(Timings.Spread(of: durations))
            #expect(spread.least == durations.min() && spread.most == durations.max())
            #expect(durations.contains(spread.median))
            let (under, over) = (durations.count { $0 <= spread.median }, durations.count { $0 >= spread.median })
            #expect(under * 2 >= durations.count && over * 2 >= durations.count)
        }
    }
}

/// A time of any size, in microseconds: a generated number of bits, then generated bits.
private func anyTime(_ rng: inout Xorshift) -> UInt64 {
    rng.next() >> UInt64(rng.below(64))
}

/// `micros` with only its five leading bits kept, written apart from the histogram: halved
/// until it is under 32, and doubled back.
private func leading(_ micros: UInt64) -> UInt64 {
    var (v, halved) = (micros, UInt64(0))
    while v >= 32 {
        v /= 2
        halved += 1
    }
    return v << halved
}

extension Double {
    fileprivate func isApproximatelyEqual(to other: Double) -> Bool {
        abs(self - other) <= 1e-9 * max(1, abs(self), abs(other))
    }
}
