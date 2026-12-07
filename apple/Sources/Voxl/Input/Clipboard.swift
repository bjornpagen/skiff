// The device's clipboard and the desktop's, as one value held in two places. Whichever
// changed last is what both hold: the desktop's, as it reports it, is written to the
// device's; the device's, once it holds something the desktop has not had, is sent to the
// desktop's. A paste is then the desktop's own business, whatever asks for it (its own menu,
// Control-V, Command-V): it pastes what the desktop's clipboard holds, which is what the
// device's holds, and the viewer holds nothing back for it.
//
// The device names each state its clipboard is in by a count it moves on at every change
// (UIKit's `UIPasteboard.changeCount`), the app's own writes among them. The register keeps
// the one count it has accounted for, and that alone decides what is news: a state the
// desktop's clipboard was written into is accounted for as it is written, so it is never
// sent back.

/// What the device's clipboard carries to the desktop's.
public enum Copied: Equatable, Sendable {
    /// Text. Text of no characters sends nothing, as the page has it.
    case text(ClipboardText)
    /// An image, as a PNG.
    case image(Payload)
    /// Nothing the desktop's clipboard takes.
    case nothing

    /// What it says to the daemon.
    var says: [Say] {
        switch self {
        case .text(let text) where !text.text.isEmpty: [.command(.clipboard(text))]
        case .image(let png): [.clipImage(png)]
        case .text, .nothing: []
        }
    }
}

/// The device's clipboard, as the register meets it.
public protocol Pasteboard {
    /// The count the device names the clipboard's state by: it moves on at every change.
    var changeCount: Int { get }
    /// Whether what it holds is marked as not to be shared (a password manager's), as its
    /// types alone say: knowing it reads nothing it holds.
    var isConcealed: Bool { get }
    /// What it holds, read. Reading may have the system ask the person first.
    func copied() -> Copied
    /// The desktop's clipboard is put on it.
    func write(_ clipboard: Clipboard)
}

/// The count of the device's clipboard the app has accounted for: one for the app, as the
/// device's clipboard is one, so a session after another sends nothing the one before had
/// accounted for.
public struct ClipboardRegister: Sendable {
    private enum Accounted: Equatable, Sendable {
        /// The app has met no state of the device's clipboard: whatever it holds is news.
        case nothing
        case count(Int)
    }

    private var accounted = Accounted.nothing

    public init() {}

    /// The desktop's clipboard is written to the device's: the state it leaves there is
    /// the desktop's own, and accounted for.
    public mutating func take(_ clipboard: Clipboard, into board: some Pasteboard) {
        board.write(clipboard)
        accounted = .count(board.changeCount)
    }

    /// What of the device's clipboard goes to the desktop's: nothing, and nothing read, if
    /// its state is accounted for; else that state is accounted for, and what it holds is
    /// sent, unless it is concealed, which is neither read nor sent.
    public mutating func offer(_ board: some Pasteboard) -> [Say] {
        let now = Accounted.count(board.changeCount)
        guard accounted != now else { return [] }
        accounted = now
        if board.isConcealed { return [] }
        return board.copied().says
    }
}
