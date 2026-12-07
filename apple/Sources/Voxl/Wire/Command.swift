// What a viewer says to the daemon: text commands, each its word and what it carries,
// comma-separated (`cmd` in web/src/protocol.ts, read by `Command::parse` in
// src/session/control.rs), and two binary messages. Each value here is one the daemon
// reads: a number is in the range its place takes, so nothing said is dropped unread.

/// A button the viewer's pointer has, by X's number for it (`Button` in src/event.rs):
/// 4 to 7 are X's wheel, which a scroll turns.
public enum PointerButton: UInt8, CaseIterable, Sendable {
    case left = 1
    case middle = 2
    case right = 3
    case back = 8
    case forward = 9
}

/// Where a button went.
public enum Press: String, CaseIterable, Sendable {
    case down = "1"
    case up = "0"
}

/// What a key did. The viewer's own keyboard decides when a held key repeats.
public enum KeyAct: String, CaseIterable, Sendable {
    case down = "1"
    case `repeat` = "2"
    case up = "0"
}

/// On or off, as a command says it.
public enum Switch: String, CaseIterable, Sendable {
    case on = "1"
    case off = "0"

    public init(_ on: Bool) {
        self = on ? .on : .off
    }
}

/// An X keysym: what a key is, as the desktop reads it.
public struct Keysym: Hashable, Sendable {
    public var value: UInt32

    public init(_ value: UInt32) {
        self.value = value
    }
}

/// A distance in desktop pixels as a scroll says it, with one digit after the point: one
/// the daemon reads, finite and at most `Pixels.most` either way as written (`Pixels` in
/// src/event.rs).
public struct Pixels: Equatable, Sendable {
    /// The longest pixel scroll one message carries: 2^20 desktop pixels (`MAX_SCROLL_PX`
    /// in src/event.rs).
    public static let most = 1_048_576.0

    /// The distance in tenths of a pixel, either way: the tenth nearest the value, the
    /// larger of two equally near, as JavaScript's `toFixed(1)` rounds.
    let tenths: Int
    /// The value was under zero: it is written with a minus, whatever it rounds to.
    let negative: Bool

    /// A distance the daemon does not read.
    public struct OutOfRange: Error, Equatable, Sendable {}

    public init(_ value: Double) throws(OutOfRange) {
        // Past the bound by a pixel is past it however it rounds; and then it is a whole
        // number of tenths an `Int` holds.
        guard value.magnitude <= Pixels.most + 1 else { throw OutOfRange() }
        let whole = value.magnitude.rounded(.down)
        // Exact: the fraction of a number loses no bit of it.
        let fraction = value.magnitude - whole
        // How many of the halves between two tenths the fraction has reached. Each is the
        // sign of `fraction * 10 - (tenth + 0.5)`, fused, so rounded once: its sign is exact.
        let reached = (0..<10).count { (-(Double($0) + 0.5)).addingProduct(fraction, 10) >= 0 }
        let tenths = Int(whole) * 10 + reached
        guard tenths <= Int(Pixels.most) * 10 else { throw OutOfRange() }
        self.tenths = tenths
        negative = value < 0
    }

    /// As JavaScript's `toFixed(1)` writes the value.
    var fixed1: String {
        "\(negative ? "-" : "")\(tenths / 10).\(tenths % 10)"
    }
}

/// Text for the desktop's clipboard: any text a control message holds after its word.
public struct ClipboardText: Equatable, Sendable {
    public let text: String

    /// Text longer than a control message carries.
    public struct TooLong: Error, Equatable, Sendable {}

    public init(_ text: String) throws(TooLong) {
        guard text.utf8.count <= Wire.sayMost - Command.Word.clipboard.rawValue.utf8.count - 1
        else { throw TooLong() }
        self.text = text
    }
}

/// A text command to the daemon: one for each word there is (`command` in
/// web/src/wire.json, which a test holds the words to).
public enum Command: Equatable, Sendable {
    /// The pointer is at this desktop pixel, from the top left: X's coordinates are 16-bit.
    case move(x: Int16, y: Int16)
    case button(PointerButton, Press)
    /// A scroll in desktop pixels, which the daemon turns into smooth scrolling or wheel
    /// clicks.
    case scroll(dx: Pixels, dy: Pixels)
    case key(Keysym, KeyAct)
    /// Everything held down is let go.
    case releaseAll
    case clipboard(ClipboardText)
    /// The viewer wants the picture, or does not (nobody can see it).
    case video(Switch)
    /// The viewer wants the sound.
    case audio(Switch)
    /// The desktop's microphone is this viewer's.
    case mic(Switch)
    /// Ask for a desktop of this size (dynamic resolution).
    case resize(width: UInt32, height: UInt32)

    /// The words the commands begin with.
    public enum Word: String, CaseIterable, Sendable {
        case move = "m"
        case button = "b"
        case scrollPx = "sp"
        case key = "k"
        case releaseAll = "r"
        case clipboard = "c"
        case video = "v"
        case audio = "au"
        case mic = "mi"
        case resize = "sz"
    }

    /// The command as the page writes it.
    public var text: String {
        switch self {
        case .move(let x, let y): "\(Word.move.rawValue),\(x),\(y)"
        case .button(let button, let press):
            "\(Word.button.rawValue),\(button.rawValue),\(press.rawValue)"
        case .scroll(let dx, let dy): "\(Word.scrollPx.rawValue),\(dx.fixed1),\(dy.fixed1)"
        case .key(let keysym, let act): "\(Word.key.rawValue),\(keysym.value),\(act.rawValue)"
        case .releaseAll: Word.releaseAll.rawValue
        case .clipboard(let clipboard): "\(Word.clipboard.rawValue),\(clipboard.text)"
        case .video(let on): "\(Word.video.rawValue),\(on.rawValue)"
        case .audio(let on): "\(Word.audio.rawValue),\(on.rawValue)"
        case .mic(let on): "\(Word.mic.rawValue),\(on.rawValue)"
        case .resize(let width, let height): "\(Word.resize.rawValue),\(width),\(height)"
        }
    }
}

/// What a binary message to the daemon carries after its type byte: at least a byte (the
/// daemon drops a message that carries nothing), and no more than a control message holds.
public struct Payload: Equatable, Sendable {
    public let bytes: [UInt8]

    /// Bytes no binary message carries: none, or too many.
    public struct Unsendable: Error, Equatable, Sendable {}

    public init(_ bytes: [UInt8]) throws(Unsendable) {
        guard !bytes.isEmpty, bytes.count <= Wire.sayMost - 1 else { throw Unsendable() }
        self.bytes = bytes
    }
}

/// A message from the viewer to the daemon, as a page writes it: a command, or a binary
/// message by its type byte. The viewer's word that it took a frame is the control
/// stream's own (`Up.took`), and no message of these.
public enum Say: Equatable, Sendable {
    case command(Command)
    /// A clipboard image pasted in the viewer, a PNG.
    case clipImage(Payload)
    /// A microphone Opus packet: mono, 48 kHz, a frame of 960 samples (`microphone` in
    /// web/src/wire.json). The viewer's capture and encoding are not this package's.
    case micOpus(Payload)

    /// The control message that carries it.
    public var up: Up {
        switch self {
        case .command(let command): .text(command.text)
        case .clipImage(let png): .binary([Bin.clipImageUp.rawValue] + png.bytes)
        case .micOpus(let packet): .binary([Bin.micOpus.rawValue] + packet.bytes)
        }
    }
}
