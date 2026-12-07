// What the app has in front of whoever holds it: one of these, each with exactly what it
// holds. Looking at the folder and connecting to a socket in it each return at once (a
// folder's listing; `UnixStream`), so there is nothing between asking and knowing, and no
// arm for it.
import Foundation
import Voxl
import VoxlSockets

enum Front {
    /// Nothing yet: the app is launched and has not come to the front.
    case launched
    /// The folder cannot be listed, and what the system said.
    case unread(String)
    /// The folder serves no desktop.
    case nothing
    /// The folder serves several: one is to be chosen.
    case choosing(Set<Mount>)
    /// Nothing took a connection to a mount, and what the system said.
    case silent(Mount, StreamFault)
    /// A session with a mount, over its transport.
    case showing(Mount, SocketTransport)
    /// A mount's session ended, and why.
    case ended(Mount, End)

    /// What the folder at `folder` serves now, and its one desktop connected to if it
    /// serves one.
    static func look(in folder: String) -> Front {
        let listing: [String]
        do {
            listing = try FileManager.default.contentsOfDirectory(atPath: folder)
        } catch {
            return .unread(error.localizedDescription)
        }
        switch Mounts(in: listing) {
        case .none: return .nothing
        case .one(let mount): return connect(to: mount, in: folder)
        case .several(let mounts): return .choosing(mounts)
        }
    }

    /// One connection to a mount: its session, or that nothing took it.
    static func connect(to mount: Mount, in folder: String) -> Front {
        do throws(StreamFault) {
            return .showing(mount, try mount.open(in: folder))
        } catch {
            return .silent(mount, error)
        }
    }

    /// The app came to the front, at its launch or on a return to it. A session that
    /// is on stays; anything else is looked for again, once.
    mutating func cameToFront(in folder: String) {
        switch self {
        case .showing: break
        case .launched, .unread, .nothing, .choosing, .silent, .ended:
            self = .look(in: folder)
        }
    }
}
