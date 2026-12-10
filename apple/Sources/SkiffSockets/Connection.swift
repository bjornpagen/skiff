import Skiff

/// Bounded exponential reconnect backoff (`250 ms -> 500 ms -> 1 s -> 2 s -> 5 s` cap).
public enum ReconnectBackoff {
    public static let scheduleMs: [UInt64] = [250, 500, 1_000, 2_000, 5_000]

    /// Returns the backoff delay in milliseconds for 1-based `attempt` (`<= 0` -> `0`).
    public static func delayMs(forAttempt attempt: Int) -> UInt64 {
        guard attempt > 0 else { return 0 }
        let index = min(attempt - 1, scheduleMs.count - 1)
        return scheduleMs[index]
    }
}

/// Viewer's lifecycle hold on the single mounted desktop in the shared folder.
public enum Connection<Session: Identifiable & Sendable>: Sendable where Session.ID: Sendable {
    case asleep
    case reaching(attempt: Int)
    /// Waiting for bounded exponential backoff (`250 ms ... 5 s`) before next reconnect attempt.
    case waiting(delayMs: UInt64, attempt: Int)
    case on(Mount, Session, Shown)
    /// Session kept warm during a short background grace window (`Up.unwatch` already sent);
    /// returning to foreground resumes immediately with zero reconnect, while expiry, screen
    /// lock, or a remote drop transitions straight to `.asleep` without background reconnects.
    case resting(Mount, Session, Shown)
    case stuck(Stuck, attempt: Int)

    public static var reaching: Self { .reaching(attempt: 0) }
    public static func stuck(_ stuck: Stuck) -> Self { .stuck(stuck, attempt: 0) }

    public enum Shown: Equatable, Sendable {
        case notYet(attempt: Int)
        case live

        public static var notYet: Self { .notYet(attempt: 0) }
    }

    public enum Event: Sendable {
        case front
        /// App moved into background with screen still unlocked: keep an `.on` session warm
        /// in `.resting` until grace expires or screen locks (`.background`).
        case enteredBackground
        /// Teardown trigger: background grace expired or device locked -> `.asleep`.
        case background
        case changed
        case retry
        case asked
        case looked(Mounts)
        case unread(String)
        case opened(Mount, Session)
        case refused(Mount, String)
        case live(Session.ID)
        case ended(Session.ID, End)
    }

    public enum Effect: Equatable, Sendable {
        case nothing
        case look
        case connect(Mount)
        case wait(milliseconds: UInt64)
    }

    /// Whether directory/network wake signals (`NWPathMonitor` + folder `DispatchSource`) can
    /// advance this connection state. Only true while `.stuck` in a signal-recoverable condition.
    public var needsSignals: Bool {
        switch self {
        case .stuck(let stuck, _):
            switch stuck {
            case .nothing, .multiple, .silent, .dropped: true
            case .unreadable, .broken: false
            }
        case .asleep, .reaching, .waiting, .on, .resting:
            false
        }
    }

    /// The session currently held alive (foreground `.on` or background grace `.resting`).
    public var heldSession: Session? {
        switch self {
        case .on(_, let session, _), .resting(_, let session, _): session
        case .asleep, .reaching, .waiting, .stuck: nil
        }
    }

    public mutating func step(_ event: Event) -> Effect {
        switch (self, event) {
        case (.asleep, .front):
            return reach(attempt: 0)
        case (.asleep, .enteredBackground), (.asleep, .background), (.asleep, .changed),
            (.asleep, .retry), (.asleep, .asked), (.asleep, .looked), (.asleep, .unread),
            (.asleep, .opened), (.asleep, .refused), (.asleep, .live), (.asleep, .ended):
            return .nothing

        case (.reaching, .enteredBackground), (.waiting, .enteredBackground),
            (.stuck, .enteredBackground),
            (.reaching, .background), (.waiting, .background),
            (.on, .background), (.resting, .background), (.stuck, .background):
            self = .asleep
            return .nothing

        case (.on(let mount, let session, let shown), .enteredBackground):
            self = .resting(mount, session, shown)
            return .nothing

        case (.resting(let mount, let session, let shown), .front):
            self = .on(mount, session, shown)
            return .nothing
        case (.resting(let mount, let session, .notYet), .live(let id)) where id == session.id:
            self = .resting(mount, session, .live)
            return .nothing
        case (.resting(_, let session, _), .ended(let id, _)) where id == session.id:
            // Never reconnect in the background; sleep cleanly until foregrounded.
            self = .asleep
            return .nothing
        case (.resting, .enteredBackground), (.resting, .changed), (.resting, .retry),
            (.resting, .asked), (.resting, .looked), (.resting, .unread), (.resting, .opened),
            (.resting, .refused), (.resting, .live), (.resting, .ended):
            return .nothing

        case (.waiting(_, let attempt), .retry):
            return reach(attempt: attempt)
        case (.waiting, .asked):
            return reach(attempt: 0)
        case (.waiting, .front), (.waiting, .changed), (.waiting, .looked), (.waiting, .unread),
            (.waiting, .opened), (.waiting, .refused), (.waiting, .live), (.waiting, .ended):
            return .nothing

        case (.reaching(let attempt), .looked(let mounts)):
            switch mounts {
            case .none:
                self = .stuck(.nothing, attempt: attempt)
                return .nothing
            case .one(let mount):
                return connect(mount, attempt: attempt)
            case .multiple:
                self = .stuck(.multiple, attempt: attempt)
                return .nothing
            }
        case (.reaching(let attempt), .unread(let why)):
            self = .stuck(.unreadable(why), attempt: attempt)
            return .nothing
        case (.reaching(let attempt), .opened(let mount, let session)):
            self = .on(mount, session, .notYet(attempt: attempt))
            return .nothing
        case (.reaching(let attempt), .refused(let mount, let why)):
            self = .stuck(.silent(mount, why), attempt: attempt)
            return .nothing
        case (.reaching, .front), (.reaching, .changed), (.reaching, .retry),
            (.reaching, .asked), (.reaching, .live), (.reaching, .ended):
            return .nothing

        case (.on(let mount, let session, .notYet), .live(let id)) where id == session.id:
            // First shown frame resets reconnect backoff structurally (.live carries no attempt).
            self = .on(mount, session, .live)
            return .nothing
        case (.on(let mount, let session, let shown), .ended(let id, let end)) where id == session.id:
            switch (end.isRetryable, shown) {
            case (true, .live):
                return backoff(after: 0)
            case (true, .notYet(let attempt)):
                self = .stuck(.dropped(mount, end), attempt: attempt)
                return .nothing
            case (false, _):
                self = .stuck(.broken(mount, end), attempt: 0)
                return .nothing
            }
        case (.on, .front), (.on, .changed), (.on, .retry), (.on, .asked),
            (.on, .looked), (.on, .unread), (.on, .opened),
            (.on, .refused), (.on, .live), (.on, .ended):
            return .nothing

        case (.stuck(let stuck, _), .front):
            // Displaced and schema-mismatch sessions never reconnect automatically on foregrounding;
            // only explicit user retry (.asked) reconnects them.
            switch stuck {
            case .broken(_, .displaced), .broken(_, .mismatch):
                return .nothing
            case .nothing, .multiple, .silent, .dropped, .unreadable, .broken:
                return reach(attempt: 0)
            }
        case (.stuck, .asked):
            return reach(attempt: 0)
        case (.stuck(let stuck, let attempt), .changed):
            switch stuck {
            case .nothing, .multiple, .silent, .dropped:
                return backoff(after: attempt)
            case .unreadable, .broken:
                return .nothing
            }
        case (.stuck, .retry), (.stuck, .looked), (.stuck, .unread), (.stuck, .opened),
            (.stuck, .refused), (.stuck, .live), (.stuck, .ended):
            return .nothing
        }
    }

    private mutating func reach(attempt: Int) -> Effect {
        self = .reaching(attempt: attempt)
        return .look
    }

    private mutating func backoff(after previousAttempt: Int) -> Effect {
        let nextAttempt = previousAttempt + 1
        let delay = ReconnectBackoff.delayMs(forAttempt: nextAttempt)
        self = .waiting(delayMs: delay, attempt: nextAttempt)
        return .wait(milliseconds: delay)
    }

    private mutating func connect(_ mount: Mount, attempt: Int) -> Effect {
        self = .reaching(attempt: attempt)
        return .connect(mount)
    }
}

/// Terminal or waiting condition where reconnecting cannot proceed automatically.
public enum Stuck: Equatable, Sendable {
    /// No desktop socket pair is mounted in the shared folder.
    case nothing
    /// More than one desktop socket pair is mounted; host-app configuration must mount one.
    case multiple
    /// Nothing is listening at the mounted desktop's socket.
    case silent(Mount, String)
    /// Session ended transiently before showing its first picture.
    case dropped(Mount, End)
    /// Shared folder could not be read.
    case unreadable(String)
    /// Session ended for a non-retryable reason (displaced, mismatch, refusal, decoder fault).
    case broken(Mount, End)

    public var mount: Mount? {
        switch self {
        case .silent(let mount, _), .dropped(let mount, _), .broken(let mount, _): mount
        case .nothing, .multiple, .unreadable: nil
        }
    }
}

extension Connection: Equatable where Session: Equatable {}
