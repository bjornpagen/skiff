import CoreGraphics
import CoreText
import CoreVideo
import Foundation
import Skiff
import SkiffVideoToolbox
import SkiffWire

/// Stand-in desktop state rendered directly into a `CVPixelBuffer` for simulator smoke testing.
struct StandInDesktop: Codable, Equatable, Sendable {
    var width = 1280
    var height = 720
    var resizes = 0
    var pointer: [Int] = []
    var buttons: [String] = []
    var lastButton = ""
    var presses = 0
    var scrolled: [Double] = [0, 0]
    var keys: [String] = []
    var lastKey = ""
    var keyPresses = 0
    var keyRepeats = 0
    var line = ""
    var lineBefore = ""
    var copies = 0
    var picture = 0
    var loses = 0

    mutating func commit(_ text: String) {
        for scalar in text.unicodeScalars {
            if scalar == "\n" {
                lineBefore = line
                line = ""
            } else {
                line.unicodeScalars.append(scalar)
            }
        }
    }

    mutating func deleteBackward(_ count: UInt32) {
        for _ in 0..<count where !line.isEmpty {
            line.removeLast()
        }
    }
}

/// Stand-in daemon speaking full `SkiffWire` protocol for simulator testing without a remote server.
actor StandInDaemon {
    static let codec: Codec = {
        do throws(ProtocolError) {
            return try Codec("av01.0.08M.08")
        } catch {
            preconditionFailure("valid AV1 codec failed: \(error)")
        }
    }()

    private let control = Played()
    private var incoming = Framer()
    private var desktop = StandInDesktop()

    private enum Sent {
        case taken
        case untaken(UInt32)
    }

    private enum Lane {
        case none
        case attached(Played)
    }

    private var lane = Lane.none
    private var wanted = false
    private var changed = true
    private var keyframe = true
    private var sent = Sent.taken
    private var nextVersion: UInt32 = 1

    init() async {
        let open = Open(capability: Daemon.capability(), codec: Self.codec, schema: .current)
        if let encoded = try? Down.open(open).encodeFramed() {
            await control.feed(encoded)
        }
        if let cursor = Self.arrowCursor(), let encoded = try? Down.cursor(.image(cursor)).encodeFramed() {
            await control.feed(encoded)
        }
    }

    nonisolated var transport: ReplayTransport {
        ReplayTransport(control: ReplayedStream(played: control) { await self.hear($0) }) {
            let lane = Played()
            return ReplayedStream(played: lane) { await self.attach(lane, openingBytes: $0) }
        }
    }

    private func attach(_ lane: Played, openingBytes: Data) async {
        self.lane = .attached(lane)
        var framer = Framer()
        framer.push(openingBytes)
        if let payload = try? framer.nextFrame(),
            let opening = try? LaneOpening.decode(payload),
            opening.holds == .nothing
        {
            keyframe = true
        }
        (changed, sent) = (true, .taken)
        if let attached = try? Down.laneAttached.encodeFramed() {
            await control.feed(attached)
        }
        await send()
    }

    private func hear(_ data: Data) async {
        incoming.push(data)
        while let payload = try? incoming.nextFrame() {
            guard let up = try? Up.decode(payload) else { continue }
            await obey(up)
        }
        await send()
    }

    private func obey(_ up: Up) async {
        let before = desktop
        switch up {
        case .pointer(let event):
            let at: Point?
            let buttons: [ButtonChange]
            let scroll: Scroll?
            switch event {
            case .move(let m):
                at = m.at
                buttons = m.buttons
                scroll = m.scroll
            case .buttons(let b):
                at = nil
                buttons = b.buttons
                scroll = b.scroll
            case .scroll(let s):
                at = nil
                buttons = []
                scroll = s
            }
            if let at {
                desktop.pointer = [Int(at.x >> 8), Int(at.y >> 8)]
            }
            for change in buttons {
                let name = "\(change.button)"
                desktop.buttons.removeAll { $0 == name }
                if change.state == .pressed {
                    desktop.buttons.append(name)
                    desktop.lastButton = name
                    desktop.presses += 1
                }
            }
            if let scroll {
                switch scroll {
                case .continuous(.move(let m)):
                    desktop.scrolled[0] += Double(m.dx) / 256.0
                    desktop.scrolled[1] += Double(m.dy) / 256.0
                case .continuous(.stop):
                    break
                case .discrete(let d):
                    desktop.scrolled[0] += Double(d.dx120) / 120.0
                    desktop.scrolled[1] += Double(d.dy120) / 120.0
                }
            }

        case .keyboardEnter(let enter):
            desktop.keys = enter.pressed.map(\.domCode)

        case .key(let key):
            let code = key.usage.domCode
            let chord = desktop.keys.contains("ControlLeft") || desktop.keys.contains("ControlRight")
            switch key.state {
            case .released:
                desktop.keys.removeAll { $0 == code }
            case .pressed:
                if !desktop.keys.contains(code) { desktop.keys.append(code) }
                desktop.lastKey = code
                desktop.keyPresses += 1
                await handleKeyText(key.usage, chord: chord)
            case .repeated:
                desktop.keyRepeats += 1
                await handleKeyText(key.usage, chord: chord)
            }

        case .leave:
            desktop.buttons = []
            desktop.keys = []

        case .textCommit(let commit):
            desktop.commit(commit.text)
            await checkCommandLine()

        case .deliver(let delivery):
            // The stand-in has a single text field and no addressable windows or image sink.
            guard delivery.target == nil, case .text(let text) = delivery.payload else { break }
            desktop.commit(text)
            if delivery.submit {
                desktop.commit("\n")
                await checkCommandLine()
            }

        case .textDelete(let del):
            desktop.deleteBackward(del.beforeCount)

        case .display(let wish):
            let w = Int(wish.width)
            let h = Int(wish.height)
            if w != desktop.width || h != desktop.height {
                keyframe = true
                desktop.resizes += 1
            }
            desktop.width = w
            desktop.height = h

        case .watch(.watching(let holds)):
            wanted = true
            if holds == .nothing { keyframe = true }
            changed = true

        case .watch(.off):
            wanted = false

        case .took(let version):
            if case .untaken(version) = sent { sent = .taken }

        case .selection, .audio, .mic, .micPacket, .tablet:
            break
        }
        if desktop != before { changed = true }
    }

    private func handleKeyText(_ usage: KeyUsage, chord: Bool) async {
        if chord, usage == .keyC {
            desktop.copies += 1
            let text = "copied from stand-in desktop, \(desktop.copies)"
            if let rep = try? Representation.text(mime: ClipboardMIME.plainText, text),
                let sel = try? Selection(representations: [rep]),
                let encoded = try? Down.selection(sel).encodeFramed()
            {
                await control.feed(encoded)
            }
            return
        }
        if chord { return }
        switch usage {
        case .backspace:
            desktop.deleteBackward(1)
        case .enter, .numpadEnter:
            desktop.commit("\n")
            await checkCommandLine()
        case .space:
            desktop.commit(" ")
        default:
            if usage.domCode.hasPrefix("Key"), let ch = usage.domCode.last {
                desktop.commit(ch.lowercased())
            } else if usage.domCode.hasPrefix("Digit"), let ch = usage.domCode.last {
                desktop.commit(String(ch))
            }
        }
    }

    private func checkCommandLine() async {
        switch desktop.lineBefore {
        case "lose":
            desktop.loses += 1
        case "end":
            if let detail = try? Failure("stand-in was told to end"),
                let encoded = try? Down.ended(.refused(detail)).encodeFramed()
            {
                await control.feed(encoded)
            }
        default:
            break
        }
    }

    private func send() async {
        guard case .attached(let lane) = lane, wanted, changed, case .taken = sent,
            let state = try? JSONEncoder().encode(desktop),
            let frame = try? Frame(
                version: nextVersion,
                coding: keyframe ? .key : .delta,
                pipeUs: 0,
                av1: state),
            let encoded = try? frame.encodeFramed()
        else { return }
        (changed, keyframe) = (false, false)
        sent = .untaken(nextVersion)
        nextVersion &+= 1
        desktop.picture += 1
        await lane.feed(encoded)
    }

    private static func arrowCursor() -> CursorImage? {
        let rows = [
            "X           ", "XX          ", "X.X         ", "X..X        ", "X...X       ",
            "X....X      ", "X.....X     ", "X......X    ", "X.......X   ", "X........X  ",
            "X.....XXXXX ", "X..X..X     ", "X.X X..X    ", "XX  X..X    ", "X    X..X   ",
            "     X..X   ", "      X..X  ", "      X..X  ", "       XX   ",
        ]
        // Premultiplied BGRA8.
        let pixels: [Character: [UInt8]] = [
            "X": [255, 255, 255, 255],
            ".": [0, 0, 0, 255],
            " ": [0, 0, 0, 0],
        ]
        let bgra = Data(rows.flatMap { $0.flatMap { pixels[$0] ?? [0, 0, 0, 0] } })
        return try? CursorImage(width: 12, height: UInt32(rows.count), hotX: 0, hotY: 0, bgra: bgra)
    }
}

actor StandInDecoder: VideoDecoder {
    private let show: @Sendable (VideoToolboxAV1Decoder.Picture) async throws(DecoderFault) -> Void
    private var lost = 0

    init(
        show: @escaping @Sendable (VideoToolboxAV1Decoder.Picture) async throws(DecoderFault) -> Void
    ) {
        self.show = show
    }

    func configure(codec: Codec) async throws(DecoderFault) {}

    func decode(_ frame: Frame) async throws(DecoderFault) -> Decoded {
        let desktop: StandInDesktop
        do {
            desktop = try JSONDecoder().decode(StandInDesktop.self, from: frame.av1)
        } catch {
            throw DecoderFault("frame is not a stand-in desktop: \(error)")
        }
        let told = desktop.loses > lost
        lost = desktop.loses
        if told, frame.coding == .delta { return .lost }
        let image = try Self.picture(of: desktop, frame.coding)
        try await show(.init(image: image, version: frame.version, pipeUs: frame.pipeUs))
        return .shown
    }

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
            throw DecoderFault("no buffer for \(width) x \(height) (\(status))")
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
        else { throw DecoderFault("cannot create CGContext for \(width) x \(height)") }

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

        let lines = [
            "stand-in desktop  \(width) x \(height)",
            "sizes asked: \(desktop.resizes)   told to lose: \(desktop.loses)",
            "picture \(desktop.picture), \(coding == .key ? "keyframe" : "delta")",
            desktop.pointer.count == 2
                ? "pointer at \(desktop.pointer[0]), \(desktop.pointer[1])" : "pointer: none",
            "buttons: \(desktop.buttons.joined(separator: " "))  presses: \(desktop.presses)",
            String(format: "scrolled: %.1f, %.1f", desktop.scrolled[0], desktop.scrolled[1]),
            "keys: \(desktop.keys.joined(separator: " "))  presses: \(desktop.keyPresses)",
            "last: \(desktop.lastKey)  repeats: \(desktop.keyRepeats)  copies: \(desktop.copies)",
            "typed: \(desktop.lineBefore) | \(desktop.line)_",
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
            context.textPosition = CGPoint(x: 40 + size, y: 40 + size * 1.5 * CGFloat(at + 1))
            CTLineDraw(line, context)
        }
        return buffer
    }
}
