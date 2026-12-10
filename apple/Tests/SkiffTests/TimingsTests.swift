import Foundation
import Testing

@testable import Skiff
@testable import SkiffWire

@Suite struct TheTimings {
    @Test func eachInputComesOutOnceWithMicrosecondPipeTime() {
        var rng = Xorshift(0x2545_F491_4F6C_DD1D)
        var (out, others) = (0, 0)
        for _ in 0..<200 {
            var timings = Timings()
            var now = 0.0
            var (said, written, arrived) = ([(Double, Data)](), [Double](), [Double]())
            var expected: [Double] = []
            var got: [Timings.Sample] = []
            for step in 0..<rng.range(1, 80) {
                now += Double(rng.below(50)) / 1000
                switch rng.below(5) {
                case 0:
                    let event = now - Double(rng.below(20)) / 1000
                    let bytes = Data([UInt8(step % 251)] + rng.bytes(3))
                    timings.said(rng.pick(Timings.Kind.allCases), event: event, at: now, as: bytes)
                    said.append((event, bytes))
                case 1:
                    guard let first = said.first else { continue }
                    timings.wrote(first.1, at: now)
                    said.removeFirst()
                    written.append(first.0)
                case 2:
                    timings.wrote(Data([251] + rng.bytes(rng.below(4))), at: now)
                    others += 1
                case 3:
                    timings.arrived(at: now)
                    arrived += written
                    written = []
                default:
                    let samples = timings.showed(pipeUs: 2_500, at: now)
                    #expect(samples.allSatisfy { $0.shown == now && $0.pipeUs == 2_500 })
                    #expect(samples.allSatisfy { abs($0.pipeSeconds - 0.0025) < 1e-12 })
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
        #expect(out > 500 && others > 500)
    }

    @Test func aBucketIsATimesLeadingBits() {
        var rng = Xorshift(0x7F4A_7C15_9E37_79B9)
        let edges = (0..<64).flatMap { b -> [UInt64] in
            let p = UInt64(1) << UInt64(b)
            return [p &- 1, p, p &+ 1]
        }
        let times = Array(0..<4096) + edges + (0..<20_000).map { _ in anyTime(&rng) } + [.max]
        let last = Timings.Histogram.bucket(.max)
        for t in times {
            let b = Timings.Histogram.bucket(t)
            #expect(Timings.Histogram.least(of: b) == leading(t))
            #expect(t - Timings.Histogram.least(of: b) <= t >> 4)
            if b < last { #expect(Timings.Histogram.least(of: b + 1) > t) }
        }
        #expect(last == (64 - 4 + 1) * 16 - 1)
        for index in 0...last {
            #expect(Timings.Histogram.bucket(Timings.Histogram.least(of: index)) == index)
        }
    }

    @Test func eachDecodeIsCountedWithItsCoding() {
        var rng = Xorshift(0x3C6E_F372_FE94_F82B)
        var both = 0
        for _ in 0..<200 {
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
        #expect(both > 100)
    }

    @Test func aSpreadLiesAmongItsDurations() {
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        #expect(Timings.Spread(of: []) == nil)
        for _ in 0..<200 {
            let durations = (0..<rng.range(1, 40)).map { _ in Double(rng.below(1000)) / 10 }
            let spread = try! #require(Timings.Spread(of: durations))
            #expect(spread.least == durations.min() && spread.most == durations.max())
            #expect(durations.contains(spread.median))
        }
    }
}

private func anyTime(_ rng: inout Xorshift) -> UInt64 {
    rng.next() >> UInt64(rng.below(64))
}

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
