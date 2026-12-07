// What the desktop opens (`voxl open`, `ServerMessage::Open` in src/hub.rs): a link, which the
// device's own browser opens. It is read once, where the message arrives, into what it is:
// a link of the web's schemes with a host.
import Foundation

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
