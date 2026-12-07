// The desktops a folder serves. Whatever mounts a desktop serves each of its streams as a
// Unix socket in one folder, named after the desktop and the stream's service
// (`Service`): `<name>.voxl` takes a session's control stream, `<name>.voxl-lane` its
// lanes, and `<name>.voxl-files` the files service's requests. A mount is a name that has
// the sockets a session needs; what else it serves is what else is there.
import Voxl

/// The services a mount serves, each a socket named after the mount: the one roster of
/// them.
public enum Service: String, CaseIterable, Hashable, Sendable {
    /// A session's control stream: one connection a session.
    case control = "voxl"
    /// A session's lanes: one connection each.
    case lane = "voxl-lane"
    /// The files service (`voxl files serve`): one connection a request.
    case files = "voxl-files"

    /// What a session needs: a name without them is no mount.
    public static let session: Set<Service> = [.control, .lane]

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

/// One desktop served in a folder, by its name there, and the services it serves. The name
/// is whatever the files are called, and says nothing else.
public struct Mount: Hashable, Sendable {
    public let name: String
    /// What it serves: the session's services, and the others whose sockets are there.
    public let services: Set<Service>

    public init(name: String, services: Set<Service>) {
        self.name = name
        self.services = services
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

    /// The desktop's files, by its files socket in the folder at the path `folder`, if it
    /// serves one.
    public func files(in folder: String) -> (any DesktopFiles)? {
        services.contains(.files) ? FilesSocket(path: path(of: .files, in: folder)) : nil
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
    /// sockets of a session there, with every service whose socket it has. Any other file
    /// is nothing to it, and so is a name without a session's sockets.
    public init(in listing: some Sequence<String>) {
        var served: [String: Set<Service>] = [:]
        for case let (name, service)? in listing.map(Service.of) {
            served[name, default: []].insert(service)
        }
        let mounts = Set(
            served.compactMap { name, services in
                services.isSuperset(of: Service.session) ? Mount(name: name, services: services) : nil
            })
        var others = mounts
        guard let mount = others.popFirst() else {
            self = .none
            return
        }
        self = others.isEmpty ? .one(mount) : .several(mounts)
    }
}
