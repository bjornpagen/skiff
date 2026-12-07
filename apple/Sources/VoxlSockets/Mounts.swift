// The desktops a folder serves. Whatever mounts a desktop serves it as two Unix sockets in
// one folder: `<name>.voxl`, which takes a session's control stream, and
// `<name>.voxl-lane`, which takes its lanes. A mount is a name that has both.
import Voxl

/// What a mount's two sockets are called, after its name.
private let control = ".voxl"
private let lane = ".voxl-lane"

/// One desktop served in a folder, by its name there. The name is whatever the files are
/// called, and says nothing else.
public struct Mount: Hashable, Sendable {
    public let name: String

    /// A session's transport to the mount, in the folder at the path `folder`: its control
    /// stream connected, or the fault that nothing listens for it.
    public func open(in folder: String) throws(StreamFault) -> SocketTransport {
        try SocketTransport(
            control: "\(folder)/\(name)\(control)", lane: "\(folder)/\(name)\(lane)")
    }
}

/// What a folder serves, as whoever shows a desktop wants to know it: with one there is
/// nothing to choose.
public enum Mounts: Equatable, Sendable {
    case none
    case one(Mount)
    /// Two or more.
    case several(Set<Mount>)

    /// The mounts of a folder, given the names of the files in it: each name that has both
    /// its sockets there. Any other file is nothing to it, and so is a socket whose other
    /// is missing.
    public init(in listing: some Sequence<String>) {
        let files = Set(listing)
        let mounts = Set(
            files.compactMap { file -> Mount? in
                guard file.hasSuffix(control) else { return nil }
                let name = String(file.dropLast(control.count))
                return name.isEmpty || !files.contains(name + lane) ? nil : Mount(name: name)
            })
        var others = mounts
        guard let mount = others.popFirst() else {
            self = .none
            return
        }
        self = others.isEmpty ? .one(mount) : .several(mounts)
    }
}
