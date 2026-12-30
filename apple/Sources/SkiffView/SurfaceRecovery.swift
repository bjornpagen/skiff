import Foundation

/// Pending recovery for a single cached web page. The deadline keeps running while
/// the page is hidden, but a hidden page never needs a timer or a network request.
public enum SurfaceRecovery: Equatable, Sendable {
    case none
    case reload
    case retry(URL, at: ContinuousClock.Instant)

    public enum Action: Equatable, Sendable {
        case wait(until: ContinuousClock.Instant)
        case reload
        case load(URL)
    }

    /// A failed navigation can be newer than the last page WebKit committed.
    /// Keep its target and retry budget if WebKit discards the process meanwhile.
    public mutating func processTerminated() {
        if self == .none { self = .reload }
    }

    public mutating func next(visible: Bool, now: ContinuousClock.Instant = ContinuousClock.now) -> Action? {
        guard visible else { return nil }
        switch self {
        case .none:
            return nil
        case .reload:
            self = .none
            return .reload
        case .retry(let url, let deadline):
            guard now >= deadline else { return .wait(until: deadline) }
            self = .none
            return .load(url)
        }
    }
}
