// The viewer's input against the page's: apple/Fixtures/page.jsonl, which
// apple/Fixtures/page.mjs writes by driving the page's own modules (protocol.ts's `cmd`, and
// the client's keyboard, clipboard, pointer and resize) with generated events, and which
// `pnpm test` holds to what they say now; and the tables in web/src/keys.ts and
// web/src/client/pointer.ts, read from those files.
import Foundation
import Testing

@testable import Voxl

/// What a step of a run says, as the fixture has it: the commands sent, as text, and what
/// was written to the viewer's clipboard after them.
private func said(_ step: Vector) throws -> (sent: [String], wrote: [String]) {
    var (sent, wrote): ([String], [String]) = ([], [])
    for entry in try step["says"].list {
        if let text = try? entry.text {
            sent.append(text)
        } else {
            wrote.append(try entry["wrote"].text)
        }
    }
    return (sent, wrote)
}

/// The commands among what a viewer says: a run of these says nothing else.
private func texts(_ says: [Say]) throws -> [String] {
    try says.map { say in
        guard case .command(let command) = say else {
            throw Vector.Missing(description: "\(say): no command")
        }
        return command.text
    }
}

private func keyEvent(_ said: Vector) throws -> KeyEvent {
    let flags = try said["flags"].string
    let modifiers: [Character: Modifier] = ["c": .control, "m": .meta, "s": .shift, "a": .alt]
    return KeyEvent(
        code: try said["code"].string, key: try said["key"].text,
        isRepeat: flags.contains("r"), isComposing: flags.contains("i"),
        flags: Set(flags.compactMap { modifiers[$0] }), altGraph: flags.contains("g"))
}

@Suite struct PageCommands {
    /// Every command is written as the page's `cmd` writes it, from the same fields: a
    /// scroll's distances to the digit `toFixed(1)` gives, at every tenth's half and either
    /// side of it. A distance the daemon reads none of (the text's number is past its
    /// bound, or no number) is one no scroll can be made of.
    @Test func eachCommandIsTheTextThePageWrites() throws {
        var seen: [String: Int] = [:]
        for vector in try vectors("page.jsonl", kind: "command") {
            let (name, of) = try vector["command"].arm()
            let text = try vector["text"].text
            seen[name, default: 0] += 1
            let command: Command
            switch name {
            case "move":
                command = .move(
                    x: Int16(try of["x"].int), y: Int16(try of["y"].int))
            case "button":
                let button = try #require(PointerButton(rawValue: try of["button"].uint8))
                command = .button(button, try of["down"].bool ? .down : .up)
            case "key":
                let acts: [String: KeyAct] = ["down": .down, "repeat": .repeat, "up": .up]
                command = .key(
                    Keysym(try of["keysym"].uint32), try #require(acts[try of["act"].string]))
            case "clipboard": command = .clipboard(try ClipboardText(try of.text))
            case "resize":
                command = .resize(width: try of["w"].uint32, height: try of["h"].uint32)
            case "releaseAll": command = .releaseAll
            case "video": command = .video(Switch(try of.bool))
            case "audio": command = .audio(Switch(try of.bool))
            case "mic": command = .mic(Switch(try of.bool))
            case "scrollPx":
                // The page writes any number; the daemon reads one within its bound.
                let written = text.split(separator: ",").dropFirst().map { Double($0) }
                let read = written.map { $0.map { $0.magnitude <= Pixels.most } == true }
                let made = [try of["dx"].float, try of["dy"].float].map { try? Pixels($0) }
                #expect(made.map { $0 != nil } == read, "\(vector)")
                guard let dx = made[0], let dy = made[1] else {
                    seen["scrollPx the daemon reads none of", default: 0] += 1
                    continue
                }
                command = .scroll(dx: dx, dy: dy)
            default: throw Vector.Missing(description: "\(vector): no such command")
            }
            #expect(command.text == text, "\(vector)")
        }
        #expect(Set(seen.keys).count == 11 && seen.values.allSatisfy { $0 >= 1 }, "\(seen)")
        #expect(seen["scrollPx", default: 0] > 400)
        #expect(seen["scrollPx the daemon reads none of", default: 0] > 20, "\(seen)")
    }
}

@Suite struct PageKeyboard {
    /// The same key events, pastes, composed text, edits and losses of focus come to the
    /// same commands, in the same order, as the page's keyboard sends for them; and the
    /// desktop's clipboard text is the viewer's when the page writes it to its own, which
    /// it does unless it is the text taken or pasted last. Over generated runs, under both
    /// shortcut keys: flags that agree with the keys held and flags that do not, repeats,
    /// composing events, keyups of keys never pressed, and the paste shortcut held back
    /// until its paste, its key's release, or a loss of focus.
    @Test func theKeyboardSaysWhatThePagesSays() throws {
        var seen: [String: Int] = [:]
        for vector in try vectors("page.jsonl", kind: "keyboard") {
            let shortcuts: [String: ShortcutKey] = ["command": .command, "control": .control]
            var keyboard = Keyboard(shortcut: try #require(shortcuts[try vector["shortcut"].string]))
            var echo = ClipboardEcho()
            for step in try vector["steps"].list {
                let (name, of) = try step["does"].arm()
                var says: [Say] = []
                var wrote: [String] = []
                switch name {
                case "keydown":
                    let struck: Keys.Struck
                    (says, struck) = keyboard.keyDown(try keyEvent(of))
                    seen["keydown \(struck)", default: 0] += 1
                case "keyup": says = keyboard.keyUp(try keyEvent(of))
                case "paste":
                    // A paste that carries no clipboard is said by a word.
                    let pasted: Pasted =
                        of.value is String
                        ? .nothing : .text(try ClipboardText(try of["text"].text))
                    says = keyboard.paste(pasted)
                case "remote":
                    let text = try of.text
                    if echo.remote(text) { wrote.append(text) }
                case "composed": says = keyboard.type(try of.text)
                case "edit":
                    // The page reads an edit that is not composing, of a kind it knows:
                    // text to type, or a key to tap.
                    if try of["composing"].bool { break }
                    let kind = try of["type"].string
                    if kind == "insertText", let data = try? of["data"].text {
                        says = keyboard.type(data)
                    } else if let edit = Edit(rawValue: kind) {
                        says = keyboard.edit(edit)
                    }
                case "blur": says = keyboard.releaseAll()
                default: throw Vector.Missing(description: "\(step): no such event")
                }
                // What the viewer pasted is the text the desktop reports next, and no news.
                for case .command(.clipboard(let pasted)) in says { echo.local(pasted.text) }
                let stated = try said(step)
                #expect(try texts(says) == stated.sent, "\(step)")
                #expect(wrote == stated.wrote, "\(step)")
                seen[name, default: 0] += 1
                if !says.isEmpty { seen["\(name) that says", default: 0] += 1 }
                if !wrote.isEmpty { seen["written", default: 0] += 1 }
            }
        }
        let needed = [
            "keydown pressed", "keydown nothing", "keydown deferred", "keyup that says",
            "paste that says", "remote", "written", "composed that says", "edit that says",
            "blur",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 20 }, "\(seen)")
    }

    /// The tables are web/src/keys.ts's, read from that file: every named key and its
    /// keysym, the function keys by the file's own rule, the keys read by their code, and
    /// the modifiers' keysyms.
    @Test func theTablesAreKeysTs() throws {
        let keys = try source("web/src/keys.ts")
        func block(from start: String, to end: String) throws -> Substring {
            let from = try #require(keys.range(of: start))
            let to = try #require(keys.range(of: end, range: from.upperBound..<keys.endIndex))
            return keys[from.upperBound..<to.lowerBound]
        }
        func number(_ digits: Substring) throws -> UInt32 {
            try #require(
                digits.hasPrefix("0x") ? UInt32(digits.dropFirst(2), radix: 16) : UInt32(digits))
        }
        // The constants the file names its keysyms by.
        var constants: [String: UInt32] = [:]
        for match in keys.matches(of: /(XK_[A-Z_]+) = (0x[0-9a-f]+)/) {
            constants[String(match.1)] = try number(match.2)
        }
        var named: [String: UInt32] = [:]
        for match in try block(from: "const NAMED = new Map<string, number>(", to: "})")
            .matches(of: /(?:'(.)'|(\w+)): (0x[0-9a-f]+),/)
        {
            named[String(try #require(match.1 ?? match.2))] = try number(match.3)
        }
        let functionKeys = try #require(
            keys.firstMatch(
                of: /for \(let i = (\d+); i <= (\d+); i\+\+\) NAMED\.set\('F' \+ i, (0x[0-9a-f]+) \+ i\);/))
        for i in (try number(functionKeys.1))...(try number(functionKeys.2)) {
            named["F\(i)"] = (try number(functionKeys.3)) + i
        }
        #expect(named.count > 40)
        #expect(KeyTable.named == named)

        var byCode: [String: UInt32] = [:]
        for match in try block(from: "const BY_CODE = new Map<string, number>([", to: "]);")
            .matches(of: /\['(\w+)', (\w+)\]/)
        {
            byCode[String(match.1)] = try constants[String(match.2)] ?? number(match.2)
        }
        #expect(byCode.count == 5)
        #expect(KeyTable.byCode == byCode)

        #expect(KeyTable.control == .init(left: try #require(constants["XK_CONTROL_L"]), right: try #require(constants["XK_CONTROL_R"])))
        #expect(KeyTable.superKey == .init(left: try #require(constants["XK_SUPER_L"]), right: try #require(constants["XK_SUPER_R"])))
        #expect(KeyTable.inferred(.shift).command == constants["XK_SHIFT_L"])
        #expect(KeyTable.inferred(.alt).command == constants["XK_ALT_L"])

        // The keys the page's keyboard taps for an edit (web/src/client/keyboard.ts).
        let keyboard = try source("web/src/client/keyboard.ts")
        var taps: [String: UInt32] = [:]
        for match in keyboard.matches(of: /(XK_[A-Z_]+) = (0x[0-9a-f]+)/) {
            taps[String(match.1)] = try number(match.2)
        }
        var edits: [String: UInt32] = [:]
        for match in keyboard.matches(of: /\['(\w+)', \(\) => keys\.tap\((XK_[A-Z]+)\)\]/) {
            let tap: UInt32 = try #require(taps[String(match.2)])
            edits[String(match.1)] = tap
        }
        #expect(
            edits == Dictionary(uniqueKeysWithValues: Edit.allCases.map { ($0.rawValue, $0.taps.value) }))
    }
}

@Suite struct PagePointer {
    private func place(_ said: Vector) throws -> Place {
        try Place(x: try said["x"].float, y: try said["y"].float)
    }

    /// The same moves, presses, wheel turns and frames come to the same commands as the
    /// page's pointer sends for them, on desktops and surfaces of generated sizes: the
    /// desktop's pixel under the pointer, rounded and held inside it as the page does, told
    /// only when it is somewhere new; the desktop's button for each of the page's, and none
    /// for one it has no number for; and a scroll gathered over a frame, in desktop pixels,
    /// by the wheel's unit, sent once it is half a pixel.
    @Test func thePointerSaysWhatThePagesSays() throws {
        var seen: [String: Int] = [:]
        for vector in try vectors("page.jsonl", kind: "pointer") {
            let desk = try Desk(width: try vector["desk"]["w"].int, height: try vector["desk"]["h"].int)
            let drawn = try vector["surface"]
            let surface = try Surface(
                left: try drawn["left"].float, top: try drawn["top"].float,
                width: try drawn["width"].float, height: try drawn["height"].float)
            var pointer = Pointer()
            for step in try vector["steps"].list {
                let (name, of) = try step["does"].arm()
                let says: [Command]
                switch name {
                case "move": says = pointer.move(to: try place(of), on: surface, of: desk)
                case "down", "up":
                    let press: Press = name == "down" ? .down : .up
                    if let button = PointerButton.byPageNumber[try of["button"].int] {
                        says = pointer.button(button, press, at: try place(of), on: surface, of: desk)
                    } else {
                        says = pointer.move(to: try place(of), on: surface, of: desk)
                        seen["a button the desktop has none for", default: 0] += 1
                    }
                case "cancel": says = pointer.cancel()
                case "wheel":
                    let units: [Int: WheelUnit] = [0: .pixel, 1: .line, 2: .page]
                    says = pointer.wheel(
                        dx: try of["dx"].float, dy: try of["dy"].float,
                        try #require(units[try of["mode"].int]), at: try place(of), on: surface,
                        of: desk)
                case "frame": says = pointer.frame()
                default: throw Vector.Missing(description: "\(step): no such event")
                }
                var stated = try step["says"].list.map { try $0.text }
                // The page sends a scroll of any distance; one past the daemon's bound the
                // daemon reads none of, and the viewer sends none.
                if name == "frame", let scroll = stated.first,
                    scroll.split(separator: ",").dropFirst().contains(where: {
                        Double($0).map { $0.magnitude <= Pixels.most } != true
                    })
                {
                    stated = []
                    seen["a scroll the daemon reads none of", default: 0] += 1
                }
                #expect(says.map(\.text) == stated, "\(step)")
                seen[name, default: 0] += 1
                seen["\(name) that says \(says.count)", default: 0] += 1
            }
        }
        let needed = [
            "move that says 0", "move that says 1", "down that says 1", "down that says 2",
            "wheel that says 0", "frame that says 0", "frame that says 1", "cancel",
            "a button the desktop has none for",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 20 }, "\(seen)")
    }

    /// The longest scroll is the daemon's (`MAX_SCROLL_PX` in src/event.rs, read from that
    /// file).
    @Test func theLongestScrollIsTheDaemons() throws {
        let event = try source("src/event.rs")
        let most = try #require(event.firstMatch(of: /const MAX_SCROLL_PX: f64 = ([0-9_.]+);/))
        #expect(Double(most.1.filter { $0 != "_" }) == Pixels.most)
    }

    /// The desktop's buttons are the page's, number for number (`BUTTONS` in
    /// web/src/client/pointer.ts, read from that file).
    @Test func theButtonsAreThePages() throws {
        let pointer = try source("web/src/client/pointer.ts")
        let from = try #require(pointer.range(of: "const BUTTONS = new Map(["))
        let to = try #require(pointer.range(of: "]);", range: from.upperBound..<pointer.endIndex))
        var buttons: [Int: UInt8] = [:]
        for match in pointer[from.upperBound..<to.lowerBound].matches(of: /\[(\d+), (\d+)\]/) {
            let number: UInt8 = try #require(UInt8(match.2))
            buttons[try #require(Int(match.1))] = number
        }
        #expect(buttons.count == PointerButton.allCases.count)
        #expect(PointerButton.byPageNumber.mapValues(\.rawValue) == buttons)
    }

    /// The desktop's size a window asks for is the page's: the window's size at the
    /// hello's scale, rounded as the page rounds, asked at the hello and at a frame after
    /// the window changed, only when both sides are above zero and it is not the size
    /// asked last; and a session that ended has asked for nothing.
    @Test func theWindowAsksForTheDesktopThePageAsksFor() throws {
        var seen: [String: Int] = [:]
        for vector in try vectors("page.jsonl", kind: "resize") {
            /// The session's ask, once its hello came.
            var size: DesktopSize?
            var window = WindowSize(width: 0, height: 0)
            // The page looks at its window once a frame, after it changed.
            var changed = false
            for step in try vector["steps"].list {
                let (name, of) = try step["does"].arm()
                var says: [Command] = []
                switch name {
                case "window":
                    window = WindowSize(width: try of["w"].float, height: try of["h"].float)
                    changed = true
                case "frame":
                    if changed { says = size?.ask(for: window) ?? [] }
                    changed = false
                case "hello":
                    var greeted = DesktopSize(scale: try of.float)
                    says = greeted.ask(for: window)
                    size = greeted
                case "closed": size = nil
                default: throw Vector.Missing(description: "\(step): no such event")
                }
                let stated = try step["says"].list.map { try $0.text }
                #expect(says.map(\.text) == stated, "\(step)")
                seen["\(name) that says \(says.count)", default: 0] += 1
            }
        }
        let needed = [
            "hello that says 0", "hello that says 1", "frame that says 0", "frame that says 1",
            "closed that says 0",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 10 }, "\(seen)")
    }
}
