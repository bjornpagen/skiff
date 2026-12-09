#if canImport(UIKit)
    import Foundation
    import Synchronization
    import Voxl
    import VoxlWire
    import os

    /// Diagnostics mode enabled on a screen.
    public enum Diagnostics: Equatable, Sendable {
        case off
        case timings
    }

    final class Stopwatch: Sendable {
        private struct State {
            var timings = Timings()
            var samples: [Timings.Sample] = []
            var passing: [Double] = []
        }

        private let state = Mutex(State())
        private let log = Logger(subsystem: "voxl", category: "timings")

        private static var now: Double { ProcessInfo.processInfo.systemUptime }

        static func began() -> Double { now }

        func said(_ kind: Timings.Kind, event: Double, as bytes: Data) {
            let now = Stopwatch.now
            state.withLock { $0.timings.said(kind, event: event, at: now, as: bytes) }
        }

        func passedOn(since began: Double) {
            let took = Stopwatch.now - began
            state.withLock { $0.passing.append(took) }
        }

        func wrote(_ bytes: Data) {
            let now = Stopwatch.now
            state.withLock { $0.timings.wrote(bytes, at: now) }
        }

        func arrived() {
            let now = Stopwatch.now
            state.withLock { $0.timings.arrived(at: now) }
        }

        func decoded(_ coding: Coding, handed: Double) {
            let now = Stopwatch.now
            state.withLock { $0.timings.decoded(coding, handed: handed, at: now) }
        }

        func showed(pipeUs: UInt32) -> Bool {
            let now = Stopwatch.now
            let answered = state.withLock { state in
                let answered = state.timings.showed(pipeUs: pipeUs, at: now)
                state.samples += answered
                return answered
            }
            for sample in answered {
                let ms = sample.stretches.map(Stopwatch.ms)
                let pipeMs = Stopwatch.ms(Double(sample.pipeUs) / 1_000_000.0)
                let totalMs = Stopwatch.ms(sample.shown - sample.event)
                log.info(
                    "\(Stopwatch.name(of: sample.kind), privacy: .public): event to app \(ms[0], privacy: .public), app to socket \(ms[1], privacy: .public), socket to lane \(ms[2], privacy: .public), lane to shown \(ms[3], privacy: .public), in all \(totalMs, privacy: .public) ms; pipe \(pipeMs, privacy: .public) ms"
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
                    if let line = row(stretch, its.map { $0.stretches[at] }) { lines.append(line) }
                }
                if let total = row("event to shown ", its.map { $0.shown - $0.event }) {
                    lines.append(total)
                }
                if let pipe = row("in daemon pipe ", its.map { Double($0.pipeUs) / 1_000_000.0 }) {
                    lines.append(pipe)
                }
            }
            if let pass = row("system, a press", passing) { lines.append(pass) }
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
                let ms = [least, mid, tail, most].map { Stopwatch.ms(Double($0) / 1_000_000.0) }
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

    struct TimedDecoder: VideoDecoder {
        let timed: any VideoDecoder
        let stopwatch: Stopwatch

        func configure(codec: Codec) async throws(DecoderFault) {
            try await timed.configure(codec: codec)
        }

        func decode(_ frame: Frame) async throws(DecoderFault) -> Decoded {
            let handed = Stopwatch.began()
            let decoded = try await timed.decode(frame)
            if case .shown = decoded {
                stopwatch.decoded(frame.coding, handed: handed)
            }
            return decoded
        }
    }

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

    private struct TimedStream: FramedByteStream {
        enum Carries {
            case control
            case lane
        }

        let timed: any ByteStream
        let stopwatch: Stopwatch
        let carries: Carries

        func read() async -> Arrived {
            let arrived = await timed.read()
            if case (.lane, .data) = (carries, arrived) {
                stopwatch.arrived()
            }
            return arrived
        }

        func readMessage() async -> FramedArrived {
            if let framed = timed as? any FramedByteStream {
                let arrived = await framed.readMessage()
                if case (.lane, .message) = (carries, arrived) {
                    stopwatch.arrived()
                }
                return arrived
            }
            switch await read() {
            case .data(let data): return .message(data)
            case .ended(let how): return .ended(how)
            }
        }

        func write(_ data: Data) async throws(StreamFault) {
            try await timed.write(data)
            if carries == .control {
                stopwatch.wrote(data)
            }
        }

        func close() async {
            await timed.close()
        }
    }
#endif
