// The timings a host may turn on (`Timings` in Voxl), fed from where a screen's moments
// happen: the main actor, where events come and pictures are shown, and the session's
// task, where its streams are written and read. It is the one thing in the package that
// reads a clock, and nothing but its own report depends on what it reads.
//
// The clock is the one the system stamps its events with (seconds since the device
// started, not counting sleep), so an event's own time and the moments after it are on one
// scale.
//
// It has run in the simulator only: on the smoke app's stand-in, with keys of the
// on-screen keyboard and taps a UI test made.
#if canImport(UIKit)
    import Foundation
    import Synchronization
    import Voxl
    import os

    /// What a screen measures of itself, for whoever debugs it.
    public enum Diagnostics: Sendable {
        case off
        /// How long each key, each pointer button, each text from a keyboard on the screen
        /// and each scroll takes, from the system's time for its event to the next picture shown, in the stretches a viewer can tell apart: the
        /// spread of each is drawn in a corner of the screen, and each input is logged. Beside
        /// them, how long the decoder takes over an update, a keyframe apart from the rest.
        case timings
    }

    final class Stopwatch: Sendable {
        private struct State {
            var timings = Timings()
            var samples: [Timings.Sample] = []
            /// How long the system's own handling of each key press took, once the screen
            /// had said the key and passed the press on.
            var passing: [Double] = []
        }

        private let state = Mutex(State())
        private let log = Logger(subsystem: "voxl", category: "timings")

        private static var now: Double { ProcessInfo.processInfo.systemUptime }

        /// The screen said an input, as `bytes`, now; the system's time for it was `event`.
        func said(_ kind: Timings.Kind, event: Double, as bytes: [UInt8]) {
            let now = Stopwatch.now
            state.withLock { $0.timings.said(kind, event: event, at: now, as: bytes) }
        }

        /// The system took this long over a key press that was passed on to it.
        func passedOn(since began: Double) {
            let took = Stopwatch.now - began
            state.withLock { $0.passing.append(took) }
        }

        /// The time now, on the clock of the system's events.
        static func began() -> Double { now }

        func wrote(_ bytes: [UInt8]) {
            let now = Stopwatch.now
            state.withLock { $0.timings.wrote(bytes, at: now) }
        }

        func arrived() {
            let now = Stopwatch.now
            state.withLock { $0.timings.arrived(at: now) }
        }

        /// The decoder, handed an update coded as `coding` at `handed`, has handed its picture
        /// on, now.
        func decoded(_ coding: Coding, handed: Double) {
            let now = Stopwatch.now
            state.withLock { $0.timings.decoded(coding, handed: handed, at: now) }
        }

        /// A picture was shown, now. Whether any input was answered by it.
        func showed(pipe: PipeTime) -> Bool {
            let now = Stopwatch.now
            let answered = state.withLock { state in
                let answered = state.timings.showed(pipe: pipe, at: now)
                state.samples += answered
                return answered
            }
            for sample in answered {
                let ms = sample.stretches.map(Stopwatch.ms)
                log.info(
                    "\(Stopwatch.name(of: sample.kind), privacy: .public): event to app \(ms[0], privacy: .public), app to socket \(ms[1], privacy: .public), socket to lane \(ms[2], privacy: .public), lane to shown \(ms[3], privacy: .public), in all \(Stopwatch.ms(sample.shown - sample.event), privacy: .public) ms; the picture was \(Stopwatch.ms(Double(sample.pipe.tenthsOfAMillisecond) / 10_000), privacy: .public) ms in the daemon's pipe"
                )
            }
            return !answered.isEmpty
        }

        private static func name(of kind: Timings.Kind) -> String {
            switch kind {
            case .key: "keys"
            case .pointer: "pointer"
            case .typed: "on-screen keys"
            case .scroll: "scroll"
            }
        }

        private static func ms(_ seconds: Double) -> String {
            String(format: "%6.1f", seconds * 1000)
        }

        /// The spread of every stretch so far, for each kind of input, in milliseconds: the
        /// least, the middle and the most of each; and the decoder's time over an update,
        /// a keyframe's and the rest's, with the time 99 in 100 are within (the middle and
        /// that each the least of its bucket, under the true one by less than a sixteenth).
        var report: String {
            let (samples, passing, timings) = state.withLock { ($0.samples, $0.passing, $0.timings) }
            func row(_ name: String, _ durations: [Double]) -> String? {
                Timings.Spread(of: durations).map {
                    name + Stopwatch.ms($0.least) + Stopwatch.ms($0.median) + Stopwatch.ms($0.most)
                }
            }
            var lines = ["ms               least   mid  most"]
            for kind in Timings.Kind.allCases {
                let its = samples.filter { $0.kind == kind }
                lines.append("\(Stopwatch.name(of: kind)): \(its.count)")
                let stretches = ["event to app   ", "app to socket  ", "socket to lane ", "lane to shown  "]
                for (at, stretch) in stretches.enumerated() {
                    lines += [row(stretch, its.map { $0.stretches[at] })].compactMap { $0 }
                }
                lines += [
                    row("event to shown ", its.map { $0.shown - $0.event }),
                    row("in daemon pipe ", its.map { Double($0.pipe.tenthsOfAMillisecond) / 10_000 }),
                ].compactMap { $0 }
            }
            lines += [row("system, a press", passing)].compactMap { $0 }
            lines.append("decode ms       least   mid   p99  most")
            for coding in Coding.allCases {
                let decodes = timings.decodes(coding)
                let label = "\(Stopwatch.name(of: coding)) \(decodes.count)"
                    .padding(toLength: 15, withPad: " ", startingAt: 0)
                guard let least = decodes.least, let mid = decodes.within(1, in: 2),
                    let tail = decodes.within(99, in: 100), let most = decodes.most
                else {
                    lines.append(label)
                    continue
                }
                let ms = [least, mid, tail, most].map { Stopwatch.ms(Double($0) / 1_000_000) }
                lines.append(label + ms.joined())
            }
            return lines.joined(separator: "\n")
        }

        private static func name(of coding: Coding) -> String {
            switch coding {
            case .key: "keys"
            case .delta: "deltas"
            }
        }
    }

    /// A video decoder that tells a stopwatch how long it took over each update it showed:
    /// from its being handed the update to its picture handed on, which is when the session
    /// is told the update was decoded. An update lost was not decoded, and is not counted.
    struct TimedDecoder: VideoDecoder {
        let timed: any VideoDecoder
        let stopwatch: Stopwatch

        func begin(codec: String) async throws(DecoderFault) {
            try await timed.begin(codec: codec)
        }

        func decode(_ update: VideoUpdate) async throws(DecoderFault) -> Decoded {
            let handed = Stopwatch.began()
            let decoded = try await timed.decode(update)
            switch decoded {
            case .shown: stopwatch.decoded(update.coding, handed: handed)
            case .lost: break
            }
            return decoded
        }
    }

    /// A transport whose streams tell a stopwatch when the control stream was written and
    /// when a lane brought bytes.
    struct TimedTransport: Transport {
        let timed: any Transport
        let stopwatch: Stopwatch

        var control: any ByteStream {
            TimedStream(timed: timed.control, stopwatch: stopwatch, carries: .control)
        }

        func openLane() async throws(StreamFault) -> any ByteStream {
            TimedStream(timed: try await timed.openLane(), stopwatch: stopwatch, carries: .lane)
        }
    }

    private struct TimedStream: ByteStream {
        enum Carries {
            case control
            case lane
        }

        let timed: any ByteStream
        let stopwatch: Stopwatch
        let carries: Carries

        func read() async -> Arrived {
            let arrived = await timed.read()
            switch (carries, arrived) {
            case (.lane, .bytes): stopwatch.arrived()
            case (.lane, .ended), (.control, _): break
            }
            return arrived
        }

        func write(_ bytes: [UInt8]) async throws(StreamFault) {
            try await timed.write(bytes)
            switch carries {
            case .control: stopwatch.wrote(bytes)
            case .lane: break
            }
        }

        func close() async {
            await timed.close()
        }
    }
#endif
