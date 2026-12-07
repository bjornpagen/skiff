// A desktop that is none, for the simulator and any device with no AV1 decoder: the far end
// of a session is a few lines that keep what a daemon's desktop would (its size, where the
// pointer is, what is held down), and each update it sends is that state, which a stand-in
// for the decoder draws as a picture. So the screen, the window's size, the session's
// hand-off and every input can be seen working, with no coded picture anywhere.
import CoreGraphics
import CoreText
import CoreVideo
import Foundation
import Voxl
import VoxlVideoToolbox

/// What the stand-in desktop holds, which is what its picture shows.
struct StandInDesktop: Codable, Equatable, Sendable {
    var width = 1280
    var height = 720
    /// How often the desktop was asked to be another size than it was.
    var resizes = 0
    /// Where the desktop was last told the pointer is; nothing before it was told.
    var pointer: [Int] = []
    /// The buttons held, by X's numbers, the one pressed last, and how many presses there
    /// have been.
    var buttons: [UInt8] = []
    var lastButton: [UInt8] = []
    var presses = 0
    var scrolled: [Double] = [0, 0]
    /// The keysyms held, the one pressed last, and how many presses there have been.
    var keys: [UInt32] = []
    var lastKey: [UInt32] = []
    var keyPresses = 0
    /// How many repeats of a held key there have been.
    var keyRepeats = 0
    /// What was typed, as a terminal would hold it: the line being typed (a key that types
    /// adds its character, BackSpace takes the last away, Return ends the line), and the
    /// line before it.
    var line = ""
    var lineBefore = ""
    /// How often the desktop's text was copied (Control and C).
    var copies = 0
    /// How many pictures the desktop has sent before this one.
    var picture = 0
    /// How often the line `lose` was entered: the stand-in for the decoder then says it
    /// lost the stream, as a decoder does whose session the system took.
    var loses = 0

    /// A key went down or repeated with no Control held: what it types is typed.
    mutating func type(_ keysym: UInt32) {
        switch keysym {
        case KeyTable.backspace.value:
            if !line.isEmpty { line.removeLast() }
        case KeyTable.enter.value:
            lineBefore = line
            line = ""
        // A keysym that is a character: Latin-1's own, or one past it by its code point.
        case 0x20...0x7E, 0xA0...0xFF:
            if let scalar = Unicode.Scalar(keysym) { line.unicodeScalars.append(scalar) }
        case 0x0100_0000...0x0110_FFFF:
            if let scalar = Unicode.Scalar(keysym - 0x0100_0000) { line.unicodeScalars.append(scalar) }
        default: break
        }
    }
}

/// The far end of a stand-in session: it reads what the viewer says as a daemon does, and
/// sends a picture of its desktop when that changed and the viewer took the one before, as
/// the daemon sends a screen only to a viewer that took the last.
actor StandInDaemon {
    static let codec = "stand-in"

    private let control = Played()
    private var said = Framer()
    private var desktop = StandInDesktop()

    private enum Sent {
        /// The viewer took every picture sent.
        case taken
        /// The viewer has not yet said it took the picture of this name.
        case untaken(FrameSequence)
    }

    private enum Lane {
        /// No lane has said its first bytes.
        case none
        case attached(Played)
    }

    /// The lane the viewer attached last, in place of any before.
    private var lane = Lane.none
    private var wanted = false
    /// Whether the desktop changed since a picture of it was sent, and whether the next
    /// begins the stream again (the first, and one of another size).
    private var changed = true
    private var keyframe = true
    private var sent = Sent.taken
    private var next = FrameSequence(0)

    init(scale: Double) async {
        await control.feed(Daemon.capability().framed)
        await control.feed(Daemon.hello(codec: StandInDaemon.codec, scale: scale).framed)
        await control.feed(Down.binary(StandInDaemon.cursor).framed)
    }

    nonisolated var transport: ReplayTransport {
        ReplayTransport(control: ReplayedStream(played: control) { await self.hear($0) }) {
            let lane = Played()
            return ReplayedStream(played: lane) { await self.attach(lane, saying: $0) }
        }
    }

    /// A lane said its first bytes: it is the viewer's lane now, in place of any before.
    /// A viewer that holds anything holds the last picture sent, and goes on from it; one
    /// that says it holds nothing is sent the desktop from a keyframe.
    private func attach(_ lane: Played, saying opening: [UInt8]) async {
        self.lane = .attached(lane)
        if (try? Holds(decoding: opening.dropFirst(Capability.length))) == .nothing {
            keyframe = true
        }
        (changed, sent) = (true, .taken)
        await control.feed(Down.attached.framed)
        await send()
    }

    private func hear(_ bytes: [UInt8]) async {
        said.push(bytes)
        while let message = try? said.next() {
            guard let up = try? Up(decoding: message) else { continue }
            switch up {
            case .text(let command): await obey(command)
            case .took(let sequence):
                if case .untaken(sequence) = sent { sent = .taken }
            case .binary: break
            }
        }
        await send()
    }

    /// Does what a command says, as far as a stand-in has a desktop to do it on.
    private func obey(_ command: String) async {
        let fields = command.split(separator: ",", omittingEmptySubsequences: false)
        guard let first = fields.first, let word = Command.Word(rawValue: String(first)) else {
            return
        }
        let numbers = fields.dropFirst().map { Double($0) }
        let before = desktop
        switch (word, numbers.count) {
        case (.move, 2):
            if let x = numbers[0], let y = numbers[1] { desktop.pointer = [Int(x), Int(y)] }
        case (.button, 2):
            guard let number = numbers[0].flatMap({ UInt8(exactly: $0) }) else { break }
            desktop.buttons.removeAll { $0 == number }
            if numbers[1] == 1 {
                desktop.buttons.append(number)
                desktop.lastButton = [number]
                desktop.presses += 1
            }
        case (.scrollPx, 2):
            if let dx = numbers[0], let dy = numbers[1] {
                desktop.scrolled = [desktop.scrolled[0] + dx, desktop.scrolled[1] + dy]
            }
        case (.key, 2):
            guard let keysym = numbers[0].flatMap({ UInt32(exactly: $0) }) else { break }
            let control = [KeyTable.control.left, KeyTable.control.right]
            let chord = desktop.keys.contains(where: control.contains)
            switch numbers[1] {
            case 0:
                desktop.keys.removeAll { $0 == keysym }
            case 1:
                if !desktop.keys.contains(keysym) { desktop.keys.append(keysym) }
                desktop.lastKey = [keysym]
                desktop.keyPresses += 1
                if !chord { desktop.type(keysym) }
            case 2:
                desktop.keyRepeats += 1
                if !chord { desktop.type(keysym) }
            default: break
            }
            // Two lines are the stand-in's own to obey, so what cannot be made to happen
            // here can be seen: `lose`, at which the stand-in for the decoder loses the
            // stream, and `end`, at which the session is ended from the far side.
            if numbers[1] == 1, keysym == KeyTable.enter.value, !chord {
                switch desktop.lineBefore {
                case "lose": desktop.loses += 1
                case "end":
                    await self.control.feed(Daemon.close(why: "the stand-in was told to end").framed)
                default: break
                }
            }
            // Control and C copy the desktop's text: the viewer is sent the clipboard.
            if numbers[1] == 1, keysym == 0x63, chord {
                desktop.copies += 1
                let text = "copied from the stand-in desktop, \(desktop.copies)"
                await self.control.feed(Down.text(#"{"t":"clip","d":"\#(text)"}"#).framed)
            }
        case (.releaseAll, 0):
            desktop.buttons = []
            desktop.keys = []
        case (.video, 1):
            wanted = numbers[0] == 1
            // A viewer that wants the picture again is sent it, whether it changed or not.
            if wanted { changed = true }
        case (.resize, 2):
            guard let width = numbers[0].flatMap({ Int(exactly: $0) }),
                let height = numbers[1].flatMap({ Int(exactly: $0) }),
                (try? Desk(width: width, height: height)) != nil
            else { break }
            if width != desktop.width || height != desktop.height {
                keyframe = true
                desktop.resizes += 1
            }
            desktop.width = width
            desktop.height = height
        case (.clipboard, _), (.audio, _), (.mic, _), (.move, _), (.button, _), (.scrollPx, _),
            (.key, _), (.releaseAll, _), (.video, _), (.resize, _):
            break
        }
        if desktop != before { changed = true }
    }

    /// Sends a picture of the desktop, if there is one to send and a viewer to take it.
    private func send() async {
        guard case .attached(let lane) = lane, wanted, changed, case .taken = sent,
            let state = try? JSONEncoder().encode(desktop),
            let update = try? VideoUpdate(
                coding: keyframe ? .key : .delta, version: Version(UInt32(desktop.picture)),
                pipe: PipeTime(tenthsOfAMillisecond: 0), picture: Array(state))
        else { return }
        (changed, keyframe) = (false, false)
        sent = .untaken(next)
        await lane.feed(Frame(sequence: next, message: .video(update)).framed)
        next = next.next
        desktop.picture += 1
    }

    /// The stand-in desktop's cursor, as the daemon sends one: an arrow, black with a
    /// white edge, its point the hot spot.
    private static let cursor: [UInt8] = {
        let rows = [
            "X           ", "XX          ", "X.X         ", "X..X        ", "X...X       ",
            "X....X      ", "X.....X     ", "X......X    ", "X.......X   ", "X........X  ",
            "X.....XXXXX ", "X..X..X     ", "X.X X..X    ", "XX  X..X    ", "X    X..X   ",
            "     X..X   ", "      X..X  ", "      X..X  ", "       XX   ",
        ]
        let pixels: [Character: [UInt8]] = [
            "X": [255, 255, 255, 255], ".": [0, 0, 0, 255], " ": [0, 0, 0, 0],
        ]
        let header: [UInt8] = [Bin.cursor.rawValue, 0, 0, 12, 0, UInt8(rows.count), 0, 0, 0, 0, 0, 0, 0, 1]
        return header + rows.flatMap { $0.flatMap { pixels[$0, default: [0, 0, 0, 0]] } }
    }()
}

/// What stands in for the decoder: an update's bytes are the stand-in desktop's state, and
/// its picture is drawn from them, in a buffer of the kind a decoder puts out.
actor StandInDecoder: VideoDecoder {
    private let show: @Sendable (VideoToolboxAV1Decoder.Picture) async throws(DecoderFault) -> Void
    /// How often the stream was lost, as the desktop counted when it last was.
    private var lost = 0

    init(show: @escaping @Sendable (VideoToolboxAV1Decoder.Picture) async throws(DecoderFault) -> Void) {
        self.show = show
    }

    func begin(codec: String) async throws(DecoderFault) {
        guard codec == StandInDaemon.codec else {
            throw DecoderFault("the codec \(codec) is not the stand-in's")
        }
    }

    func decode(_ update: VideoUpdate) async throws(DecoderFault) -> Decoded {
        let desktop: StandInDesktop
        do { desktop = try JSONDecoder().decode(StandInDesktop.self, from: Data(update.picture)) } catch {
            throw DecoderFault("an update that is no stand-in desktop: \(error)")
        }
        // The desktop was told to make the decoder lose the stream: a delta is lost, once
        // for each telling, and a keyframe is decoded as ever.
        let told = desktop.loses > lost
        lost = desktop.loses
        if told, update.coding == .delta { return .lost }
        let image = try StandInDecoder.picture(of: desktop, update.coding)
        try await show(.init(image: image, version: update.version, pipe: update.pipe))
        return .shown
    }

    /// The desktop's picture: its edge and its corners marked, so a picture cut short or
    /// stretched shows; a grid a hundred pixels apart; what the desktop holds, in words;
    /// and a cross where the pointer is.
    private static func picture(
        of desktop: StandInDesktop, _ coding: Coding
    ) throws(DecoderFault) -> CVPixelBuffer {
        let (width, height) = (desktop.width, desktop.height)
        var made: CVPixelBuffer?
        let attributes =
            [
                kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary,
                kCVPixelBufferCGBitmapContextCompatibilityKey: true,
            ] as CFDictionary
        let status = CVPixelBufferCreate(
            kCFAllocatorDefault, width, height, kCVPixelFormatType_32BGRA, attributes, &made)
        guard status == kCVReturnSuccess, let buffer = made else {
            throw DecoderFault("no buffer for a picture of \(width) x \(height) (\(status))")
        }
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard
            let context = CGContext(
                data: CVPixelBufferGetBaseAddress(buffer), width: width, height: height,
                bitsPerComponent: 8, bytesPerRow: CVPixelBufferGetBytesPerRow(buffer),
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue
                    | CGBitmapInfo.byteOrder32Little.rawValue)
        else { throw DecoderFault("a picture of \(width) x \(height) cannot be drawn in") }

        // From the top left, as a desktop's pixels are counted.
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: 1, y: -1)
        let (w, h) = (CGFloat(width), CGFloat(height))
        let grey = { (white: CGFloat) in CGColor(red: white, green: white, blue: white, alpha: 1) }
        context.setFillColor(CGColor(red: 0.09, green: 0.12, blue: 0.2, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: w, height: h))
        context.setFillColor(grey(0.3))
        for x in stride(from: 0, to: width, by: 100) {
            context.fill(CGRect(x: CGFloat(x), y: 0, width: 1, height: h))
        }
        for y in stride(from: 0, to: height, by: 100) {
            context.fill(CGRect(x: 0, y: CGFloat(y), width: w, height: 1))
        }
        // The outermost pixels, white; and a colour in each corner.
        context.setFillColor(grey(1))
        for edge in [
            CGRect(x: 0, y: 0, width: w, height: 2), CGRect(x: 0, y: h - 2, width: w, height: 2),
            CGRect(x: 0, y: 0, width: 2, height: h), CGRect(x: w - 2, y: 0, width: 2, height: h),
        ] {
            context.fill(edge)
        }
        let corner = min(w, h, 40)
        for (x, y, red, green, blue) in [
            (0, 0, 1.0, 0.2, 0.2), (w - corner, 0, 0.2, 0.9, 0.3), (0, h - corner, 0.3, 0.5, 1.0),
            (w - corner, h - corner, 1.0, 0.85, 0.2),
        ] {
            context.setFillColor(CGColor(red: red, green: green, blue: blue, alpha: 1))
            context.fill(CGRect(x: x, y: y, width: corner, height: corner))
        }

        let named: [UInt8: String] = [1: "left", 2: "middle", 3: "right", 8: "back", 9: "forward"]
        let buttons = { (numbers: [UInt8]) in
            numbers.map { named[$0] ?? "\($0)" }.joined(separator: " ")
        }
        let hex = { (keysym: UInt32) in "0x" + String(keysym, radix: 16) }
        let tenths = { (pixels: Double) in String(format: "%.1f", pixels) }
        let lines = [
            "stand-in desktop  \(width) x \(height)",
            "sizes asked: \(desktop.resizes)   told to lose: \(desktop.loses)",
            "picture \(desktop.picture), \(coding == .key ? "a keyframe" : "a delta")",
            desktop.pointer.count == 2
                ? "pointer at \(desktop.pointer[0]), \(desktop.pointer[1])" : "pointer: not told yet",
            "buttons held: \(buttons(desktop.buttons))   last: \(buttons(desktop.lastButton))"
                + "   presses: \(desktop.presses)",
            "scrolled: \(tenths(desktop.scrolled[0])), \(tenths(desktop.scrolled[1]))",
            "keys held: \(desktop.keys.map(hex).joined(separator: " "))   presses: \(desktop.keyPresses)",
            "last key: \(desktop.lastKey.map(hex).joined())   repeats: \(desktop.keyRepeats)"
                + "   copies: \(desktop.copies)",
            "typed:",
            "  " + desktop.lineBefore,
            "  " + desktop.line + "_",
        ]
        let size = max(14, h / 30)
        let font = CTFontCreateWithName("Menlo" as CFString, size, nil)
        context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
        for (at, text) in lines.enumerated() {
            let line = CTLineCreateWithAttributedString(
                NSAttributedString(
                    string: text,
                    attributes: [
                        NSAttributedString.Key(kCTFontAttributeName as String): font,
                        NSAttributedString.Key(kCTForegroundColorAttributeName as String): grey(0.95),
                    ]))
            context.textPosition = CGPoint(x: corner + size, y: corner + size * 1.5 * CGFloat(at + 1))
            CTLineDraw(line, context)
        }

        if desktop.pointer.count == 2 {
            let (x, y) = (CGFloat(desktop.pointer[0]), CGFloat(desktop.pointer[1]))
            let held = !desktop.buttons.isEmpty
            context.setFillColor(
                held ? CGColor(red: 1, green: 0.3, blue: 0.3, alpha: 1) : CGColor(red: 0.3, green: 1, blue: 0.6, alpha: 1))
            context.fill(CGRect(x: x, y: 0, width: 1, height: h))
            context.fill(CGRect(x: 0, y: y, width: w, height: 1))
            let ring = size * (held ? 1.2 : 0.6)
            context.fillEllipse(in: CGRect(x: x - ring, y: y - ring, width: ring * 2, height: ring * 2))
        }
        return buffer
    }
}
