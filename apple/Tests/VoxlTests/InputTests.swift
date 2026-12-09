import Foundation
import Testing

#if canImport(UniformTypeIdentifiers)
    import UniformTypeIdentifiers
#endif

@testable import Voxl
@testable import VoxlWire

/// Reference daemon `InputState` validator mirroring `voxl-refactor-plan.md` section 4.1.
/// Every `Up` emitted by `Keyboard` and `Pointer` must pass without violating a single invariant.
private struct ReferenceDaemonInputState {
    var focused = false
    var heldKeys: Set<KeyUsage> = []
    var heldButtons: Set<Button> = []
    var lastPoint: Point?
    var commits: [String] = []
    var deletes: [(before: UInt32, after: UInt32)] = []

    mutating func apply(_ ups: [Up]) throws {
        for up in ups {
            // Verify wire round-trip too!
            let decoded = try Up.decode(up.encode())
            #expect(decoded == up)

            switch up {
            case .keyboardEnter(let enter):
                #expect(!focused, "KeyboardEnter while already focused")
                focused = true
                heldKeys = Set(enter.pressed)

            case .key(let key):
                #expect(focused, "Key before KeyboardEnter")
                switch key.state {
                case .pressed:
                    #expect(!heldKeys.contains(key.usage), "double press of \(key.usage)")
                    heldKeys.insert(key.usage)
                case .repeated:
                    #expect(heldKeys.contains(key.usage), "repeat of unheld \(key.usage)")
                case .released:
                    #expect(heldKeys.contains(key.usage), "release of unheld \(key.usage)")
                    heldKeys.remove(key.usage)
                }

            case .pointer(let frame):
                if let at = frame.at { lastPoint = at }
                for change in frame.buttons {
                    switch change.state {
                    case .pressed:
                        #expect(!heldButtons.contains(change.button), "double press of \(change.button)")
                        heldButtons.insert(change.button)
                    case .released:
                        #expect(heldButtons.contains(change.button), "release of unheld \(change.button)")
                        heldButtons.remove(change.button)
                    }
                }

            case .leave:
                focused = false
                heldKeys.removeAll()
                heldButtons.removeAll()

            case .textCommit(let tc):
                commits.append(tc.text)

            case .textDelete(let td):
                deletes.append((td.before, td.after))

            case .selection, .display, .watch, .unwatch, .took, .audio, .mic, .micPacket:
                break
            }
        }
    }
}

@Suite struct UnifiedKeyboardTests {
    @Test func keyboardEnterExcludesPressingKeyAndItsModifierFamily() throws {
        // Pressing ShiftRight while Shift + Control are reported active:
        // KeyboardEnter must carry ControlLeft ONLY (excluding Shift family!), then press ShiftRight.
        var keyboard = Keyboard()
        var daemon = ReferenceDaemonInputState()

        let ups = keyboard.press(
            usage: .shiftRight,
            modifiers: [.shift, .control],
            locks: [.caps])
        try daemon.apply(ups)

        #expect(
            ups == [
                .keyboardEnter(try KeyboardEnter(pressed: [.controlLeft], locked: [.caps])),
                .key(Key(usage: .shiftRight, state: .pressed)),
            ])
        #expect(daemon.heldKeys == [.controlLeft, .shiftRight])

        // Releasing ShiftRight + dropping Control modifier cleans up synthesized ControlLeft too.
        let rel = keyboard.release(usage: .shiftRight, modifiers: [])
        try daemon.apply(rel)
        #expect(daemon.heldKeys.isEmpty)
    }

    @Test func macVirtualKeyZeroMapsToKeyAAndMetaKeyUpCleansStrandedKeys() throws {
        var keyboard = Keyboard()
        var daemon = ReferenceDaemonInputState()

        // Press CommandLeft (kVK_Command = 0x37), then KeyA (kVK_ANSI_A = 0x00!), then KeyC (0x08).
        try daemon.apply(keyboard.pressMacVirtualKey(0x37, modifiers: [.meta]))
        try daemon.apply(keyboard.pressMacVirtualKey(0x00, modifiers: [.meta], unmodified: "a"))
        try daemon.apply(keyboard.pressMacVirtualKey(0x08, modifiers: [.meta], unmodified: "c"))
        #expect(daemon.heldKeys == [.metaLeft, .keyA, .keyC])

        // macOS swallows keyups for A and C while Meta is held; releasing Meta cleans them up first!
        let up = keyboard.releaseMacVirtualKey(0x37)
        try daemon.apply(up)
        #expect(daemon.heldKeys.isEmpty)
        #expect(up.last == .key(Key(usage: .metaLeft, state: .released)))
    }

    @Test func hardwareAndKeyBarShareUnifiedHeldSetAndRespectDaemonInvariants() throws {
        var rng = Xorshift(0x5899_65CC_7537_4CC3)
        let allUsages = KeyUsage.allCases
        var (presses, repeats, releases, osSwallowed, textCommits, leaves) = (0, 0, 0, 0, 0, 0)

        for _ in 0..<250 {
            var keyboard = Keyboard()
            var daemon = ReferenceDaemonInputState()

            for _ in 0..<rng.range(10, 60) {
                switch rng.below(12) {
                case 0..<4:
                    // Hardware or KeyBar key press (including repeats of already-held keys -> OS-swallowed keyup!).
                    let usage = rng.pick(allUsages)
                    if keyboard.held.contains(usage) { osSwallowed += 1 }
                    var mods = Set<ModifierFamily>()
                    for family in ModifierFamily.allCases where rng.once(in: 4) {
                        mods.insert(family)
                    }
                    let locks: Set<Lock> = rng.once(in: 5) ? [.caps] : []
                    try daemon.apply(
                        keyboard.press(usage: usage, modifiers: mods, locks: locks, unmodified: "x"))
                    presses += 1

                case 4, 5:
                    let usage =
                        keyboard.held.isEmpty || rng.once(in: 3)
                        ? rng.pick(allUsages)
                        : rng.pick(Array(keyboard.held).sorted())
                    try daemon.apply(keyboard.repeatKey(usage: usage))
                    repeats += 1

                case 6..<9:
                    let usage =
                        keyboard.held.isEmpty || rng.once(in: 3)
                        ? rng.pick(allUsages)
                        : rng.pick(Array(keyboard.held).sorted())
                    let mods: Set<ModifierFamily>? = rng.once(in: 2) ? [] : nil
                    try daemon.apply(keyboard.release(usage: usage, modifiers: mods))
                    releases += 1

                case 9:
                    // KeyBar control latch tap (1 or 2).
                    keyboard.controlLatch = keyboard.controlLatch.tapped(count: rng.once(in: 3) ? 2 : 1)

                case 10:
                    // OSK text commit or delete (including NUL bytes and large payloads).
                    if rng.once(in: 2) {
                        let sample = rng.pick(["hello", "c", "a\0b", String(repeating: "é", count: 2500)])
                        try daemon.apply(keyboard.commitText(sample))
                        textCommits += 1
                    } else {
                        try daemon.apply(keyboard.deleteText(before: UInt32(rng.range(1, 2200)), after: 0))
                    }

                default:
                    try daemon.apply(keyboard.leave())
                    #expect(daemon.heldKeys.isEmpty && !daemon.focused)
                    leaves += 1
                }
            }
            try daemon.apply(keyboard.leave())
            #expect(daemon.heldKeys.isEmpty)
        }
        #expect(presses > 2000 && repeats > 500 && releases > 1000)
        #expect(osSwallowed > 20 && textCommits > 200 && leaves > 200)
    }

    @Test func systemSaidDownEmitsRepeatOnlyAfterInitialPressWord() throws {
        var keyboard = Keyboard()
        var daemon = ReferenceDaemonInputState()

        try daemon.apply(keyboard.press(usage: .keyA, unmodified: "a"))
        #expect(keyboard.repeatable.map(\.usage) == [.keyA])
        // First word corresponds to initial press -> emits nothing.
        #expect(keyboard.systemSaidDown(usage: .keyA).isEmpty)
        // Subsequent words emit KeyState.repeated.
        let r1 = keyboard.systemSaidDown(usage: .keyA)
        #expect(r1 == [.key(Key(usage: .keyA, state: .repeated))])
        try daemon.apply(r1)

        try daemon.apply(keyboard.release(usage: .keyA))
        #expect(keyboard.repeatable.isEmpty)
        #expect(keyboard.systemSaidDown(usage: .keyA).isEmpty)
    }
}

@Suite struct UnifiedPointerTests {
    @Test func allFivePointerPathsShareOneHeldButtonModelAndRespectDaemonInvariants() throws {
        var rng = Xorshift(0xC2B2_AE3D_27D4_EB4F)
        let desk = try Desk(width: 2388, height: 1668)
        let fit = try Fit(desk, in: WindowSize(width: 1194, height: 834), pixelsPerPoint: 2)
        var (continuousCount, discreteCount, dragCount, pencilCount) = (0, 0, 0, 0)

        for _ in 0..<200 {
            var pointer = Pointer()
            var daemon = ReferenceDaemonInputState()

            for _ in 0..<40 {
                let place = try Place(
                    x: rng.double(-20, 1220),
                    y: rng.double(-20, 860))
                switch rng.below(9) {
                case 0:
                    try daemon.apply(pointer.move(to: place, on: fit.surface, of: desk))
                case 1:
                    let held = Button.down(inMouseMask: rng.below(32))
                    try daemon.apply(pointer.mouse(at: place, holding: held, on: fit.surface, of: desk))
                    #expect(daemon.heldButtons == held)
                case 2:
                    let btn = rng.pick(Button.allCases)
                    try daemon.apply(pointer.click(btn, at: place, on: fit.surface, of: desk))
                case 3:
                    // 1-finger pan with translation-corrected anchor!
                    let dx = rng.double(-25, 25)
                    let dy = rng.double(-25, 25)
                    let anchor = try place.before(dx: dx, dy: dy)
                    let began = pointer.slideBegan(
                        .primary, from: anchor, to: place, on: fit.surface, of: desk)
                    try daemon.apply(began)
                    // Verify press landed at the exact translation-corrected anchor!
                    if case .pointer(let pressFrame) = began.first(where: {
                        if case .pointer(let pf) = $0,
                            pf.buttons.contains(where: { $0.button == .primary && $0.state == .pressed })
                        {
                            return true
                        }
                        return false
                    }) {
                        let expectedAnchor = Pointer.point(for: anchor, on: fit.surface, of: desk)
                        if let at = pressFrame.at {
                            #expect(at == expectedAnchor)
                        }
                    }
                    try daemon.apply(pointer.release(.primary, at: place, on: fit.surface, of: desk))
                    dragCount += 1
                case 4:
                    try daemon.apply(pointer.pencilBegan(at: place, on: fit.surface, of: desk))
                    try daemon.apply(pointer.pencilMoved(to: place, on: fit.surface, of: desk))
                    try daemon.apply(pointer.pencilEnded(at: place, on: fit.surface, of: desk))
                    pencilCount += 1
                case 5:
                    let phase: ScrollPhase? = rng.pick([nil, .began, .changed, .ended, .cancelled])
                    let dx = (phase == .ended || phase == .cancelled) ? 0.0 : rng.double(-40, 40)
                    let dy = (phase == .ended || phase == .cancelled) ? 0.0 : rng.double(-40, 40)
                    let ups = pointer.continuousScroll(
                        dx: dx, dy: dy, phase: phase, at: rng.once(in: 2) ? place : nil,
                        on: fit.surface, of: desk)
                    try daemon.apply(ups)
                    continuousCount += ups.count
                case 6:
                    let dx120 = Int32(rng.range(-360, 361))
                    let dy120 = Int32(rng.range(-360, 361))
                    let ups = pointer.discreteScroll(
                        dx120: dx120, dy120: dy120, at: nil, on: fit.surface, of: desk)
                    try daemon.apply(ups)
                    discreteCount += ups.count
                case 7:
                    try daemon.apply(pointer.releaseAllButtons())
                    #expect(daemon.heldButtons.isEmpty)
                default:
                    try daemon.apply(pointer.leave())
                    #expect(daemon.heldButtons.isEmpty)
                }
            }
            try daemon.apply(pointer.leave())
            #expect(daemon.heldButtons.isEmpty)
        }

        #expect(continuousCount > 500 && discreteCount > 500 && dragCount > 500 && pencilCount > 500)
    }

    @Test func pointMappingUses256thPicturePixelsClampedInsideDesk() throws {
        let desk = try Desk(width: 2940, height: 1912)  // Retina MacBook Air (not % 8!)
        let surface = try Surface(left: 0, top: 0, width: 1470, height: 956)

        // Exact half-pixel sub-pixel precision: (0.25 pt -> 0.5 px -> 128 in 1/256th px).
        let sub = Pointer.point(for: try Place(x: 0.25, y: 0.5), on: surface, of: desk)
        #expect(sub.x == 128)
        #expect(sub.y == 256)

        // Clamping at edges.
        let topLeft = Pointer.point(for: try Place(x: -50, y: -10), on: surface, of: desk)
        #expect(topLeft.x == 0 && topLeft.y == 0)
        let bottomRight = Pointer.point(for: try Place(x: 9999, y: 9999), on: surface, of: desk)
        #expect(bottomRight.x == UInt32(desk.width * 256 - 1))
        #expect(bottomRight.y == UInt32(desk.height * 256 - 1))
    }

    @Test func pencilHoverThroughContactDragAndLiftMaintainsButtonBalance() throws {
        let desk = try Desk(width: 2064, height: 2752)
        let fit = try Fit(desk, in: WindowSize(width: 1032, height: 1376), pixelsPerPoint: 2)
        var pointer = Pointer()
        var daemon = ReferenceDaemonInputState()

        // Apple Pencil Pro hovers into place before touching down.
        let hoverStart = try Place(x: 300, y: 400)
        let hoverUps = pointer.move(to: hoverStart, on: fit.surface, of: desk)
        try daemon.apply(hoverUps)
        #expect(daemon.heldButtons.isEmpty)
        #expect(daemon.lastPoint == Pointer.point(for: hoverStart, on: fit.surface, of: desk))

        // Touch down at exact hovered point, drag, lift, then resume hovering.
        try daemon.apply(pointer.pencilBegan(at: hoverStart, on: fit.surface, of: desk))
        #expect(daemon.heldButtons == [.primary])

        let dragEnd = try Place(x: 420, y: 520)
        try daemon.apply(pointer.pencilMoved(to: dragEnd, on: fit.surface, of: desk))
        #expect(daemon.heldButtons == [.primary])
        #expect(daemon.lastPoint == Pointer.point(for: dragEnd, on: fit.surface, of: desk))

        try daemon.apply(pointer.pencilEnded(at: dragEnd, on: fit.surface, of: desk))
        #expect(daemon.heldButtons.isEmpty)

        let hoverAfter = try Place(x: 450, y: 540)
        try daemon.apply(pointer.move(to: hoverAfter, on: fit.surface, of: desk))
        #expect(daemon.heldButtons.isEmpty)
        #expect(daemon.lastPoint == Pointer.point(for: hoverAfter, on: fit.surface, of: desk))
    }

    @Test func multiFingerTapRosterAndSecondaryTertiaryClicksPreserveDaemonButtonBalance() throws {
        // Complete direct-touch gesture roster: 1-finger tap/hold/drag, 2-finger tap/pan,
        // and 3-finger tap -> tertiary (middle-click).
        #expect(FingerGesture.all.contains(.press(fingers: 1, .tap, clicks: .primary)))
        #expect(FingerGesture.all.contains(.press(fingers: 1, .hold, clicks: .secondary)))
        #expect(FingerGesture.all.contains(.slide(fingers: 1, .drag(.primary))))
        #expect(FingerGesture.all.contains(.press(fingers: 2, .tap, clicks: .secondary)))
        #expect(FingerGesture.all.contains(.slide(fingers: 2, .pan)))
        #expect(FingerGesture.all.contains(.press(fingers: 3, .tap, clicks: .tertiary)))
        #expect(Set(FingerGesture.all).count == FingerGesture.all.count)

        let desk = try Desk(width: 2064, height: 2752)
        let fit = try Fit(desk, in: WindowSize(width: 1032, height: 1376), pixelsPerPoint: 2)
        var pointer = Pointer()
        var daemon = ReferenceDaemonInputState()

        // 2-finger tap centroid -> secondary click (press + release at exact centroid).
        let rightAt = try Place(x: 512, y: 640)
        let rightUps = pointer.click(.secondary, at: rightAt, on: fit.surface, of: desk)
        #expect(
            rightUps == [
                .pointer(
                    try PointerFrame(
                        at: Pointer.point(for: rightAt, on: fit.surface, of: desk),
                        buttons: [ButtonChange(button: .secondary, state: .pressed)])),
                .pointer(
                    try PointerFrame(
                        buttons: [ButtonChange(button: .secondary, state: .released)])),
            ])
        try daemon.apply(rightUps)
        #expect(daemon.heldButtons.isEmpty)
        #expect(daemon.lastPoint == Pointer.point(for: rightAt, on: fit.surface, of: desk))

        // 3-finger tap centroid -> tertiary click (middle-click press + release at centroid).
        let middleAt = try Place(x: 256, y: 320)
        let middleUps = pointer.click(.tertiary, at: middleAt, on: fit.surface, of: desk)
        #expect(
            middleUps == [
                .pointer(
                    try PointerFrame(
                        at: Pointer.point(for: middleAt, on: fit.surface, of: desk),
                        buttons: [ButtonChange(button: .tertiary, state: .pressed)])),
                .pointer(
                    try PointerFrame(
                        buttons: [ButtonChange(button: .tertiary, state: .released)])),
            ])
        try daemon.apply(middleUps)
        #expect(daemon.heldButtons.isEmpty)
        #expect(daemon.lastPoint == Pointer.point(for: middleAt, on: fit.surface, of: desk))

        // 3. Repeated click at the exact same point still emits valid press + release frames.
        let repeatMiddle = pointer.click(.tertiary, at: middleAt, on: fit.surface, of: desk)
        #expect(repeatMiddle.count == 2)
        try daemon.apply(repeatMiddle)
        #expect(daemon.heldButtons.isEmpty)
    }

    @Test func indirectMouseChordAndDiscreteScrollFractionalRemainder() throws {
        let desk = try Desk(width: 2064, height: 2752)
        let fit = try Fit(desk, in: WindowSize(width: 1032, height: 1376), pixelsPerPoint: 2)
        var pointer = Pointer()
        var daemon = ReferenceDaemonInputState()

        // Holding primary + secondary simultaneously, then releasing primary keeps secondary held.
        let at = try Place(x: 400, y: 500)
        try daemon.apply(
            pointer.mouse(
                at: at, holding: Button.down(inMouseMask: 0b11), on: fit.surface, of: desk))
        #expect(daemon.heldButtons == [.primary, .secondary])
        try daemon.apply(
            pointer.mouse(
                at: at, holding: Button.down(inMouseMask: 0b10), on: fit.surface, of: desk))
        #expect(daemon.heldButtons == [.secondary])
        try daemon.apply(
            pointer.mouse(
                at: at, holding: Button.down(inMouseMask: 0b00), on: fit.surface, of: desk))
        #expect(daemon.heldButtons.isEmpty)

        // Sub-detent discrete wheel delta (0.01 pt) must NOT spike to 120 detent; accumulating
        // 10 * 2.0 pt = 20.0 pt produces exactly 120 detent units total.
        #expect(
            pointer.discreteScrollPoints(
                dx: 0, dy: 0.01, ended: false, at: nil, on: fit.surface, of: desk
            ).isEmpty)
        _ = pointer.discreteScrollPoints(
            dx: 0, dy: 0, ended: true, at: nil, on: fit.surface, of: desk)

        var totalDy120: Int32 = 0
        for i in 0..<10 {
            let ups = pointer.discreteScrollPoints(
                dx: 0, dy: 2.0, ended: i == 9, at: nil, on: fit.surface, of: desk)
            try daemon.apply(ups)
            for up in ups {
                if case .pointer(let pf) = up, case .discrete(let ds) = pf.scroll {
                    totalDy120 += ds.dy120
                }
            }
        }
        #expect(totalDy120 == 120)
    }

    @Test func hardwareBackspacePressRepeatReleaseAndSessionReset() throws {
        var keyboard = Keyboard()
        var daemon = ReferenceDaemonInputState()

        // Hardware Backspace HID 0x2A enters keyboard focus, presses, repeats, and releases cleanly.
        let down = keyboard.pressHID(0x2A, modifiers: [], locks: [], unmodified: "\u{08}")
        #expect(
            down == [
                .keyboardEnter(try KeyboardEnter(pressed: [], locked: [])),
                .key(Key(usage: .backspace, state: .pressed)),
            ])
        try daemon.apply(down)
        #expect(keyboard.systemSaidDown(usage: .backspace).isEmpty)
        let rep = keyboard.systemSaidDown(usage: .backspace)
        #expect(rep == [.key(Key(usage: .backspace, state: .repeated))])
        try daemon.apply(rep)
        let up = keyboard.releaseHID(0x2A, modifiers: [])
        #expect(up == [.key(Key(usage: .backspace, state: .released))])
        try daemon.apply(up)

        // Resetting on session end ensures the next fresh daemon session gets KeyboardEnter first!
        _ = keyboard.leave()
        var freshDaemon = ReferenceDaemonInputState()
        let nextDown = keyboard.pressHID(0x2A, modifiers: [], locks: [], unmodified: "\u{08}")
        #expect(nextDown.first == .keyboardEnter(try KeyboardEnter(pressed: [], locked: [])))
        try freshDaemon.apply(nextDown)
        try freshDaemon.apply(keyboard.releaseHID(0x2A, modifiers: []))
        #expect(freshDaemon.heldKeys.isEmpty)
    }
}

@Suite struct ClipboardTests {
    @Test func canonicalizesUTTypeAndMimeParametersDeduplicatesAndEnforces16MiBCap() throws {
        #expect(ClipboardMIME.canonicalize("TEXT/PLAIN; charset=utf-8") == ClipboardMIME.plainText)
        #expect(ClipboardMIME.canonicalize("text/html;charset=UTF-8") == ClipboardMIME.html)
        #expect(ClipboardMIME.canonicalize("not a mime") == nil)

        #if canImport(UniformTypeIdentifiers)
            #expect(ClipboardMIME.mime(for: .utf8PlainText) == ClipboardMIME.plainText)
            #expect(ClipboardMIME.mime(for: .plainText) == ClipboardMIME.plainText)
            #expect(ClipboardMIME.mime(for: .html) == ClipboardMIME.html)
            #expect(ClipboardMIME.mime(for: .png) == ClipboardMIME.png)
            #expect(ClipboardMIME.utType(for: ClipboardMIME.plainText) == .utf8PlainText)
        #endif

        // Deduplicates "text/plain" vs "text/plain;charset=utf-8", drops uncompressed BMP/TIFF when PNG present.
        let sel = try #require(
            ClipboardMIME.buildSelection(from: [
                ("image/tiff", .bytes(Data(repeating: 1, count: 1000))),
                ("text/plain;charset=utf-8", .text("first")),
                ("text/plain", .text("duplicate")),
                ("image/png", .bytes(Data([0x89, 0x50, 0x4E, 0x47]))),
                ("image/bmp", .bytes(Data(repeating: 2, count: 1000))),
            ]))
        #expect(sel.representations.map(\.mime.rawValue) == ["text/plain", "image/png"])
        #expect(sel.representations[0].payload == .text("first"))

        // Safari HTML-only artifact copy (text/html with no text/plain) synthesizes text/plain
        // so X11 terminals (xfce4-terminal / Claude Code) receive UTF8_STRING!
        let htmlOnly = try #require(
            ClipboardMIME.buildSelection(from: [
                (
                    "text/html",
                    .text("<style>.x{color:red}</style><div>Hello &amp; <b>world</b></div><p>Line &lt;2&gt;</p>")
                )
            ]))
        #expect(htmlOnly.representations.map(\.mime.rawValue) == ["text/plain", "text/html"])
        #expect(htmlOnly.representations[0].payload == .text("Hello & world\nLine <2>"))

        // Enforces 16 MiB total cap across representations.
        let tenMiB = Data(repeating: 0xAA, count: 10 << 20)
        let sevenMiB = Data(repeating: 0xBB, count: 7 << 20)
        let capped = try #require(
            ClipboardMIME.buildSelection(from: [
                ("text/plain", .text("keep me")),
                ("image/png", .bytes(tenMiB)),
                ("application/octet-stream", .bytes(sevenMiB)),
            ]))
        #expect(capped.totalBytes <= maxSelectionBytes)
        #expect(capped.representations.map(\.mime.rawValue) == ["text/plain", "image/png"])
    }

    @Test func clipboardRegisterSyncsOnlyWhenOpenHandlesDeniedRetryReconnectAndNeverEchoesRemote()
        throws
    {
        final class FakeBoard: Pasteboard {
            var changeCount = 0
            var isConcealed = false
            var result: PasteboardRead = .empty
            var readCount = 0
            var writeAdvancesCount = true

            func readSelection() -> PasteboardRead {
                readCount += 1
                return result
            }

            func write(_ selection: Selection) {
                result = .selection(selection)
                isConcealed = false
                if writeAdvancesCount {
                    changeCount += 1
                }
            }
        }

        let sel1 = try Selection(representations: [
            try Representation.text(mime: ClipboardMIME.plainText, "copied before launch")
        ])
        let sel2 = try Selection(representations: [
            try Representation.text(mime: ClipboardMIME.plainText, "copied in Safari while asleep")
        ])
        let fromDesktop = try Selection(representations: [
            try Representation.text(mime: ClipboardMIME.plainText, "copied in Linux")
        ])

        var register = ClipboardRegister()
        let board = FakeBoard()
        board.result = .selection(sel1)
        board.changeCount = 10

        // 1. Detached & connecting sessions MUST NEVER read or consume changeCount!
        #expect(register.offer(board, session: .detached) == nil)
        #expect(register.offer(board, session: .connecting(1)) == nil)
        #expect(board.readCount == 0)

        // 2. Once session 1 opens (Down.open arrived), pre-existing clipboard is read & sent once.
        #expect(register.offer(board, session: .open(1)) == sel1)
        #expect(board.readCount == 1)
        #expect(register.offer(board, session: .open(1)) == nil)
        #expect(board.readCount == 1)

        // 3. Reconnect to session 2 with unchanged local clipboard: delivers cached selection
        //    to session 2 WITHOUT re-reading UIPasteboard (no extra paste-permission prompt!).
        #expect(register.offer(board, session: .detached) == nil)
        #expect(register.offer(board, session: .connecting(2)) == nil)
        #expect(register.offer(board, session: .open(2)) == sel1)
        #expect(board.readCount == 1)
        #expect(register.offer(board, session: .open(2)) == nil)
        #expect(board.readCount == 1)

        // 4. Denied / transient read on new Safari artifact copy MUST NOT poison changeCount!
        board.result = .denied
        board.changeCount = 11
        #expect(register.offer(board, session: .open(2)) == nil)
        #expect(board.readCount == 2)
        // Once UIKit / user grants access (same changeCount = 11!), next offer succeeds!
        board.result = .selection(sel2)
        #expect(register.offer(board, session: .open(2)) == sel2)
        #expect(board.readCount == 3)
        #expect(register.offer(board, session: .open(2)) == nil)
        #expect(board.readCount == 3)

        // 5. Genuinely empty pasteboard caches .empty(changeCount) and does not re-scan.
        board.result = .empty
        board.changeCount = 12
        #expect(register.offer(board, session: .open(2)) == nil)
        #expect(register.offer(board, session: .open(2)) == nil)
        #expect(board.readCount == 4)

        // 6. Background -> copy new text -> return -> new session connecting -> open:
        //    detached & connecting never eat the new changeCount; .open(3) syncs sel2!
        board.result = .selection(sel2)
        board.changeCount = 13
        #expect(register.offer(board, session: .detached) == nil)
        #expect(register.offer(board, session: .connecting(3)) == nil)
        #expect(board.readCount == 4)
        #expect(register.offer(board, session: .open(3)) == sel2)
        #expect(board.readCount == 5)
        #expect(register.offer(board, session: .open(3)) == nil)
        #expect(board.readCount == 5)

        // 7. Inbound desktop selection via take(_:into:) NEVER echoes back on current OR new sessions.
        register.take(fromDesktop, into: board)
        #expect(board.changeCount == 14)
        #expect(register.offer(board, session: .open(3)) == nil)
        #expect(register.offer(board, session: .open(4)) == nil)
        #expect(board.readCount == 5)

        // 8. Concealed entry (password manager) is never read or sent on current OR new sessions.
        board.changeCount = 15
        board.isConcealed = true
        #expect(register.offer(board, session: .open(4)) == nil)
        #expect(register.offer(board, session: .open(5)) == nil)
        #expect(board.readCount == 5)

        // 9. Subsequent non-concealed copy syncs cleanly again.
        board.result = .selection(sel1)
        board.isConcealed = false
        board.changeCount = 16
        #expect(register.offer(board, session: .open(5)) == sel1)
        #expect(board.readCount == 6)

        // 10. A no-op write (unsupported MIME that does not advance changeCount) does not mark
        //    the current local count as remote.
        board.writeAdvancesCount = false
        register.take(fromDesktop, into: board)
        #expect(register.offer(board, session: .open(6)) == sel1)
        #expect(board.readCount == 6)
    }
}
