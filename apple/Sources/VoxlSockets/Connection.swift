import Voxl

/// Viewer's lifecycle hold on the single mounted desktop in the shared folder.
public enum Connection<Session: Identifiable & Sendable>: Sendable where Session.ID: Sendable {
    case asleep
    case reaching
    case on(Mount, Session, Shown)
    /// Session kept warm during a short background grace window (`Up.unwatch` already sent);
    /// returning to foreground resumes immediately with zero reconnect, while expiry, screen
    /// lock, or a remote drop transitions straight to `.asleep` without background reconnects.
    case resting(Mount, Session, Shown)
    case stuck(Stuck)

    public enum Shown: Equatable, Sendable {
        case notYet
        case live
    }

    public enum Event: Sendable {
        case front
        /// App moved into background with screen still unlocked: keep an `.on` session warm
        /// in `.resting` until grace expires or screen locks (`.background` / `.sleep`).
        case enteredBackground
        /// Teardown trigger: background grace expired or device locked -> `.asleep`.
        case background
        case changed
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
    }

    /// Whether directory/network wake signals (`NWPathMonitor` + folder `DispatchSource`) can
    /// advance this connection state. False while `.asleep`, `.on`, or `.resting`.
    public var needsSignals: Bool {
        switch self {
        case .reaching, .stuck: true
        case .asleep, .on, .resting: false
        }
    }

    /// The session currently held alive (foreground `.on` or background grace `.resting`).
    public var heldSession: Session? {
        switch self {
        case .on(_, let session, _), .resting(_, let session, _): session
        case .asleep, .reaching, .stuck: nil
        }
    }

    public mutating func step(_ event: Event) -> Effect {
        switch (self, event) {
        case (.asleep, .front):
            return reach()
        case (.asleep, .enteredBackground), (.asleep, .background), (.asleep, .changed),
            (.asleep, .asked), (.asleep, .looked), (.asleep, .unread), (.asleep, .opened),
            (.asleep, .refused), (.asleep, .live), (.asleep, .ended):
            return .nothing

        case (.reaching, .enteredBackground), (.stuck, .enteredBackground),
            (.reaching, .background), (.on, .background), (.resting, .background),
            (.stuck, .background):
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
        case (.resting, .enteredBackground), (.resting, .changed), (.resting, .asked),
            (.resting, .looked), (.resting, .unread), (.resting, .opened),
            (.resting, .refused), (.resting, .live), (.resting, .ended):
            return .nothing

        case (.reaching, .looked(let mounts)):
            switch mounts {
            case .none:
                self = .stuck(.nothing)
                return .nothing
            case .one(let mount):
                return connect(mount)
            case .multiple:
                self = .stuck(.multiple)
                return .nothing
            }
        case (.reaching, .unread(let why)):
            self = .stuck(.unreadable(why))
            return .nothing
        case (.reaching, .opened(let mount, let session)):
            self = .on(mount, session, .notYet)
            return .nothing
        case (.reaching, .refused(let mount, let why)):
            self = .stuck(.silent(mount, why))
            return .nothing
        case (.reaching, .front), (.reaching, .changed), (.reaching, .asked),
            (.reaching, .live), (.reaching, .ended):
            return .nothing

        case (.on(let mount, let session, .notYet), .live(let id)) where id == session.id:
            self = .on(mount, session, .live)
            return .nothing
        case (.on(let mount, let session, let shown), .ended(let id, let end)) where id == session.id:
            switch (end.isRetryable, shown) {
            case (true, .live):
                return reach()
            case (true, .notYet):
                self = .stuck(.dropped(mount, end))
                return .nothing
            case (false, _):
                self = .stuck(.broken(mount, end))
                return .nothing
            }
        case (.on, .front), (.on, .changed), (.on, .asked),
            (.on, .looked), (.on, .unread), (.on, .opened),
            (.on, .refused), (.on, .live), (.on, .ended):
            return .nothing

        case (.stuck(let stuck), .front):
            // Displaced and schema-mismatch sessions never reconnect automatically on foregrounding;
            // only explicit user retry (.asked) reconnects them.
            switch stuck {
            case .broken(_, .displaced), .broken(_, .mismatch):
                return .nothing
            case .nothing, .multiple, .silent, .dropped, .unreadable, .broken:
                return reach()
            }
        case (.stuck, .asked):
            return reach()
        case (.stuck(let stuck), .changed):
            switch stuck {
            case .nothing, .multiple, .silent, .dropped:
                return reach()
            case .unreadable, .broken:
                return .nothing
            }
        case (.stuck, .looked), (.stuck, .unread), (.stuck, .opened),
            (.stuck, .refused), (.stuck, .live), (.stuck, .ended):
            return .nothing
        }
    }

    private mutating func reach() -> Effect {
        self = .reaching
        return .look
    }

    private mutating func connect(_ mount: Mount) -> Effect {
        self = .reaching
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
