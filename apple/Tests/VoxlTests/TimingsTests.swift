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

extension Double {
    fileprivate func isApproximatelyEqual(to other: Double) -> Bool {
        abs(self - other) <= 1e-9 * max(1, abs(self), abs(other))
    }
}
