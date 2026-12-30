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

/// Only a scheduled delay can be shortened. An expedited retry retains its
/// original failure count and cannot be deferred by further network events.
public enum RetrySchedule: Equatable, Sendable {
    case scheduled(Int)
    case expedited(Int)

    var attempt: Int {
        switch self {
        case .scheduled(let n), .expedited(let n): n
        }
    }

    var delayMs: UInt64 {
        switch self {
        case .scheduled(let n): ReconnectBackoff.delayMs(forAttempt: n)
        case .expedited: ReconnectBackoff.delayMs(forAttempt: 1)
        }
    }
}

/// Last transient failure context carried across automatic reconnect retries so the UI can
/// explain a prolonged outage and offer manual controls without ever halting automatic recovery.
public enum TransientFault: Equatable, Sendable {
    /// Mounted desktop socket refused connection (e.g. daemon or tunnel restarting).
    case silent(Mount, String)
    /// Session ended for a retryable transport reason before or after showing a picture.
    case dropped(Mount, End)

    public var mount: Mount {
        switch self {
        case .silent(let mount, _), .dropped(let mount, _): mount
        }
    }
}

/// Viewer's lifecycle hold on the single mounted desktop in the shared folder.
public enum Connection<Session: Identifiable & Sendable>: Sendable where Session.ID: Sendable {
    /// Attempt count at which a prolonged transient outage surfaces an explanatory retry notice
    /// while continuing automatic exponential-backoff retries (`250 ms + 500 ms + 1 s = 1.75 s`).
    public static var prolongedNoticeAttempt: Int { 3 }

    case asleep
    case reaching(attempt: Int, fault: TransientFault?)
    /// Waiting for bounded exponential backoff (`250 ms ... 5 s`) before next reconnect attempt.
    case waiting(RetrySchedule, fault: TransientFault?)
    case on(Mount, Session, Shown)
    /// Session kept warm during a short background grace window (`Up.unwatch` already sent);
    /// returning to foreground resumes immediately with zero reconnect, while expiry, screen
    /// lock, or a remote drop transitions straight to `.asleep` without background reconnects.
    case resting(Mount, Session, Shown, Stay)
    case stuck(Stuck)

    public static var reaching: Self { .reaching(attempt: 0, fault: nil) }

    /// One background stay. The same session can outlive several trips to Home.
    public final class Stay: Sendable, Equatable {
        fileprivate init() {}
        public static func == (lhs: Stay, rhs: Stay) -> Bool { lhs === rhs }
    }

    public enum Shown: Equatable, Sendable {
        case notYet(attempt: Int, fault: TransientFault?)
        case live

        public static var notYet: Self { .notYet(attempt: 0, fault: nil) }
        public static func notYet(attempt: Int) -> Self { .notYet(attempt: attempt, fault: nil) }
    }

    public enum Event: Sendable {
        case front
        /// App moved into background with screen still unlocked: keep an `.on` session warm
        /// in `.resting` until grace expires or screen locks (`.background`).
        case enteredBackground
        /// UIKit or the app has exhausted this particular stay's background time.
        case expired(Stay)
        /// Protected data is unavailable. Tear down regardless of the current stay.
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
    /// advance this connection state: active while waiting on a backoff timer or when the mount
    /// folder has zero/multiple desktops.
    public var needsSignals: Bool {
        switch self {
        case .waiting:
            true
        case .stuck(let stuck):
            switch stuck {
            case .nothing, .multiple: true
            case .unreadable, .broken: false
            }
        case .asleep, .reaching, .on, .resting:
            false
        }
    }

    /// The session currently held alive (foreground `.on` or background grace `.resting`).
    public var heldSession: Session? {
        switch self {
        case .on(_, let session, _), .resting(_, let session, _, _): session
        case .asleep, .reaching, .waiting, .stuck: nil
        }
    }

    /// Prolonged transient reconnect fault carried continuously across `.waiting`, `.reaching`,
    /// and `.on(.notYet)` once `attempt >= prolongedNoticeAttempt`, so the notice stays steady
    /// without flickering between retries and clears structurally on `.live` or `.asked`.
    public var prolongedTransientFault: TransientFault? {
        switch self {
        case .waiting(let retry, let fault):
            retry.attempt >= Self.prolongedNoticeAttempt ? fault : nil
        case .reaching(let attempt, let fault),
            .on(_, _, .notYet(let attempt, let fault)):
            attempt >= Self.prolongedNoticeAttempt ? fault : nil
        case .asleep, .on(_, _, .live), .resting, .stuck:
            nil
        }
    }

    public mutating func step(_ event: Event) -> Effect {
        switch (self, event) {
        case (.resting(_, _, _, let current), .expired(let stay)) where current === stay:
            self = .asleep
            return .nothing
        case (_, .expired):
            return .nothing
        case (.asleep, .front):
            return reach(attempt: 0, fault: nil)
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
            self = .resting(mount, session, shown, Stay())
            return .nothing

        case (.resting(let mount, let session, let shown, _), .front):
            self = .on(mount, session, shown)
            return .nothing
        case (.resting(let mount, let session, .notYet, let stay), .live(let id)) where id == session.id:
            self = .resting(mount, session, .live, stay)
            return .nothing
        case (.resting(_, let session, _, _), .ended(let id, _)) where id == session.id:
            // Never reconnect in the background; sleep cleanly until foregrounded.
            self = .asleep
            return .nothing
        case (.resting, .enteredBackground), (.resting, .changed), (.resting, .retry),
            (.resting, .asked), (.resting, .looked), (.resting, .unread), (.resting, .opened),
            (.resting, .refused), (.resting, .live), (.resting, .ended):
            return .nothing

        case (.waiting(let retry, let fault), .retry):
            return reach(attempt: retry.attempt, fault: fault)
        case (.waiting, .asked):
            return reach(attempt: 0, fault: nil)
        case (.waiting(.scheduled(let n), let fault), .changed) where n > 1:
            let retry = RetrySchedule.expedited(n)
            self = .waiting(retry, fault: fault)
            return .wait(milliseconds: retry.delayMs)
        case (.waiting, .changed):
            return .nothing
        case (.waiting, .front), (.waiting, .looked), (.waiting, .unread),
            (.waiting, .opened), (.waiting, .refused), (.waiting, .live), (.waiting, .ended):
            return .nothing

        case (.reaching(let attempt, let fault), .looked(let mounts)):
            switch mounts {
            case .none:
                self = .stuck(.nothing)
                return .nothing
            case .one(let mount):
                return connect(mount, attempt: attempt, fault: fault)
            case .multiple:
                self = .stuck(.multiple)
                return .nothing
            }
        case (.reaching, .unread(let why)):
            self = .stuck(.unreadable(why))
            return .nothing
        case (.reaching(let attempt, let fault), .opened(let mount, let session)):
            self = .on(mount, session, .notYet(attempt: attempt, fault: fault))
            return .nothing
        case (.reaching(let attempt, _), .refused(let mount, let why)):
            // Socket refusal (e.g. daemon/gate restarting under load) retries automatically with
            // bounded exponential backoff instead of stranding the viewer in a permanent dead end.
            return backoff(after: attempt, fault: .silent(mount, why))
        case (.reaching, .front), (.reaching, .changed), (.reaching, .retry),
            (.reaching, .asked), (.reaching, .live), (.reaching, .ended):
            return .nothing

        case (.on(let mount, let session, .notYet), .live(let id)) where id == session.id:
            // First shown frame resets reconnect backoff and clears transient fault structurally.
            self = .on(mount, session, .live)
            return .nothing
        case (.on(_, _, .notYet), .asked):
            // Explicit user retry tears down a stalled pre-frame session and reconnects at once.
            return reach(attempt: 0, fault: nil)
        case (.on(let mount, let session, let shown), .ended(let id, let end)) where id == session.id:
            switch (end.isRetryable, shown) {
            case (true, .live):
                return backoff(after: 0, fault: .dropped(mount, end))
            case (true, .notYet(let attempt, _)):
                return backoff(after: attempt, fault: .dropped(mount, end))
            case (false, _):
                self = .stuck(.broken(mount, end))
                return .nothing
            }
        case (.on, .front), (.on, .changed), (.on, .retry), (.on, .asked),
            (.on, .looked), (.on, .unread), (.on, .opened),
            (.on, .refused), (.on, .live), (.on, .ended):
            return .nothing

        case (.stuck(let stuck), .front):
            // Displaced and schema-mismatch sessions never reconnect automatically on foregrounding;
            // only explicit user retry (.asked) reconnects them.
            switch stuck {
            case .broken(_, .displaced), .broken(_, .mismatch):
                return .nothing
            case .nothing, .multiple, .unreadable, .broken:
                return reach(attempt: 0, fault: nil)
            }
        case (.stuck, .asked):
            return reach(attempt: 0, fault: nil)
        case (.stuck(let stuck), .changed):
            switch stuck {
            case .nothing, .multiple:
                return backoff(after: 0, fault: nil)
            case .unreadable, .broken:
                return .nothing
            }
        case (.stuck, .retry), (.stuck, .looked), (.stuck, .unread), (.stuck, .opened),
            (.stuck, .refused), (.stuck, .live), (.stuck, .ended):
            return .nothing
        }
    }

    private mutating func reach(attempt: Int, fault: TransientFault?) -> Effect {
        self = .reaching(attempt: attempt, fault: fault)
        return .look
    }

    private mutating func backoff(after previousAttempt: Int, fault: TransientFault?) -> Effect {
        let nextAttempt = previousAttempt + 1
        let retry = RetrySchedule.scheduled(nextAttempt)
        self = .waiting(retry, fault: fault)
        return .wait(milliseconds: retry.delayMs)
    }

    private mutating func connect(_ mount: Mount, attempt: Int, fault: TransientFault?) -> Effect {
        self = .reaching(attempt: attempt, fault: fault)
        return .connect(mount)
    }
}

/// Non-auto-retrying condition requiring an external mount change or explicit user action.
public enum Stuck: Equatable, Sendable {
    /// No desktop socket pair is mounted in the shared folder.
    case nothing
    /// More than one desktop socket pair is mounted; host-app configuration must mount one.
    case multiple
    /// Shared folder could not be read.
    case unreadable(String)
    /// Session ended for a non-retryable reason (displaced, mismatch, refusal, decoder fault).
    case broken(Mount, End)

    public var mount: Mount? {
        switch self {
        case .broken(let mount, _): mount
        case .nothing, .multiple, .unreadable: nil
        }
    }
}

extension Connection: Equatable where Session: Equatable {}
