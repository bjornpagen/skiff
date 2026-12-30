import os

extension Driver {
    /// One lane admits one frame at a time. Observe the same read that controls admission.
    /// A long read can simply be a static screen. These observations never control timeouts.
    enum FrameProgress: Equatable {
        case ready
        case reading(ContinuousClock.Instant)
        case decoding(UInt32, ContinuousClock.Instant)
        case acknowledging(ContinuousClock.Instant)

        enum Step: String { case read, decode, took }
        struct Sample: Equatable {
            let step: Step
            let elapsed: Duration
            var worthRecording: Bool {
                elapsed >= (step == .read ? .seconds(2) : .milliseconds(250))
            }
        }

        mutating func beginRead(at now: @autoclosure () -> ContinuousClock.Instant = .now) -> Bool {
            guard self == .ready else { return false }
            self = .reading(now())
            return true
        }

        mutating func didDecode(_ version: UInt32) {
            guard case .decoding(version, _) = self else { return }
            complete()
        }

        // A control write from another source must never cancel an outstanding lane read.
        mutating func beginAcknowledgment() -> Bool {
            guard self == .ready else { return false }
            self = .acknowledging(.now)
            return true
        }

        func sample(at now: ContinuousClock.Instant) -> Sample? {
            switch self {
            case .ready: nil
            case .reading(let start): Sample(step: .read, elapsed: start.duration(to: now))
            case .decoding(_, let start): Sample(step: .decode, elapsed: start.duration(to: now))
            case .acknowledging(let start): Sample(step: .took, elapsed: start.duration(to: now))
            }
        }

        mutating func complete(interrupted: Bool = false) {
            defer { self = .ready }
            guard let sample = sample(at: .now), interrupted || sample.worthRecording else { return }
            let time = sample.elapsed.components
            let ms = time.seconds * 1_000 + time.attoseconds / 1_000_000_000_000_000
            Driver.log.notice(
                "lane stage=\(sample.step.rawValue, privacy: .public) elapsed_ms=\(ms, privacy: .public) interrupted=\(interrupted, privacy: .public)"
            )
        }
    }
}
