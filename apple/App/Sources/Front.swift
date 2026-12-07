// What the app has in front of whoever holds it: one of these, each with exactly what it
// holds. Looking at the folder and connecting to a socket in it each return at once (a
// folder's listing; `UnixStream`), so there is nothing between asking and knowing, and no
// arm for it.
//
// **Coming to the front connects, once.** Each time the app comes to the front, at its
// launch and on each return, it is owed one connection made by itself, and no more: with no
// session on it looks and connects there and then; with a session on, that session is
// kept, and if it ends before it has shown a picture again (it ended while the app was
// away, or as it came back) it is connected again, that once. A session that ends any other
// way, the one the app's own connection made among them, is shown as ended, with its cause
// and the way to connect again: nothing is tried twice by itself.
//
// The picture a session showed last goes to the session that follows it on the same
// desktop, which shows it dimmed until its own comes (`LastPicture`). It is held here in
// memory, and nowhere else.
import Foundation
import Voxl
import VoxlSockets
import VoxlView

enum Front {
    /// Nothing yet: the app is launched and has not come to the front.
    case launched
    /// The folder cannot be listed, and what the system said.
    case unread(String)
    /// The folder serves no desktop.
    case nothing
    /// The folder serves several: one is to be chosen.
    case choosing(Set<Mount>)
    /// Nothing took a connection to a mount, and what the system said; with the picture
    /// the session before showed last, if it was the mount's.
    case silent(Mount, StreamFault, LastPicture)
    /// A session with a mount.
    case showing(Session)
    /// A mount's session ended, and why, with the picture it showed last.
    case ended(Mount, End, LastPicture)

    /// A session with a mount, over its transport.
    struct Session {
        let mount: Mount
        let transport: SocketTransport
        /// The picture the session before it showed last, which its screen shows until
        /// its own comes.
        let last: LastPicture
        var again: Again
        /// Where the desktop's files are, once its hello has said.
        var files: Heard
    }

    /// What a session's hello has said of where the desktop's files are.
    enum Heard {
        case nothing
        case files(Hello.Files)
    }

    /// Whether a session that ends is connected again by the app itself.
    enum Again {
        /// The app came to the front and the session has shown no picture since: its
        /// end is the app's to mend, once.
        case owed
        /// The session has shown a picture since the app came to the front, or is the
        /// connection the app made by itself: its end is shown.
        case spent
    }

    /// A picture kept from a session that ended, and the mount it is of.
    enum Kept {
        case nothing
        case picture(of: Mount, LastPicture)
    }

    /// What the folder at `folder` serves now, and its one desktop connected to if it
    /// serves one: showing the picture kept, if it is that desktop's.
    static func look(in folder: String, keeping kept: Kept) -> Front {
        let listing: [String]
        do {
            listing = try FileManager.default.contentsOfDirectory(atPath: folder)
        } catch {
            return .unread(error.localizedDescription)
        }
        switch (Mounts(in: listing), kept) {
        case (.none, _): return .nothing
        case (.one(let mount), .picture(let its, let last)):
            return connect(to: mount, in: folder, showing: mount == its ? last : .none)
        case (.one(let mount), .nothing): return connect(to: mount, in: folder, showing: .none)
        case (.several(let mounts), _): return .choosing(mounts)
        }
    }

    /// One connection to a mount: its session, or that nothing took it. The session is
    /// not connected again by itself when it ends.
    static func connect(to mount: Mount, in folder: String, showing last: LastPicture) -> Front {
        do throws(StreamFault) {
            let transport = try mount.open(in: folder)
            return .showing(
                Session(mount: mount, transport: transport, last: last, again: .spent, files: .nothing))
        } catch {
            return .silent(mount, error, last)
        }
    }

    /// The app came to the front, at its launch or on a return to it. A session that is
    /// on stays, and is owed one connection if it ends before it shows a picture again;
    /// anything else is looked for again, once.
    mutating func cameToFront(in folder: String) {
        switch self {
        case .showing(var session):
            session.again = .owed
            self = .showing(session)
        case .ended(let mount, _, let last), .silent(let mount, _, let last):
            self = .look(in: folder, keeping: .picture(of: mount, last))
        case .launched, .unread, .nothing, .choosing:
            self = .look(in: folder, keeping: .nothing)
        }
    }

    /// The session over the transport `id` showed a picture where it had none that was
    /// live: it is on, and what it was owed is spent.
    mutating func live(_ id: SocketTransport.ID) {
        guard case .showing(var session) = self, session.transport.id == id else { return }
        session.again = .spent
        self = .showing(session)
    }

    /// The session over the transport `id` was greeted, and told where the desktop's files
    /// are.
    mutating func heard(_ id: SocketTransport.ID, files: Hello.Files) {
        guard case .showing(var session) = self, session.transport.id == id else { return }
        session.files = .files(files)
        self = .showing(session)
    }

    /// The session over the transport `id` ended, for `end`, having shown `last`: it is
    /// connected again if that is owed, and shown as ended if not. A session that is not
    /// the one in front changes nothing.
    mutating func ended(_ id: SocketTransport.ID, _ end: End, _ last: LastPicture, in folder: String) {
        guard case .showing(let session) = self, session.transport.id == id else { return }
        switch session.again {
        case .owed: self = .connect(to: session.mount, in: folder, showing: last)
        case .spent: self = .ended(session.mount, end, last)
        }
    }
}
