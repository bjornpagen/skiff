// The desktops a folder serves. Whatever mounts a desktop serves each of its streams as a
// Unix socket in one folder, named after the desktop and the stream's service
// (`Service`): `<name>.voxl` takes a session's control stream, and `<name>.voxl-lane` its
// lanes. A mount is a name that has both.
import Voxl

/// The services a mount serves, each a socket named after the mount: the one roster of
/// them, and what a session needs: a name without every one is no mount.
public enum Service: String, CaseIterable, Hashable, Sendable {
    /// A session's control stream: one connection a session.
    case control = "voxl"
    /// A session's lanes: one connection each.
    case lane = "voxl-lane"

    /// What its socket is called, after the mount's name.
    fileprivate var ending: String { ".\(rawValue)" }

    /// The service a file of the folder is a socket of, and the name it is that of, if it
    /// is one's.
    fileprivate static func of(_ file: String) -> (name: String, Service)? {
        for service in Service.allCases where file.hasSuffix(service.ending) {
            let name = String(file.dropLast(service.ending.count))
            if !name.isEmpty { return (name, service) }
        }
        return nil
    }
}

/// One desktop served in a folder, by its name there. The name is whatever the sockets
/// are called, and says nothing else.
public struct Mount: Hashable, Sendable {
    public let name: String

    public init(name: String) {
        self.name = name
    }

    /// The path of its socket for `service`, in the folder at the path `folder`.
    public func path(of service: Service, in folder: String) -> String {
        "\(folder)/\(name)\(service.ending)"
    }

    /// A session's transport to the mount, in the folder at the path `folder`: its control
    /// stream connected, or the fault that nothing listens for it.
    public func open(in folder: String) throws(StreamFault) -> SocketTransport {
        try SocketTransport(control: path(of: .control, in: folder), lane: path(of: .lane, in: folder))
    }
}

/// What a folder serves, as whoever shows a desktop wants to know it: with one there is
/// nothing to choose.
public enum Mounts: Equatable, Sendable {
    case none
    case one(Mount)
    /// Two or more.
    case several(Set<Mount>)

    /// The mounts of a folder, given the names of the files in it: each name that has the
    /// sockets of a session there. Any other file is nothing to it, and so is a name
    /// without a session's sockets.
    public init(in listing: some Sequence<String>) {
        var served: [String: Set<Service>] = [:]
        for case let (name, service)? in listing.map(Service.of) {
            served[name, default: []].insert(service)
        }
        let mounts = Set(
            served.compactMap { name, services in
                services == Set(Service.allCases) ? Mount(name: name) : nil
            })
        var others = mounts
        guard let mount = others.popFirst() else {
            self = .none
            return
        }
        self = others.isEmpty ? .one(mount) : .several(mounts)
    }
}
