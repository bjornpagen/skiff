// A viewer's hold on a desktop served in a folder, over the whole of its life: one state,
// and each thing that happens one step, which says the one thing to do next. It does no
// I/O and keeps no time: looking at the folder and connecting to a mount are its host's,
// and their outcomes come back as steps.
//
// **Reconnecting is one path.** Whatever ends a session that had shown a picture (the
// connection dropped while it was in front, or while the app was away, or the network
// changed under it), the next step is to look and connect again, at once, to the same
// desktop if the folder still serves it; the host shows the picture it showed last, dimmed,
// until the new session's comes. The app coming to the front, the network's path changing
// and the folder's files changing are each a signal, and a signal is a try wherever a try
// may now succeed. Nothing is tried on a clock.
//
// **A notice is for what connecting again cannot mend by itself** (`Stuck`): no desktop
// mounted, nothing listening at a mount's socket, a session that ended before it showed a
// picture, a folder that cannot be read, a session that ended for a cause another session
// would meet again. Each is said with its cause and one thing to do, and those a signal may
// mend are tried again on the next.

import Voxl

/// The hold on a desktop, as it is now.
public enum Connection<Session: Identifiable & Sendable>: Sendable where Session.ID: Sendable {
    /// The app has not come to the front: nothing is looked for.
    case asleep
    /// Looking at the folder, or connecting to the mount found there, preferring the mount
    /// the last session was with, if there was one.
    case reaching(Mount?)
    /// The folder serves several desktops, and none was the last session's: one is to be
    /// chosen.
    case choosing(Set<Mount>)
    /// A session with a mount, and whether it has shown a picture.
    case on(Mount, Session, Shown)
    /// Connecting again cannot succeed by itself, and why.
    case stuck(Stuck)

    /// Whether a session has shown a picture.
    public enum Shown: Equatable, Sendable {
        case notYet
        case live
    }

    /// What happened.
    public enum Event: Sendable {
        /// The app came to the front: at its launch, and on each return.
        case front
        /// Something outside may have changed what a try would meet: the network's path,
        /// the folder's files.
        case changed
        /// Whoever holds the device asked to try again: a notice's one thing to do.
        case asked
        /// Whoever holds the device chose a mount.
        case chose(Mount)
        /// The folder was looked at: what it serves.
        case looked(Mounts)
        /// The folder could not be looked at, and what the system said.
        case unread(String)
        /// A session with a mount began.
        case opened(Mount, Session)
        /// Nothing took a connection to a mount, and what the system said.
        case refused(Mount, String)
        /// A session showed a picture.
        case live(Session.ID)
        /// A session ended, and why.
        case ended(Session.ID, End)
    }

    /// What its host is to do next.
    public enum Effect: Equatable, Sendable {
        case nothing
        /// Look at the folder, and step with what it serves (`looked`, `unread`).
        case look
        /// Connect to the mount, and step with the session or the refusal (`opened`,
        /// `refused`).
        case connect(Mount)
    }

    /// Takes one step: what happened makes it what it is now, and says what to do next.
    public mutating func step(_ event: Event) -> Effect {
        switch (self, event) {
        case (.asleep, .front): return reach(nil)
        case (.asleep, .changed), (.asleep, .asked), (.asleep, .chose), (.asleep, .looked),
            (.asleep, .unread), (.asleep, .opened), (.asleep, .refused), (.asleep, .live),
            (.asleep, .ended):
            return .nothing

        // A try is under way: what it meets is the next step.
        case (.reaching(let prefer), .looked(let mounts)):
            switch mounts {
            case .none:
                self = .stuck(.nothing)
                return .nothing
            case .one(let mount): return connect(mount)
            case .several(let mounts):
                if let prefer, mounts.contains(prefer) { return connect(prefer) }
                self = .choosing(mounts)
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
        case (.reaching, .front), (.reaching, .changed), (.reaching, .asked), (.reaching, .chose),
            (.reaching, .live), (.reaching, .ended):
            return .nothing

        case (.choosing, .chose(let mount)): return connect(mount)
        // What the folder serves may have changed: it is looked at again.
        case (.choosing, .front), (.choosing, .changed): return reach(nil)
        case (.choosing, .asked), (.choosing, .looked), (.choosing, .unread), (.choosing, .opened),
            (.choosing, .refused), (.choosing, .live), (.choosing, .ended):
            return .nothing

        case (.on(let mount, let session, .notYet), .live(let id)) where id == session.id:
            self = .on(mount, session, .live)
            return .nothing
        case (.on(let mount, let session, let shown), .ended(let id, let end)) where id == session.id:
            switch (Connection.mends(end), shown) {
            case (true, .live): return reach(mount)
            case (true, .notYet):
                self = .stuck(.dropped(mount, end))
                return .nothing
            case (false, _):
                self = .stuck(.broken(mount, end))
                return .nothing
            }
        // A session that is on stays on: if it has died, its end says so.
        case (.on, .front), (.on, .changed), (.on, .asked), (.on, .chose), (.on, .looked),
            (.on, .unread), (.on, .opened), (.on, .refused), (.on, .live), (.on, .ended):
            return .nothing

        // Whoever comes back to the app, or asks, may have mended what it was stuck on.
        case (.stuck(let stuck), .front), (.stuck(let stuck), .asked): return reach(stuck.mount)
        case (.stuck(let stuck), .changed):
            switch stuck {
            case .nothing, .silent, .dropped: return reach(stuck.mount)
            case .unreadable, .broken: return .nothing
            }
        case (.stuck, .chose), (.stuck, .looked), (.stuck, .unread), (.stuck, .opened),
            (.stuck, .refused), (.stuck, .live), (.stuck, .ended):
            return .nothing
        }
    }

    private mutating func reach(_ prefer: Mount?) -> Effect {
        self = .reaching(prefer)
        return .look
    }

    private mutating func connect(_ mount: Mount) -> Effect {
        self = .reaching(mount)
        return .connect(mount)
    }

    /// Whether a session that ended for `end` may be mended by another: the connection
    /// under it ended, which another may not. One that met something it cannot read, or a
    /// screen that cannot go on, would meet it again.
    static func mends(_ end: End) -> Bool {
        switch end {
        case .closed, .controlEnded, .laneUnopened, .laneEnded, .told: true
        case .control, .text, .binary, .capability, .lane, .screen: false
        }
    }
}

/// Why connecting again cannot succeed by itself.
public enum Stuck: Equatable, Sendable {
    /// The folder serves no desktop. A signal tries again.
    case nothing
    /// Nothing listens at the mount's socket, and what the system said. A signal tries
    /// again.
    case silent(Mount, String)
    /// The mount's session ended before it showed a picture, for a cause another session
    /// may not meet: connecting again at once did not mend it. A signal tries again.
    case dropped(Mount, End)
    /// The folder cannot be read, and what the system said: the build's to mend.
    case unreadable(String)
    /// The mount's session ended for a cause another session would meet again.
    case broken(Mount, End)

    /// The mount it is stuck on, if it is one's.
    public var mount: Mount? {
        switch self {
        case .silent(let mount, _), .dropped(let mount, _), .broken(let mount, _): mount
        case .nothing, .unreadable: nil
        }
    }
}

extension Connection: Equatable where Session: Equatable {}
