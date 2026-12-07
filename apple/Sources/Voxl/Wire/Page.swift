// The page's messages, as the daemon writes them and the page reads them
// (web/src/protocol.ts, web/src/wire.json, src/hub.rs): what the control stream's text and
// binary messages hold. A lane's frames are the page's video and audio messages
// (`Frame`). Each is read once, where it arrives, by the relay's rule and then the page's:
// a viewer is both.

/// The type byte of the page's binary messages (`bin` in web/src/wire.json, which a test
/// holds these to).
public enum Bin: UInt8, CaseIterable, Sendable {
    case video = 1
    case audio = 2
    case cursor = 3
    case clipImage = 4
    case clipImageUp = 17
    case micOpus = 18
    case took = 19
}

/// The session's hello: its codec and settings, the same for the daemon's whole life. The
/// desktop's size is the keyframe's.
public struct Hello: Equatable, Sendable {
    /// The stream's codec as WebCodecs names it (`av01.P.LLT.DD`), of the largest picture
    /// the desktop can be resized to.
    public var codec: String
    public var files: Files
    public var resize: Resize

    /// Where a viewer's files are.
    public struct Files: Equatable, Sendable {
        /// The shared folder on the server, which `voxl files` is handed.
        public var root: String
        /// The folder, relative to the shared root, the panel opens and uploads into.
        public var dir: String

        public init(root: String, dir: String) {
            self.root = root
            self.dir = dir
        }
    }

    /// Dynamic resolution, the one way a desktop is sized: the daemon makes the desktop
    /// the viewer's window's size, at `scale` desktop pixels per point.
    public struct Resize: Equatable, Sendable {
        public var scale: Double

        public init(scale: Double) {
            self.scale = scale
        }
    }

    public init(codec: String, files: Files, resize: Resize) {
        self.codec = codec
        self.files = files
        self.resize = resize
    }
}

/// A text message for the page: the daemon's (`ServerMessage` in src/hub.rs), or the word
/// that the session ends, with its cause, which a page reads from whoever sends it.
public enum Said: Equatable, Sendable {
    case hello(Hello)
    /// The desktop's clipboard, as text.
    case clip(String)
    /// Whether the desktop's microphone is this viewer's.
    case mic(on: Bool)
    /// Something on the desktop opens a link or a file, for the viewer to open.
    case open(Opened)
    case close(why: String)

    /// Why a text is none of these.
    public enum Fault: Error, Equatable, Sendable {
        /// Not JSON, or JSON that is no object whose kind (`t`) is text, said once.
        case notAMessage
        /// A message of a kind there is no reader for.
        case kind(String)
        case helloWithoutItsCodec
        case helloWithoutItsFiles
        case helloWithoutItsResize
        case clipboardWithoutItsText
        case microphoneWithoutItsWord
        /// An open that is not a web link alone (`link`), nor a file's absolute path and its
        /// type alone (`file`, `type`).
        case openWithoutItsTarget
        case closeWithoutItsCause
    }

    /// The readers of the text messages, by their kind (the JSON's `t`): one for each kind
    /// there is.
    private static let readers: [String: @Sendable (JSON) throws(Fault) -> Said] = [
        "hello": { (message: JSON) throws(Fault) in
            guard case .string(let codec)? = message.members(named: "codec").last else {
                throw .helloWithoutItsCodec
            }
            // The relay reads the shared folder, and refuses one named twice; the page
            // reads the folder the panel opens too.
            guard message.members(named: "files").count == 1,
                let files = message.members(named: "files").last,
                files.members(named: "root").count == 1,
                case .string(let root)? = files.members(named: "root").last,
                case .string(let dir)? = files.members(named: "dir").last
            else { throw .helloWithoutItsFiles }
            guard case .number(let scale)? = message.members(named: "resize").last?
                .members(named: "scale").last
            else { throw .helloWithoutItsResize }
            return .hello(
                Hello(
                    codec: codec, files: Hello.Files(root: root, dir: dir),
                    resize: Hello.Resize(scale: scale)))
        },
        "clip": { (message: JSON) throws(Fault) in
            guard case .string(let text)? = message.members(named: "d").last else {
                throw .clipboardWithoutItsText
            }
            return .clip(text)
        },
        "mic": { (message: JSON) throws(Fault) in
            guard case .bool(let on)? = message.members(named: "on").last else {
                throw .microphoneWithoutItsWord
            }
            return .mic(on: on)
        },
        "open": { (message: JSON) throws(Fault) in
            // A link alone, or a file and its type alone, each said once, as text.
            let (link, file, type) = (
                message.members(named: "link"), message.members(named: "file"),
                message.members(named: "type")
            )
            switch (link.first, file.first, type.first, link.count + file.count + type.count) {
            case (.string(let link)?, nil, nil, 1):
                do throws(WebLink.NotOne) { return .open(.link(try WebLink(link))) } catch {
                    throw .openWithoutItsTarget
                }
            case (nil, .string(let path)?, .string(let type)?, 2):
                do throws(DesktopFile.NotOne) {
                    return .open(.file(try DesktopFile(path: path, type: type)))
                } catch {
                    throw .openWithoutItsTarget
                }
            default: throw .openWithoutItsTarget
            }
        },
        "close": { (message: JSON) throws(Fault) in
            guard case .string(let why)? = message.members(named: "why").last else {
                throw .closeWithoutItsCause
            }
            return .close(why: why)
        },
    ]

    /// Reads a text message of the control stream: JSON, an object, its kind said once as
    /// text (the relay's reading: `Greeting` in src/relay/session.rs), then the fields the
    /// page reads of that kind (`readRelay` in web/src/protocol.ts).
    public init(reading text: String) throws(Fault) {
        guard let message = try? JSON(parsing: text), case .object = message,
            message.members(named: "t").count == 1,
            case .string(let kind)? = message.members(named: "t").last
        else { throw .notAMessage }
        guard let read = Said.readers[kind] else { throw .kind(kind) }
        self = try read(message)
    }
}

/// The cursor's image, as the daemon sends it when it changes: the desktop hiding its
/// cursor, or its picture.
public enum Cursor: Equatable, Sendable {
    /// A cursor of no size: the desktop hides it.
    case hidden
    case image(Image)

    public struct Image: Equatable, Sendable {
        public let width: UInt16
        public let height: UInt16
        /// The pixel of the image that is the pointer's place.
        public let hotX: UInt16
        public let hotY: UInt16
        /// The X server's number for this cursor.
        public let serial: UInt32
        /// `width` x `height` pixels, each red, green, blue and alpha, not premultiplied.
        public let rgba: [UInt8]
    }
}

/// A binary message of the control stream: the cursor's image, or the desktop's clipboard
/// image. The picture and the sound are the lane's.
public enum Shown: Equatable, Sendable {
    case cursor(Cursor)
    /// The desktop's clipboard image, a PNG.
    case clipImage([UInt8])

    /// Why a binary message is neither.
    public enum Fault: Error, Equatable, Sendable {
        /// A message of no bytes: it has no type.
        case untyped
        /// A type byte no message has.
        case type(UInt8)
        /// A message the lane carries, or one that is the page's to send.
        case notTheControlStreams(Bin)
        /// A cursor that is not its 14 bytes and its pixels.
        case cursor(Malformed)
    }

    /// Reads a binary message of the control stream by its type byte. A cursor is the type
    /// byte, a byte of padding, its width, height and hot spot (`u16` each), its serial
    /// (`u32`), then its pixels, exactly (`send_cursor` in src/desktop.rs); a clipboard
    /// image is the type byte, then the PNG.
    public init(reading bytes: [UInt8]) throws(Fault) {
        var reader = Reader(bytes)
        guard let byte = try? reader.byte() else { throw .untyped }
        guard let type = Bin(rawValue: byte) else { throw .type(byte) }
        switch type {
        case .cursor:
            do throws(Malformed) {
                _ = try reader.byte()
                let (width, height) = (try reader.u16(), try reader.u16())
                let (hotX, hotY) = (try reader.u16(), try reader.u16())
                let serial = try reader.u32()
                let rgba = try reader.take(Int(width) * Int(height) * 4)
                try reader.end()
                self =
                    width == 0 || height == 0
                    ? .cursor(.hidden)
                    : .cursor(
                        .image(
                            Cursor.Image(
                                width: width, height: height, hotX: hotX, hotY: hotY,
                                serial: serial, rgba: Array(rgba))))
            } catch {
                throw .cursor(error)
            }
        case .clipImage:
            self = .clipImage(reader.remainder())
        case .video, .audio, .clipImageUp, .micOpus, .took:
            throw .notTheControlStreams(type)
        }
    }
}

/// The desktop's sound as the daemon codes it (`desktopAudio` in web/src/wire.json, which a
/// test holds these to): Opus at this rate and channel count, one packet a frame of this
/// many samples, and how many packets a viewer keeps ahead of its playing.
public enum DesktopAudio {
    public static let sampleRate = 48000
    public static let channels = 2
    public static let frameSamples = 480
    public static let packets = 2
}

/// The microphone as the daemon decodes it (`microphone` in web/src/wire.json): mono Opus
/// at this rate, a frame of this many samples.
public enum Microphone {
    public static let sampleRate = 48000
    public static let frameSamples = 960
}
