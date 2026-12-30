import SkiffWire
import os

extension Driver {
    static let log = Logger(subsystem: "skiff", category: "driver")

    static func milliseconds(since start: ContinuousClock.Instant) -> Int64 {
        let elapsed = start.duration(to: .now).components
        return elapsed.seconds * 1_000 + elapsed.attoseconds / 1_000_000_000_000_000
    }

    /// Observes a successful display write through the first matching key and its acknowledgement.
    /// The driver admits only one frame at a time. A newer write always retires the old measurement,
    /// even if the old decoder returns after the window has rotated back to the same size.
    enum DisplayTrace: Equatable {
        struct Request: Equatable {
            let wish: DisplayWish
            let sent: ContinuousClock.Instant

            /// Match the encoder alignment in fit_display_size. A server-specific cap is unknown
            /// here, so a smaller picture never counts as a confirmed match.
            func matches(_ config: AV1.Configuration) -> Bool {
                config.width == max(8, Int(wish.width) & ~7)
                    && config.height == max(2, Int(wish.height) & ~1)
            }
        }

        /// A frame already held when the display write completes can delay the next lane read.
        /// Its remaining decode and acknowledgement time belong to the previous geometry.
        enum Role: String {
            case previous, matching

            func afterDelivery(_ request: Request) -> DisplayTrace {
                self == .previous ? .waiting(request) : .idle
            }
        }

        case idle
        case waiting(Request)
        case decoding(Request, Role, since: ContinuousClock.Instant)
        case acknowledging(Request, Role, decoded: ContinuousClock.Instant)

        mutating func sent(
            _ wish: DisplayWish, began: ContinuousClock.Instant, decodeInFlight: Bool
        ) {
            if self != .idle { log.notice("display replaced") }
            let request = Request(wish: wish, sent: .now)
            self = decodeInFlight ? .decoding(request, .previous, since: request.sent) : .waiting(request)
            log.notice(
                "display sent \(wish.width, privacy: .public)x\(wish.height, privacy: .public) write_ms=\(milliseconds(since: began), privacy: .public)"
            )
            if decodeInFlight { log.notice("display waiting for previous decode") }
        }

        mutating func handing(_ frame: Frame) {
            guard case .waiting(let request) = self, frame.coding == .key else { return }
            let handed = ContinuousClock.now
            guard let config = try? AV1.configuration(ofKeyframe: frame.av1) else { return }
            guard request.matches(config) else {
                log.notice(
                    "display other_key \(config.width, privacy: .public)x\(config.height, privacy: .public)"
                )
                return
            }
            self = .decoding(request, .matching, since: handed)
            log.notice(
                "display key \(config.width, privacy: .public)x\(config.height, privacy: .public) since_write_ms=\(milliseconds(since: request.sent), privacy: .public)"
            )
        }

        mutating func decoded(actions: [Action]) {
            guard case .decoding(let request, let role, let since) = self else { return }
            log.notice(
                "display decoded \(role.rawValue, privacy: .public) decode_wait_ms=\(milliseconds(since: since), privacy: .public)"
            )
            // A draining lane can discard the completion without sending a Took.
            let willAcknowledge = actions.contains {
                if case .send(.took) = $0 { return true }
                return false
            }
            self = willAcknowledge
                ? .acknowledging(request, role, decoded: .now) : role.afterDelivery(request)
        }

        mutating func lost() {
            if case .decoding(let request, _, _) = self { self = .waiting(request) }
        }

        mutating func acknowledged() {
            guard case .acknowledging(let request, let role, let decoded) = self else { return }
            self = role.afterDelivery(request)
            log.notice(
                "display took \(role.rawValue, privacy: .public) ack_ms=\(milliseconds(since: decoded), privacy: .public) since_write_ms=\(milliseconds(since: request.sent), privacy: .public)"
            )
        }

        mutating func close() {
            if self != .idle { log.notice("display interrupted") }
            self = .idle
        }
    }
}
