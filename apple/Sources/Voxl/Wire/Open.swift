// What the desktop opens (`voxl open`, `ServerMessage::Open` in src/hub.rs): a link, which the
// device's own browser opens, or a file of the desktop's, which is fetched from the files
// service and handed to the device's own apps. Each is read once, where the message
// arrives, into what it is: a link of the web's schemes with a host, a file by its absolute
// path.
import Foundation

/// Something the desktop opens.
public enum Opened: Equatable, Sendable {
    case link(WebLink)
    case file(DesktopFile)
}

/// A link of the web's: `http` or `https`, with a host. Nothing else is opened on the
/// device: a link of another scheme could open any app, as the desktop never meant.
public struct WebLink: Equatable, Sendable {
    public let url: URL

    /// The schemes a link is opened of.
    private static let schemes: Set<String> = ["http", "https"]

    /// Text that is no web link.
    public struct NotOne: Error, Equatable, Sendable {}

    public init(_ text: String) throws(NotOne) {
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased(),
            WebLink.schemes.contains(scheme), let host = url.host(), !host.isEmpty
        else { throw NotOne() }
        self.url = url
    }
}

/// A file of the desktop's: its real path, absolute, and its media type as the desktop
/// names it.
public struct DesktopFile: Equatable, Sendable {
    /// Its path, as the desktop said it.
    public let path: String
    /// The folder it is in, by its absolute path: the root it is fetched under.
    public let folder: String
    /// Its name in that folder: one part of a path, never `.` or `..`.
    public let name: String
    public let type: String

    /// A path that is no file's real path: not absolute, or with an empty, `.` or `..` part.
    public struct NotOne: Error, Equatable, Sendable {}

    public init(path: String, type: String) throws(NotOne) {
        let parts = path.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.first == "", let name = parts.last, parts.count > 1,
            !parts.dropFirst().contains(where: { $0.isEmpty || $0 == "." || $0 == ".." })
        else { throw NotOne() }
        self.path = path
        self.folder = "/" + parts.dropFirst().dropLast().joined(separator: "/")
        self.name = String(name)
        self.type = type
    }
}
