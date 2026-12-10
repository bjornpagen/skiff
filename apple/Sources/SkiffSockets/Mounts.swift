import Skiff

/// The two Unix socket services a mounted desktop exposes inside the shared app-group folder.
public enum Service: String, CaseIterable, Hashable, Sendable {
    case control = "skiff"
    case lane = "skiff-lane"

    fileprivate var ending: String { ".\(rawValue)" }

    fileprivate static func of(_ file: String) -> (name: String, Service)? {
        for service in Service.allCases where file.hasSuffix(service.ending) {
            let name = String(file.dropLast(service.ending.count))
            if !name.isEmpty { return (name, service) }
        }
        return nil
    }
}

/// One desktop served in the shared socket folder.
public struct Mount: Hashable, Sendable {
    public let name: String

    public init(name: String) {
        self.name = name
    }

    public func path(of service: Service, in folder: String) -> String {
        "\(folder)/\(name)\(service.ending)"
    }

    public func open(in folder: String) throws(StreamFault) -> SocketTransport {
        try SocketTransport(
            control: path(of: .control, in: folder),
            lane: path(of: .lane, in: folder))
    }

    /// Opens the control socket off `@MainActor` / cooperative executor threads.
    public func openAsync(in folder: String) async throws(StreamFault) -> SocketTransport {
        try await SocketTransport.open(
            control: path(of: .control, in: folder),
            lane: path(of: .lane, in: folder))
    }
}

/// Desktop mounts discovered in the shared folder: none, exactly one, or multiple
/// (multiple mounts are a host-app configuration error; there is no chooser UI).
public enum Mounts: Equatable, Sendable {
    case none
    case one(Mount)
    case multiple

    public init(in listing: some Sequence<String>) {
        var served: [String: Set<Service>] = [:]
        for case let (name, service)? in listing.map(Service.of) {
            served[name, default: []].insert(service)
        }
        let allServices = Set(Service.allCases)
        var found: Mount?
        for (name, services) in served where services == allServices {
            if found != nil {
                self = .multiple
                return
            }
            found = Mount(name: name)
        }
        if let mount = found {
            self = .one(mount)
        } else {
            self = .none
        }
    }
}
