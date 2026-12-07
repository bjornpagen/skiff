// What a native viewer's screen decides, apart from any window: where the picture is drawn,
// whether anybody sees it, how the cursor is drawn, and what a hardware keyboard, a mouse
// and fingers say to the daemon. Each is held to what it must keep over generated cases,
// and its numbers to the page's files they are read from.
import Testing

@testable import Voxl

extension Xorshift {
    /// A number from `low` to `high`.
    fileprivate mutating func double(_ low: Double, _ high: Double) -> Double {
        low + (high - low) * Double(next() >> 11) / Double(1 << 53)
    }

    fileprivate mutating func desk() throws -> Desk {
        try Desk(width: range(1, 5000), height: range(1, 5000))
    }

    fileprivate mutating func place(in surface: Surface) throws -> Place {
        try Place(
            x: double(surface.left - 20, surface.left + surface.width + 20),
            y: double(surface.top - 20, surface.top + surface.height + 20))
    }
}

/// What the desktop holds, as the commands it was sent leave it.
private struct Desktop {
    var keys: Set<Keysym> = []
    var buttons: Set<PointerButton> = []
    var pointer: (x: Int16, y: Int16)?
    var scrolled: (dx: Double, dy: Double, messages: Int) = (0, 0, 0)

    mutating func hear(_ command: Command) {
        switch command {
        case .move(let x, let y): pointer = (x, y)
        case .button(let button, .down): buttons.insert(button)
        case .button(let button, .up): buttons.remove(button)
        case .scroll(let dx, let dy):
            let pixels = { (p: Pixels) in Double(p.tenths) / 10 * (p.negative ? -1 : 1) }
            scrolled = (scrolled.dx + pixels(dx), scrolled.dy + pixels(dy), scrolled.messages + 1)
        case .key(let keysym, .down): keys.insert(keysym)
        case .key(let keysym, .up): keys.remove(keysym)
        case .key(_, .repeat): break
        case .releaseAll:
            keys = []
            buttons = []
        case .clipboard, .video, .audio, .mic, .resize: break
        }
    }

    mutating func hear(_ says: [Say]) throws {
        for say in says {
            guard case .command(let command) = say else {
                throw Vector.Missing(description: "\(say): no command")
            }
            hear(command)
        }
    }
}

@Suite struct ScreenFit {
    /// The picture is drawn in its window as the page lays its surface out: in its own
    /// shape, in the middle, inside the window, its height a whole number of the display's
    /// pixels, and the largest such: a pixel taller would not fit.
    @Test func thePictureIsTheLargestOfItsShapeThatFitsItsWindow() throws {
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        var clamped = 0
        for _ in 0..<4000 {
            let desk = try rng.desk()
            let window = WindowSize(width: rng.double(1, 3000), height: rng.double(1, 3000))
            let pixelsPerPoint = Double(rng.range(1, 4))
            let fit = try Fit(desk, in: window, pixelsPerPoint: pixelsPerPoint)
            let surface = fit.surface
            let (deskWidth, deskHeight) = (Double(desk.width), Double(desk.height))
            let close = { (a: Double, b: Double) in abs(a - b) <= 1e-9 * max(1, abs(a), abs(b)) }

            #expect(close(surface.width, deskWidth * fit.scale))
            #expect(close(surface.height, deskHeight * fit.scale))
            #expect(close(surface.left * 2 + surface.width, window.width))
            #expect(close(surface.top * 2 + surface.height, window.height))
            let pixels = surface.height * pixelsPerPoint
            #expect(close(pixels, pixels.rounded()), "\(desk) in \(window)")
            // A window under a pixel of the picture's shape still draws one pixel.
            if pixels.rounded() == 1 {
                clamped += 1
                continue
            }
            #expect(surface.width <= window.width * (1 + 1e-9))
            #expect(surface.height <= window.height * (1 + 1e-9))
            let taller = (pixels.rounded() + 1) / pixelsPerPoint
            #expect(
                taller > window.height * (1 - 1e-9)
                    || taller / deskHeight * deskWidth > window.width * (1 - 1e-9),
                "\(desk) in \(window)")
        }
        #expect(clamped < 400)
    }

    /// A desktop of the window's own pixels, which is what dynamic resolution asks for, is
    /// drawn a desktop pixel to a display pixel, over the whole window: on a display of one
    /// or two pixels a point, where the page's arithmetic is exact.
    @Test func aDesktopOfTheWindowsPixelsIsDrawnPixelForPixel() throws {
        var rng = Xorshift(0xD1B5_4A32_D192_ED03)
        for _ in 0..<2000 {
            let pixelsPerPoint = Double(rng.range(1, 3))
            let window = WindowSize(
                width: Double(rng.range(1, 6000)) / pixelsPerPoint,
                height: Double(rng.range(1, 6000)) / pixelsPerPoint)
            var size = DesktopSize(scale: pixelsPerPoint)
            guard case .resize(let width, let height)? = size.ask(for: window).first else {
                Issue.record("\(window) asks for no desktop")
                continue
            }
            let desk = try Desk(width: Int(width), height: Int(height))
            let fit = try Fit(desk, in: window, pixelsPerPoint: pixelsPerPoint)
            #expect(fit.scale == 1 / pixelsPerPoint)
            #expect(
                fit.surface
                    == (try Surface(left: 0, top: 0, width: window.width, height: window.height)))
        }
    }

    /// A window or a display that is no size has no fit, and none is a trap.
    @Test func aWindowThatIsNoSizeHasNoFit() throws {
        let desk = try Desk(width: 1920, height: 1080)
        let whole = WindowSize(width: 800, height: 600)
        let none = [Double.nan, .infinity, -.infinity]
        for bad in none {
            for window in [WindowSize(width: bad, height: 600), WindowSize(width: 800, height: bad)] {
                #expect(throws: NotASize.self) { try Fit(desk, in: window, pixelsPerPoint: 2) }
            }
        }
        for bad in none + [0, -2] {
            #expect(throws: NotASize.self) { try Fit(desk, in: whole, pixelsPerPoint: bad) }
        }
    }
}

@Suite struct ScreenSight {
    /// A screen is shown while it is in a window, its app in the foreground, and it has a
    /// size. Whatever its sight becomes, in any order, a session that heard what each
    /// change says knows what the screen is now: whether its picture is wanted, the window
    /// it is shown in, and, each time it was hidden, that everything held is let go; and
    /// each time it is shown again, once the picture is wanted, that the stream is to start
    /// over. A session is never told a window that is no size, nor that the picture is
    /// wanted before it was told the window.
    @Test func aSessionToldEachChangeKnowsWhatIsSeen() throws {
        var rng = Xorshift(0xA076_1D64_78BD_642F)
        let sizes: [Double] = [0, 320, 768, 1024.5]
        var seen: [String: Int] = [:]
        for _ in 0..<300 {
            var sight = Sight.hidden
            var wants = false
            var window: WindowSize?
            for _ in 0..<40 {
                let (inWindow, inForeground) = (rng.below(5) != 0, rng.below(5) != 0)
                let size = WindowSize(width: sizes[rng.below(4)], height: sizes[rng.below(4)])
                let sized = size.width > 0 && size.height > 0
                let next = Sight(inWindow: inWindow, inForeground: inForeground, size: size)
                #expect(next == (inWindow && inForeground && sized ? .shown(size) : .hidden))
                let inputs = sight.inputs(becoming: next)
                var (released, over) = (0, 0)
                for input in inputs {
                    switch input {
                    case .wantsVideo(let on):
                        #expect(on != wants, "said only when it changed")
                        wants = on
                        if on { #expect(window == size, "wanted before its window was told") }
                    case .window(let told):
                        #expect(told.width > 0 && told.height > 0)
                        window = told
                    case .say(.command(.releaseAll)): released += 1
                    case .startOver:
                        #expect(wants, "the stream started over for a screen nobody sees")
                        over += 1
                    case .say, .wantsSound: Issue.record("\(input) is not a sight's to say")
                    }
                }
                #expect(wants == (next != .hidden))
                let hid = sight != .hidden && next == .hidden
                #expect(released == (hid ? 1 : 0))
                #expect(over == (sight == .hidden && next != .hidden ? 1 : 0))
                if case .shown(let size) = next { #expect(window == size) }
                if sight == next { #expect(inputs.isEmpty) }
                seen[next != .hidden ? "seen" : sized ? "hidden" : "no size", default: 0] += 1
                sight = next
            }
        }
        #expect(seen.count == 3 && seen.values.allSatisfy { $0 > 500 }, "\(seen)")
    }
}

@Suite struct ScreenCursor {
    /// The bounds of a drawn cursor are the page's (`MIN_CURSOR_PX` and `MAX_CURSOR_PX` in
    /// web/src/client/cursor.ts, read from that file).
    @Test func theBoundsAreThePages() throws {
        let cursor = try source("web/src/client/cursor.ts")
        let least = try #require(cursor.firstMatch(of: /const MIN_CURSOR_PX = (\d+);/))
        let most = try #require(cursor.firstMatch(of: /const MAX_CURSOR_PX = (\d+);/))
        #expect(Double(least.1) == Cursor.Image.drawnLeast)
        #expect(Double(most.1) == Cursor.Image.drawnMost)
    }

    /// A cursor is drawn at the picture's scale where that keeps its longer side inside the
    /// bounds, and at the nearer bound where it does not; each side is a whole number of
    /// points, at least one; and its hot spot is drawn inside it, at the same scale.
    @Test func aCursorIsDrawnAtThePicturesScaleInsideTheBounds() throws {
        var rng = Xorshift(0xE703_7ED1_A0B4_28DB)
        var seen: [String: Int] = [:]
        for _ in 0..<4000 {
            let (width, height) = (UInt16(rng.range(1, 300)), UInt16(rng.range(1, 300)))
            let image = Cursor.Image(
                width: width, height: height, hotX: UInt16(rng.below(Int(width))),
                hotY: UInt16(rng.below(Int(height))), serial: 0, rgba: [])
            let scale = rng.double(0.05, 4)
            let drawn = image.drawn(atScale: scale)
            let (longer, drawnLonger) = (Double(max(width, height)), max(drawn.width, drawn.height))
            let (least, most) = (Cursor.Image.drawnLeast, Cursor.Image.drawnMost)

            #expect((least...most).contains(drawnLonger), "\(image) at \(scale)")
            let natural = longer * scale
            let by = natural < least ? least / longer : natural > most ? most / longer : scale
            seen[natural < least ? "raised" : natural > most ? "lowered" : "as it is", default: 0] += 1
            for (side, drawnSide) in [(width, drawn.width), (height, drawn.height)] {
                #expect(drawnSide >= 1 && drawnSide == drawnSide.rounded())
                #expect(abs(drawnSide - max(1, Double(side) * by)) <= 0.5)
            }
            for (hot, drawnHot, within) in [
                (image.hotX, drawn.hotX, drawn.width), (image.hotY, drawn.hotY, drawn.height),
            ] {
                #expect(drawnHot == drawnHot.rounded() && (0...within).contains(drawnHot))
                #expect(abs(drawnHot - Double(hot) * by) <= 0.5)
            }
        }
        #expect(seen.count == 3 && seen.values.allSatisfy { $0 > 100 }, "\(seen)")
    }
}

@Suite struct ScreenKeyboard {
    private static let modifiers: [String: Modifier] = [
        "Control": .control, "Shift": .shift, "Alt": .alt, "Meta": .meta,
    ]

    /// The tables name each key once, in the page's vocabulary: every key that types
    /// nothing has a keysym under either shortcut key, by a name the page's tables have or
    /// as the modifier its code says it is; the letters and digits are the keys of their
    /// codes; and a key with a name has a code.
    @Test func eachKeyHasItsCodeAndEachNameItsKeysym() throws {
        #expect(Set(HIDKey.codes.values).count == HIDKey.codes.count)
        #expect(HIDKey.codes.count > 100)
        for (usage, name) in HIDKey.names {
            let code = try #require(HIDKey.codes[usage], "\(name)")
            let event = KeyEvent(code: code, key: name)
            for shortcut in [ShortcutKey.command, .control] {
                #expect(Keys(shortcut: shortcut).keysym(event) != nil, "\(code)")
            }
            if let modifier = ScreenKeyboard.modifiers[name] {
                #expect(Voxl.modifier(of: event) == modifier, "\(code)")
                #expect(code.hasPrefix(name) && (code.hasSuffix("Left") || code.hasSuffix("Right")))
            } else {
                #expect(KeyTable.named[name] != nil, "\(code)")
                #expect(Voxl.modifier(of: event) == nil, "\(code)")
            }
        }
        // Every key whose code says it is a modifier is named as one.
        for (usage, code) in HIDKey.codes
        where KeyTable.modifierByCode.contains(where: { code.hasPrefix($0.prefix) }) {
            #expect(ScreenKeyboard.modifiers[try #require(HIDKey.names[usage])] != nil, "\(code)")
        }
        for (at, letter) in "abcdefghijklmnopqrstuvwxyz".enumerated() {
            #expect(HIDKey.codes[0x04 + at] == "Key\(letter.uppercased())")
        }
        for (at, digit) in "1234567890".enumerated() {
            #expect(HIDKey.codes[0x1E + at] == "Digit\(digit)")
            #expect(HIDKey.codes[0x59 + at] == "Numpad\(digit)")
        }
    }

    /// A key's `key` is its name if it has one, whatever it types; else the text it types;
    /// else, where that is no text, the text it types with no modifier; else it is no key
    /// the desktop is sent.
    @Test func aKeyIsNamedOrIsTheTextItTypes() throws {
        var rng = Xorshift(0x8EBC_6AF0_9C88_C6E3)
        let texts = ["a", "A", "å", "€", "ß", "1", "+", " ", "日"]
        let none = ["", "\u{01}", "\u{1B}", "\u{7F}", "\u{F700}", "\u{F704}", "a\u{08}"]
        for usage in HIDKey.codes.keys {
            let (text, other) = (texts[rng.below(texts.count)], texts[rng.below(texts.count)])
            let nothing = none[rng.below(none.count)]
            if let name = HIDKey.names[usage] {
                #expect(HIDKey.key(usage: usage, typed: text, unmodified: other) == name)
                #expect(HIDKey.key(usage: usage, typed: nothing, unmodified: nothing) == name)
                continue
            }
            #expect(HIDKey.key(usage: usage, typed: text, unmodified: other) == text)
            #expect(HIDKey.key(usage: usage, typed: nothing, unmodified: other) == other)
            let unidentified = HIDKey.key(usage: usage, typed: nothing, unmodified: nothing)
            #expect(unidentified == HIDKey.unidentified)
            let event = KeyEvent(code: try #require(HIDKey.codes[usage]), key: unidentified)
            if KeyTable.byCode[event.code] == nil {
                #expect(Keys(shortcut: .command).keysym(event) == nil)
            }
        }
    }

    /// Whatever keys a keyboard presses and lets go, in any order, with whatever modifiers
    /// it says are held (those of its keys, and ones held as its focus came, which no key
    /// of its pressed), and wherever its focus is lost: once it holds no key, the desktop
    /// holds none. And a key that types, pressed with no modifier, presses the keysym of
    /// what it types.
    @Test func theDesktopHoldsNothingOnceTheKeyboardHoldsNothing() throws {
        var rng = Xorshift(0x5899_65CC_7537_4CC3)
        let usages = Array(HIDKey.codes.keys).sorted() + [0x03, 0x74, 0xFF]
        let modifierOf: [Int: Modifier] = [
            0xE0: .control, 0xE1: .shift, 0xE2: .alt, 0xE3: .meta,
            0xE4: .control, 0xE5: .shift, 0xE6: .alt, 0xE7: .meta,
        ]
        var seen: [String: Int] = [:]
        for run in 0..<400 {
            var keyboard = DeviceKeyboard(shortcut: run % 2 == 0 ? .command : .control)
            var desktop = Desktop()
            var down: [Int] = []
            for _ in 0..<rng.range(1, 60) {
                switch rng.below(10) {
                case 0..<5:
                    // A modifier or the paste's key as often as any other key.
                    let usage = [usages[rng.below(usages.count)], 0xE0 + rng.below(8), 0x19][rng.below(3)]
                    if down.contains(usage) { continue }
                    var flags = Set(down.compactMap { modifierOf[$0] })
                    if rng.below(6) == 0 { flags.insert(Modifier.allCases[rng.below(4)]) }
                    if rng.below(2) == 0, let own = modifierOf[usage] { flags.insert(own) }
                    let letter = usage == 0x19 ? "v" : "x"
                    let says = keyboard.pressed(
                        usage: usage, typed: flags.contains(.control) ? "\u{16}" : letter,
                        unmodified: letter, flags: flags)
                    if HIDKey.codes[usage] == nil {
                        #expect(says.isEmpty)
                        seen["no key", default: 0] += 1
                        continue
                    }
                    if flags.isEmpty, HIDKey.names[usage] == nil {
                        // After whatever lets go a modifier the keyboard no longer says.
                        let typed = KeyTable.character(try #require(letter.unicodeScalars.first))
                        #expect(says.last == .command(.key(typed, .down)))
                        seen["typed alone", default: 0] += 1
                    }
                    try desktop.hear(says)
                    down.append(usage)
                    seen["pressed", default: 0] += 1
                case 5..<8:
                    guard !down.isEmpty else { continue }
                    try desktop.hear(keyboard.released(usage: down.remove(at: rng.below(down.count))))
                    seen["released", default: 0] += 1
                case 8:
                    // A key the viewer never saw pressed.
                    let usage = usages[rng.below(usages.count)]
                    if down.contains(usage) { continue }
                    try desktop.hear(keyboard.released(usage: usage))
                    seen["released unpressed", default: 0] += 1
                default:
                    try desktop.hear(keyboard.lost())
                    down = []
                    #expect(desktop.keys.isEmpty)
                    seen["lost", default: 0] += 1
                }
            }
            while !down.isEmpty {
                try desktop.hear(keyboard.released(usage: down.remove(at: rng.below(down.count))))
            }
            #expect(desktop.keys.isEmpty, "run \(run): \(desktop.keys)")
            if desktop.keys.isEmpty { seen["held nothing", default: 0] += 1 }
        }
        let needed = ["pressed", "released", "released unpressed", "lost", "no key", "typed alone"]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 50 }, "\(seen)")
        #expect(seen["held nothing"] == 400)
    }

    /// The system says a held key is down once for its press and once more for each
    /// repeat. Over generated presses, releases, lost focus and words of the system's, of
    /// keys held and not: a key's first word since its press says nothing; each word after
    /// it, of a key that is no modifier and types something, says that key's repeat and
    /// nothing else while the desktop holds the key, and presses it where the desktop let
    /// it go (Command's release lets every key go, as the page has it); a word of any
    /// other key says nothing. And nothing is said that the system did not say: the
    /// repeats are as many as its words after the first.
    @Test func aHeldKeyRepeatsAsOftenAsTheSystemSaysItIsDownAfterItsPress() throws {
        var rng = Xorshift(0x2545_F491_4F6C_DD1D)
        let letters = Array("abcdefghijklmnopqrstuvwxyz")
        /// A key that types, a key the system names, a key it knows by nothing, a modifier.
        let keys: [(usage: Int, unmodified: String)] =
            (0..<26).map { (0x04 + $0, String(letters[$0])) }
            + [(0x52, "UIKeyInputUpArrow"), (0x2A, "\u{8}"), (0x28, "\r"), (0x46, ""), (0x49, "")]
            + (0xE0...0xE7).map { ($0, "") }
        let modifierOf: [Int: Modifier] = [
            0xE0: .control, 0xE1: .shift, 0xE2: .alt, 0xE3: .meta,
            0xE4: .control, 0xE5: .shift, 0xE6: .alt, 0xE7: .meta,
        ]
        var seen: [String: Int] = [:]
        for run in 0..<400 {
            var keyboard = DeviceKeyboard(shortcut: run % 2 == 0 ? .command : .control)
            var desktop = Desktop()
            /// The keys held: what each pressed, and the system's words of it since.
            var down: [Int: (pressed: Keysym?, words: Int, repeats: Bool)] = [:]
            for _ in 0..<rng.range(1, 80) {
                // A key held as often as any key.
                let heldNow = down.keys.sorted()
                let other = keys[rng.below(keys.count)]
                let one = heldNow.isEmpty ? other.usage : heldNow[rng.below(heldNow.count)]
                let key = rng.below(2) == 0 ? try #require(keys.first { $0.usage == one }) : other
                switch rng.below(40) {
                case 0..<12:
                    if down[key.usage] != nil { continue }
                    let flags = Set(down.keys.compactMap { modifierOf[$0] })
                    let says = keyboard.pressed(
                        usage: key.usage, typed: flags.contains(.control) ? "\u{1}" : key.unmodified,
                        unmodified: key.unmodified, flags: flags)
                    try desktop.hear(says)
                    let pressed: Keysym? =
                        if case .command(.key(let keysym, .down))? = says.last { keysym } else { nil }
                    let repeats = modifierOf[key.usage] == nil && !key.unmodified.isEmpty
                    down[key.usage] = (pressed, 0, repeats)
                    #expect(
                        keyboard.repeatable.contains { $0.usage == key.usage } == repeats,
                        "run \(run): \(key)")
                case 12..<30:
                    let says = keyboard.systemSaidDown(usage: key.usage)
                    guard let held = down[key.usage] else {
                        #expect(says.isEmpty, "run \(run): a key not held said \(says)")
                        seen["not held", default: 0] += 1
                        continue
                    }
                    down[key.usage]?.words += 1
                    guard held.repeats, held.words > 0 else {
                        #expect(says.isEmpty, "run \(run): \(key) said \(says)")
                        seen[held.repeats ? "the press" : "no repeat", default: 0] += 1
                        continue
                    }
                    let pressed = try #require(held.pressed, "run \(run): \(key) pressed nothing")
                    if desktop.keys.contains(pressed) {
                        #expect(says == [.command(.key(pressed, .repeat))], "run \(run): \(says)")
                        seen["repeat", default: 0] += 1
                    } else {
                        #expect(says.last == .command(.key(pressed, .down)), "run \(run): \(says)")
                        #expect(!says.contains { if case .command(.key(_, .repeat)) = $0 { true } else { false } })
                        seen["pressed again", default: 0] += 1
                    }
                    try desktop.hear(says)
                case 30..<39:
                    guard down.removeValue(forKey: key.usage) != nil else { continue }
                    try desktop.hear(keyboard.released(usage: key.usage))
                    seen["released", default: 0] += 1
                default:
                    try desktop.hear(keyboard.lost())
                    down = [:]
                    #expect(keyboard.repeatable.isEmpty)
                    seen["lost", default: 0] += 1
                }
            }
            for usage in down.keys.sorted() { try desktop.hear(keyboard.released(usage: usage)) }
            #expect(desktop.keys.isEmpty, "run \(run): \(desktop.keys)")
            #expect(keyboard.repeatable.isEmpty)
        }
        let needed = ["not held", "the press", "no repeat", "repeat", "released", "lost"]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 50 }, "\(seen)")
        // The rarest: it takes Command let go under a held key, and then a word of that key.
        #expect(seen["pressed again", default: 0] > 0, "\(seen)")
    }
}

@Suite struct ScreenText {
    /// Text as a keyboard may insert it: ASCII, a newline, Latin-1, the rest of the basic
    /// plane, a combining mark, and characters past the basic plane.
    private static func text(_ rng: inout Xorshift) -> String {
        var scalars = String.UnicodeScalarView()
        for _ in 0..<rng.below(12) {
            let value: Int =
                switch rng.below(7) {
                case 0, 1: rng.range(0x20, 0x7F)
                case 2: 0x0A
                case 3: rng.range(0xA0, 0x100)
                case 4: rng.range(0x100, 0xD800)
                case 5: 0x301
                default: rng.range(0x1F600, 0x1F650)
                }
            if let scalar = Unicode.Scalar(value) { scalars.append(scalar) }
        }
        return String(scalars)
    }

    /// What typing `text` says: each code point's keysym down and up, a newline's Return.
    private static func taps(_ text: String) -> [Say] {
        text.unicodeScalars.flatMap { scalar -> [Say] in
            let keysym = scalar == "\n" ? KeyTable.enter : KeyTable.character(scalar)
            return [.command(.key(keysym, .down)), .command(.key(keysym, .up))]
        }
    }

    /// Any text a keyboard inserts is typed as its code points, in order, each tapped
    /// once, a newline as Return; and the desktop holds one key at the most on the way
    /// and none after.
    @Test func insertedTextIsItsCodePointsEachTappedOnceInOrder() throws {
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        var typed = 0
        for _ in 0..<600 {
            var keyboard = OnScreenKeyboard()
            var device = DeviceKeyboard(shortcut: .command)
            let text = ScreenText.text(&rng)
            let says = device.type(keyboard.insert(text))
            #expect(says == ScreenText.taps(text))
            #expect(says.count == 2 * text.unicodeScalars.count)
            var desktop = Desktop()
            for say in says {
                try desktop.hear([say])
                #expect(desktop.keys.count <= 1)
            }
            #expect(desktop.keys.isEmpty)
            typed += text.unicodeScalars.count
        }
        #expect(typed > 2000)
    }

    /// Over generated edits (text inserted, composed, settled, a range of what is
    /// composed replaced, deletions, the keyboard dismissed): the desktop is typed what
    /// was inserted and what was settled, each once and in order; what was composed and
    /// then replaced, deleted or dismissed is typed never; a deletion is BackSpace only
    /// when nothing is composed; and nothing is held after any edit.
    @Test func whatIsComposedIsTypedOnceItIsSettledAndNotBefore() throws {
        var rng = Xorshift(0xD1B5_4A32_D192_ED03)
        let backSpace: [Say] = [
            .command(.key(KeyTable.backspace, .down)), .command(.key(KeyTable.backspace, .up)),
        ]
        var seen: [String: Int] = [:]
        for run in 0..<400 {
            var keyboard = OnScreenKeyboard()
            var device = DeviceKeyboard(shortcut: .command)
            let type = { (typed: Typed?) in typed.map { device.type($0) } ?? [] }
            /// What is composed, as the test keeps it: by code point.
            var composing: [Unicode.Scalar] = []
            for _ in 0..<rng.range(1, 40) {
                let text = ScreenText.text(&rng)
                let says: [Say]
                let expected: [Say]
                switch rng.below(7) {
                case 0, 1:
                    says = type(keyboard.insert(text))
                    expected = ScreenText.taps(text)
                    composing = []
                    seen["inserted", default: 0] += 1
                case 2:
                    keyboard.compose(text)
                    (says, expected) = ([], [])
                    composing = Array(text.unicodeScalars)
                    seen["composed", default: 0] += 1
                case 3:
                    says = type(keyboard.settle())
                    expected = composing.flatMap { ScreenText.taps(String($0)) }
                    if !composing.isEmpty { seen["settled", default: 0] += 1 }
                    composing = []
                case 4:
                    // A range of what is composed, between two of its code points.
                    let from = rng.below(composing.count + 1)
                    let to = rng.range(from, composing.count + 1)
                    let units = { (count: Int) in
                        composing.prefix(count).reduce(0) { $0 + String($1).utf16.count }
                    }
                    says = type(keyboard.replace(units(from)..<units(to), with: text))
                    let whole = composing[..<from] + Array(text.unicodeScalars) + composing[to...]
                    expected = whole.flatMap { ScreenText.taps(String($0)) }
                    composing = []
                    seen["replaced", default: 0] += 1
                case 5:
                    says = type(keyboard.deleteBackward())
                    if composing.isEmpty {
                        expected = backSpace
                        seen["deleted on the desktop", default: 0] += 1
                    } else {
                        expected = []
                        // A character may be several code points.
                        var string = String(String.UnicodeScalarView(composing))
                        string.removeLast()
                        composing = Array(string.unicodeScalars)
                        seen["deleted of what is composed", default: 0] += 1
                    }
                default:
                    keyboard.dismissed()
                    (says, expected) = ([], [])
                    composing = []
                    seen["dismissed", default: 0] += 1
                }
                #expect(says == expected, "run \(run)")
                #expect(Array(keyboard.composing.unicodeScalars) == composing, "run \(run)")
                var desktop = Desktop()
                try desktop.hear(says)
                #expect(desktop.keys.isEmpty)
            }
        }
        let needed = [
            "inserted", "composed", "settled", "replaced", "deleted on the desktop",
            "deleted of what is composed", "dismissed",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 50 }, "\(seen)")
    }
}

@Suite struct TheKeyBar {
    /// Control's latch, tapped: a tap latches it for the next key or lets it go, and the
    /// second of two in quick succession locks it, whatever it was.
    @Test func aTapLatchesControlAndASecondInSuccessionLocksIt() {
        for latch in [Latch.off, .next, .locked] {
            #expect(latch.tapped(count: 2) == .locked)
            for count in [1, 3, 4] {
                #expect(latch.tapped(count: count) == (latch == .off ? .next : .off), "\(latch) \(count)")
            }
        }
        #expect(Latch.off.tapped(count: 1).tapped(count: 2) == .locked)
        #expect(Latch.locked.tapped(count: 1) == .off)
    }

    /// The bar's keys are Escape, Tab, the four arrows and Return, each a key of a
    /// hardware keyboard's by its usage, and Control, which it latches; and only the
    /// arrows repeat.
    @Test func theBarsKeysAreAKeyboardsKeys() throws {
        var named: [String] = []
        for key in BarKey.allCases {
            switch key.press {
            case .key(let usage):
                named.append(try #require(HIDKey.names[usage]))
            case .held(let usage):
                let name = try #require(HIDKey.names[usage])
                #expect(name.hasPrefix("Arrow"))
                named.append(name)
            case .latch: named.append("latch")
            }
        }
        #expect(
            named == ["Escape", "Tab", "latch", "ArrowLeft", "ArrowUp", "ArrowDown", "ArrowRight", "Enter"])
    }

    /// What the desktop hears of a step: each key it is pressed, in order, and whether
    /// Control was held on the desktop as it went down.
    private static func struck(_ says: [Say], on desktop: inout Desktop) throws -> [(Keysym, Bool)] {
        let control = Keysym(KeyTable.control.left)
        var struck: [(Keysym, Bool)] = []
        for say in says {
            guard case .command(let command) = say else { throw Vector.Missing(description: "\(say)") }
            if case .key(let keysym, .down) = command, keysym != control {
                struck.append((keysym, desktop.keys.contains(control)))
            }
            desktop.hear(command)
        }
        return struck
    }

    /// Control latched holds for the next key of any keyboard, and locked for every key
    /// until it is tapped again: over generated runs of the bar's keys pressed, held,
    /// repeated and let go, text and edits an on-screen keyboard typed, and Control tapped
    /// once and twice in succession, each key the desktop is pressed has Control held
    /// exactly when the latch held for it, one key lets a latch for the next key go (text
    /// of several characters lets it go at the first), and the desktop holds nothing once
    /// each key is let go.
    @Test func controlLatchedHoldsForTheNextKeyOfAnyKeyboard() throws {
        var rng = Xorshift(0x243F_6A88_85A3_08D3)
        let letters = Array("abcxyzC1 é")
        var seen: [String: Int] = [:]
        for _ in 0..<300 {
            var keyboard = DeviceKeyboard(shortcut: .command)
            var desktop = Desktop()
            /// The latch, as the test keeps it.
            var latch = Latch.off
            for _ in 0..<rng.range(1, 40) {
                /// The keys the step strikes, each a keysym.
                var keys: [Keysym] = []
                var says: [Say] = []
                switch rng.below(6) {
                case 0:
                    // A tap, or two in quick succession.
                    let taps = rng.below(2) == 0 ? [1] : [1, 2]
                    for count in taps {
                        keyboard.control = keyboard.control.tapped(count: count)
                        latch = count == 2 ? .locked : (latch == .off ? .next : .off)
                    }
                    seen["tapped \(taps.count)", default: 0] += 1
                case 1, 2:
                    let key = BarKey.allCases[rng.below(BarKey.allCases.count)]
                    let usage: Int
                    switch key.press {
                    case .key(let one), .held(let one): usage = one
                    case .latch: continue
                    }
                    says += keyboard.pressed(usage: usage, typed: "", unmodified: "", flags: [])
                    for _ in 0..<rng.below(3) { says += keyboard.repeated(usage: usage) }
                    says += keyboard.released(usage: usage)
                    let name = try #require(HIDKey.names[usage])
                    keys = [Keysym(try #require(KeyTable.named[name]))]
                    seen["bar \(key)", default: 0] += 1
                case 3, 4:
                    let text = String((0..<rng.range(1, 4)).map { _ in letters[rng.below(letters.count)] })
                    says = keyboard.type(.text(text))
                    keys = text.unicodeScalars.map(KeyTable.character)
                    seen["typed", default: 0] += 1
                default:
                    let edit = Edit.allCases[rng.below(Edit.allCases.count)]
                    says = keyboard.type(.edit(edit))
                    keys = [edit.taps]
                    seen["edited", default: 0] += 1
                }
                let struck = try TheKeyBar.struck(says, on: &desktop)
                #expect(struck.map(\.0) == keys)
                for (at, (_, controlled)) in struck.enumerated() {
                    let held = latch != .off
                    #expect(controlled == held, "\(keys) under \(latch)")
                    if held { seen["held for a key under \(latch)", default: 0] += 1 }
                    if at == 0 { latch = latch == .next ? .off : latch }
                }
                #expect(keyboard.control == latch)
                #expect(desktop.keys.isEmpty, "\(desktop.keys)")
            }
        }
        let needed = [
            "tapped 1", "tapped 2", "typed", "edited", "bar escape", "bar left", "bar enter",
            "held for a key under next", "held for a key under locked",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 50 }, "\(seen)")
    }

    /// An arrow held repeats as often as the bar says it does, and Control latched for its
    /// press holds through its repeats until it is let go.
    @Test func anArrowHeldRepeatsAsOftenAsItsClockSays() throws {
        var rng = Xorshift(0x1319_8A2E_0370_7344)
        let control = Keysym(KeyTable.control.left)
        for _ in 0..<200 {
            var keyboard = DeviceKeyboard(shortcut: .command)
            if rng.below(2) == 0 { keyboard.control = .next }
            let latched = keyboard.control == .next
            guard case .held(let usage) = BarKey.allCases[rng.range(3, 7)].press else {
                Issue.record("not an arrow")
                continue
            }
            var desktop = Desktop()
            try desktop.hear(keyboard.pressed(usage: usage, typed: "", unmodified: "", flags: []))
            #expect(desktop.keys.contains(control) == latched)
            let times = rng.below(30)
            var repeats = 0
            for _ in 0..<times {
                for say in keyboard.repeated(usage: usage) {
                    if case .command(.key(_, .repeat)) = say { repeats += 1 }
                    try desktop.hear([say])
                }
            }
            #expect(repeats == times)
            #expect(desktop.keys.contains(control) == latched)
            try desktop.hear(keyboard.released(usage: usage))
            #expect(desktop.keys.isEmpty)
            #expect(keyboard.repeated(usage: usage).isEmpty)
            #expect(keyboard.control == .off)
        }
    }
}

@Suite struct ScreenPointing {
    /// A mask's buttons are UIKit's: its first bit the primary button, which is the
    /// desktop's left, its second the secondary, the right; each of the desktop's buttons
    /// is one bit's; and a mask of several is each of them.
    @Test func aMasksButtonsAreItsBits() {
        #expect(PointerButton.down(inMask: 1) == [.left])
        #expect(PointerButton.down(inMask: 2) == [.right])
        let bits = (0..<16).map { PointerButton.down(inMask: 1 << $0) }
        #expect(bits.allSatisfy { $0.count <= 1 })
        #expect(Set(bits.flatMap { $0 }) == Set(PointerButton.allCases))
        for mask in 0..<(1 << 8) {
            let each = (0..<8).filter { mask & (1 << $0) != 0 }.map { PointerButton.down(inMask: 1 << $0) }
            #expect(PointerButton.down(inMask: mask) == each.reduce([]) { $0.union($1) })
        }
    }

    /// Wherever a mouse goes and whichever of its buttons are down, the desktop holds the
    /// buttons the mouse does, is told where the pointer is before which button changed,
    /// and has the pointer on the pixel under the mouse; and a gesture taken away leaves
    /// nothing held.
    @Test func theDesktopHoldsTheButtonsTheMouseDoes() throws {
        var rng = Xorshift(0xC2B2_AE3D_27D4_EB4F)
        var seen: [String: Int] = [:]
        for _ in 0..<200 {
            let desk = try rng.desk()
            let fit = try Fit(
                desk, in: WindowSize(width: rng.double(50, 2000), height: rng.double(50, 2000)),
                pixelsPerPoint: 2)
            var (pointer, mouse, desktop) = (Pointer(), Mouse(), Desktop())
            for _ in 0..<60 {
                if rng.below(12) == 0 {
                    for command in mouse.cancelled(pointer) { desktop.hear(command) }
                    #expect(desktop.buttons.isEmpty)
                    seen["cancelled", default: 0] += 1
                    continue
                }
                let place = try rng.place(in: fit.surface)
                let held = PointerButton.down(inMask: rng.below(4) == 0 ? rng.below(32) : rng.below(4))
                let says = mouse.at(place, holding: held, &pointer, on: fit.surface, of: desk)
                let moves = says.indices.filter { if case .move = says[$0] { true } else { false } }
                #expect(moves.isEmpty || moves == [0])
                for command in says { desktop.hear(command) }
                #expect(desktop.buttons == held)
                let under = Pointer.desk(place, on: fit.surface, of: desk)
                #expect(try #require(desktop.pointer) == under)
                seen["\(says.count - moves.count) changed", default: 0] += 1
            }
        }
        #expect(["cancelled", "0 changed", "1 changed", "2 changed"].allSatisfy { seen[$0, default: 0] > 50 }, "\(seen)")
    }

    /// No two of the screen's gestures of fingers are one to the system: each is told apart
    /// by how many fingers there are and whether they lift, are held or move. And one
    /// finger held clicks what two fingers tapping click, the right button, which no other
    /// gesture of one finger presses.
    @Test func eachGestureOfFingersIsOneTheSystemTellsApart() {
        let told = FingerGesture.all.map { gesture in
            switch gesture {
            case .press(let fingers, let press, _): "\(fingers) \(press)"
            case .slide(let fingers, _): "\(fingers) slide"
            }
        }
        #expect(Set(told).count == FingerGesture.all.count, "\(told)")
        var oneFinger: [PointerButton] = []
        var held: [PointerButton] = []
        var twoTapped: [PointerButton] = []
        for gesture in FingerGesture.all {
            switch gesture {
            case .press(1, .hold, let button): held.append(button)
            case .press(2, .tap, let button): twoTapped.append(button)
            case .press(1, .tap, let button), .slide(1, .drag(let button)): oneFinger.append(button)
            case .press, .slide: break
            }
        }
        #expect(held == [.right] && twoTapped == held, "\(held) \(twoTapped)")
        #expect(!oneFinger.contains(.right), "\(oneFinger)")
    }

    /// Each gesture of fingers, as the screen tells the pointer of it: one that clicks
    /// clicks its button on the pixel under it, and no other; one that drags holds its
    /// button, and no other, from the pixel its finger came down on to the one it lifts
    /// from; one that pans presses nothing. Whatever gestures follow one another, nothing
    /// is held once the fingers are gone.
    @Test func eachGestureOfFingersDoesWhatItsTableSaysAndLeavesNothingHeld() throws {
        var rng = Xorshift(0x1656_67B1_9E37_79F9)
        var seen: [String: Int] = [:]
        for _ in 0..<300 {
            let desk = try rng.desk()
            let fit = try Fit(
                desk, in: WindowSize(width: rng.double(50, 2000), height: rng.double(50, 2000)),
                pixelsPerPoint: 2)
            let on = { (place: Place) in Pointer.desk(place, on: fit.surface, of: desk) }
            var (pointer, desktop) = (Pointer(), Desktop())
            for _ in 0..<rng.range(1, 12) {
                let gesture = FingerGesture.all[rng.below(FingerGesture.all.count)]
                let place = try rng.place(in: fit.surface)
                switch gesture {
                case .press(_, let press, let button):
                    let says = pointer.tap(button, at: place, on: fit.surface, of: desk)
                    #expect(says.suffix(2) == [.button(button, .down), .button(button, .up)])
                    #expect(says.dropLast(2).allSatisfy { if case .move = $0 { true } else { false } })
                    for command in says { desktop.hear(command) }
                    #expect(try #require(desktop.pointer) == on(place))
                    seen["\(press) \(button)", default: 0] += 1
                case .slide(_, .drag(let button)):
                    let (dx, dy) = (rng.double(-30, 30), rng.double(-30, 30))
                    let start = try place.before(dx: dx, dy: dy)
                    #expect(abs(start.x + dx - place.x) < 1e-9 && abs(start.y + dy - place.y) < 1e-9)
                    let says = pointer.slideBegan(button, from: start, to: place, on: fit.surface, of: desk)
                    let pressed = try #require(says.firstIndex(of: .button(button, .down)))
                    for command in says[..<pressed] { desktop.hear(command) }
                    #expect(try #require(desktop.pointer) == on(start))
                    for command in says[pressed...] { desktop.hear(command) }
                    #expect(try #require(desktop.pointer) == on(place))
                    #expect(desktop.buttons == [button])
                    for _ in 0..<rng.below(4) {
                        for command in pointer.move(to: try rng.place(in: fit.surface), on: fit.surface, of: desk) {
                            desktop.hear(command)
                        }
                        #expect(desktop.buttons == [button])
                    }
                    let lifted = try rng.place(in: fit.surface)
                    if rng.below(5) == 0 {
                        // The system took the gesture away.
                        for command in pointer.cancel() { desktop.hear(command) }
                        seen["drag taken away", default: 0] += 1
                    } else {
                        for command in pointer.button(button, .up, at: lifted, on: fit.surface, of: desk) {
                            desktop.hear(command)
                        }
                        #expect(try #require(desktop.pointer) == on(lifted))
                        seen["drag \(button)", default: 0] += 1
                    }
                case .slide(_, .pan):
                    let says = pointer.pan(
                        dx: rng.double(-40, 40), dy: rng.double(-40, 40), at: place, on: fit.surface,
                        of: desk)
                    #expect(!says.contains { if case .button = $0 { true } else { false } })
                    for command in says { desktop.hear(command) }
                    seen["pan", default: 0] += 1
                }
                #expect(desktop.buttons.isEmpty, "\(gesture): \(desktop.buttons)")
            }
        }
        let needed = ["tap left", "hold right", "tap right", "drag left", "drag taken away", "pan"]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 50 }, "\(seen)")
    }

    /// The desktop's content follows the fingers that pan it: what was scrolled is what
    /// they moved it by, the other way, in desktop pixels, to within the half pixel a
    /// scroll waits for and the tenth each message is written to. Fingers on the screen
    /// say where they are, and the pointer is there; fingers on a trackpad, and a mouse's
    /// wheel, scroll where the pointer is, and move it nowhere.
    @Test func aPanScrollsTheDesktopsContentWithTheFingers() throws {
        var rng = Xorshift(0x27D4_EB2F_1656_67C5)
        var sent = 0
        for _ in 0..<300 {
            let desk = try rng.desk()
            let fit = try Fit(
                desk, in: WindowSize(width: rng.double(50, 2000), height: rng.double(50, 2000)),
                pixelsPerPoint: 2)
            let perPoint = Double(desk.width) / fit.surface.width
            var (pointer, desktop) = (Pointer(), Desktop())
            var moved = (dx: 0.0, dy: 0.0)
            for _ in 0..<rng.range(1, 40) {
                let (dx, dy) = (rng.double(-40, 40), rng.double(-40, 40))
                moved = (moved.dx + dx, moved.dy + dy)
                if rng.below(2) == 0 {
                    let place = try rng.place(in: fit.surface)
                    for command in pointer.pan(dx: dx, dy: dy, at: place, on: fit.surface, of: desk) {
                        desktop.hear(command)
                    }
                    #expect(try #require(desktop.pointer) == Pointer.desk(place, on: fit.surface, of: desk))
                } else {
                    let says = pointer.scroll(dx: dx, dy: dy, on: fit.surface, of: desk)
                    #expect(says.allSatisfy { if case .scroll = $0 { true } else { false } })
                    for command in says { desktop.hear(command) }
                }
                let slack = 0.5 + 0.05 * Double(desktop.scrolled.messages) + 1e-6
                #expect(abs(desktop.scrolled.dx + moved.dx * perPoint) <= slack)
                #expect(abs(desktop.scrolled.dy + moved.dy * perPoint) <= slack)
            }
            sent += desktop.scrolled.messages
        }
        #expect(sent > 1000)
    }
}

/// The device's clipboard, as a register meets it: another app copies to it, the register
/// writes the desktop's to it, and the person's password manager marks what it copies.
private final class Board: Pasteboard {
    private(set) var changeCount: Int
    var isConcealed = false
    var holds = Copied.nothing
    /// How many times what it holds was read.
    private(set) var reads = 0

    init(changeCount: Int) {
        self.changeCount = changeCount
    }

    /// Another app copied `copied`.
    func copy(_ copied: Copied, concealed: Bool) {
        holds = copied
        isConcealed = concealed
        changeCount += 1
    }

    func copied() -> Copied {
        reads += 1
        return holds
    }

    func write(_ clipboard: Clipboard) {
        switch clipboard {
        case .text(let text):
            holds = (try? ClipboardText(text)).map(Copied.text) ?? .nothing
        case .image(let png):
            holds = (try? Payload(png)).map(Copied.image) ?? .nothing
        }
        isConcealed = false
        changeCount += 1
    }
}

@Suite struct ScreenClipboard {
    /// Over generated runs of copies on the device (some concealed, some of nothing),
    /// copies on the desktop, and the register asked at any time (as the app becomes
    /// active, as the device says its clipboard changed, as a session begins), the two
    /// clipboards are one value: once the register has been asked after the device's last
    /// change, the desktop holds what the device holds, unless the device's is concealed
    /// or carries nothing. Nothing is sent twice for one state of the device's clipboard,
    /// a state the desktop's was written into is never sent back, and the device's is read
    /// only for a state the register has not met, and never when it is concealed.
    @Test func theDevicesClipboardAndTheDesktopsAreOneValue() throws {
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        var seen: [String: Int] = [:]
        for _ in 0..<300 {
            var register = ClipboardRegister()
            let board = Board(changeCount: rng.below(1000))
            /// What the desktop's clipboard holds: what it was last sent, or copied itself.
            var desktop = Copied.nothing
            /// Whether the register was asked since the device's clipboard last changed.
            var asked = false
            /// Whether the device's clipboard holds the desktop's, as the register wrote it.
            var written = false
            for _ in 0..<rng.range(1, 40) {
                let content: Copied =
                    switch rng.below(4) {
                    case 0: .nothing
                    case 1: .image(try Payload(rng.bytes(rng.range(1, 64))))
                    default:
                        .text(try ClipboardText(String(repeating: "x", count: rng.below(6)) + "\(rng.below(4))"))
                    }
                switch rng.below(6) {
                case 0, 1:
                    board.copy(content, concealed: rng.below(4) == 0)
                    (asked, written) = (false, false)
                    seen["device copied", default: 0] += 1
                case 2:
                    // The desktop copied: it reports text or an image, and the register
                    // writes it to the device's.
                    let clipboard: Clipboard =
                        switch content {
                        case .text(let text): .text(text.text)
                        case .image(let png): .image(png.bytes)
                        case .nothing: .text("")
                        }
                    desktop = content
                    register.take(clipboard, into: board)
                    (asked, written) = (false, true)
                    seen["desktop copied", default: 0] += 1
                default:
                    let reads = board.reads
                    let says = register.offer(board)
                    if asked || written {
                        #expect(says.isEmpty && board.reads == reads, "\(says)")
                        seen[written ? "the desktop's not sent back" : "asked again", default: 0] += 1
                    } else if board.isConcealed {
                        #expect(says.isEmpty && board.reads == reads, "\(says)")
                        seen["concealed", default: 0] += 1
                    } else {
                        #expect(board.reads == reads + 1)
                        #expect(says.count <= 1, "\(says)")
                        for say in says {
                            switch say {
                            case .command(.clipboard(let text)): desktop = .text(text)
                            case .clipImage(let png): desktop = .image(png)
                            default: Issue.record("\(say) is no clipboard's")
                            }
                        }
                        seen[says.isEmpty ? "nothing to send" : "sent", default: 0] += 1
                    }
                    asked = true
                    if !board.isConcealed, !board.holds.says.isEmpty {
                        #expect(desktop == board.holds, "\(desktop) \(board.holds)")
                    }
                }
            }
        }
        let needed = [
            "device copied", "desktop copied", "sent", "asked again", "concealed",
            "the desktop's not sent back", "nothing to send",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 50 }, "\(seen)")
    }
}
