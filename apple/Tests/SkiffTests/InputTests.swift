import Foundation
import Testing

#if canImport(UniformTypeIdentifiers)
    import UniformTypeIdentifiers
#endif

@testable import Skiff
@testable import SkiffWire

/// Reference daemon `InputState` validator.
/// Every `Up` emitted by `Keyboard`, `Pointer`, and `Tablet` must pass without violating a single invariant.
private struct ReferenceDaemonInputState {
    var focused = false
    var heldKeys: Set<KeyUsage> = []
    var heldButtons: Set<Button> = []
    var lastPoint: Point?
    var commits: [String] = []
    var deletes: [(before: UInt32, after: UInt32)] = []

    // Tablet state invariants:
    var tabletInProximity = false
    var tabletTool: TabletTool?
    var tabletTipDown = false
    var tabletHeldButtons: Set<TabletButton> = []
    var tabletSampleCount = 0
    var tabletGestureCount = 0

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

            case .pointer(let event):
                let at: Point?
                let buttons: [ButtonChange]
                switch event {
                case .move(let m):
                    at = m.at
                    buttons = m.buttons
                case .buttons(let b):
                    at = nil
                    buttons = b.buttons
                case .scroll:
                    at = nil
                    buttons = []
                }
                if let at { lastPoint = at }
                for change in buttons {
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
                deletes.append((td.beforeCount, td.afterCount))

            case .tablet(let frame):
                switch frame {
                case .proximityIn(let proxIn):
                    #expect(!tabletInProximity, "ProximityIn while already in proximity")
                    #expect(proxIn.pose.dtUs == 0, "ProximityIn pose must have dtUs == 0")
                    tabletInProximity = true
                    tabletTool = proxIn.tool
                    tabletTipDown = proxIn.pose.isContact
                    tabletHeldButtons.removeAll()
                case .update(let update):
                    #expect(tabletInProximity, "TabletUpdate while away")
                    let buttonChanges: [TabletButtonChange]
                    switch update {
                    case .poses(let p):
                        if let first = p.poses.first {
                            #expect(first.dtUs == 0, "First pose in TabletPoses must have dtUs == 0")
                        }
                        tabletSampleCount += p.poses.count
                        if let last = p.poses.last {
                            tabletTipDown = last.isContact
                        }
                        buttonChanges = p.buttons
                    case .buttons(let b):
                        buttonChanges = b.buttons
                    }
                    for change in buttonChanges {
                        switch change.state {
                        case .pressed:
                            #expect(
                                !tabletHeldButtons.contains(change.button),
                                "double press of \(change.button)")
                            tabletHeldButtons.insert(change.button)
                        case .released:
                            #expect(
                                tabletHeldButtons.contains(change.button),
                                "release of unheld \(change.button)")
                            tabletHeldButtons.remove(change.button)
                        }
                    }
                case .proximityOut:
                    #expect(tabletInProximity, "ProximityOut while away")
                    tabletInProximity = false
                    tabletTool = nil
                    tabletTipDown = false
                    tabletHeldButtons.removeAll()
                case .gesture:
                    tabletGestureCount += 1
                }

            case .selection, .display, .watch, .took, .audio, .mic, .micPacket:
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

    @Test func submitTerminalTextHandlesSingleLineMultiLineCRLFEmptyAndLongChunking() throws {
        var keyboard = Keyboard()
        var daemon = ReferenceDaemonInputState()

        // 1. Empty / whitespace-only inputs are clean no-ops.
        #expect(keyboard.submitTerminalText("").isEmpty)
        #expect(keyboard.submitTerminalText("   \t\r\n  \n ").isEmpty)
        #expect(!daemon.focused && daemon.commits.isEmpty)

        // 2. Single-line trims trailing whitespace/newlines and appends Return tap.
        let single = keyboard.submitTerminalText("claude --fix  \n\t ")
        try daemon.apply(single)
        #expect(
            single == [
                .textCommit(try TextCommit("claude --fix")),
                .keyboardEnter(try KeyboardEnter(pressed: [], locked: [])),
                .key(Key(usage: .enter, state: .pressed)),
                .key(Key(usage: .enter, state: .released)),
            ])
        #expect(daemon.heldKeys.isEmpty)

        // 3. Multi-line emits Shift+Return between lines and plain Return at end.
        let multi = keyboard.submitTerminalText("line 1\nline 2\nline 3")
        try daemon.apply(multi)
        let shiftReturn: [Up] = [
            .key(Key(usage: .shiftLeft, state: .pressed)),
            .key(Key(usage: .enter, state: .pressed)),
            .key(Key(usage: .enter, state: .released)),
            .key(Key(usage: .shiftLeft, state: .released)),
        ]
        let enterTap: [Up] = [
            .key(Key(usage: .enter, state: .pressed)),
            .key(Key(usage: .enter, state: .released)),
        ]
        #expect(
            multi
                == [.textCommit(try TextCommit("line 1"))]
                    + shiftReturn
                    + [.textCommit(try TextCommit("line 2"))]
                    + shiftReturn
                    + [.textCommit(try TextCommit("line 3"))]
                    + enterTap)
        #expect(daemon.heldKeys.isEmpty)

        // 4. CRLF, lone CR, internal blank line, and NUL stripping normalize cleanly.
        let crlf = keyboard.submitTerminalText("alpha\r\n\r\nbeta\rgam\0ma\r\n  ")
        try daemon.apply(crlf)
        #expect(
            crlf
                == [.textCommit(try TextCommit("alpha"))]
                    + shiftReturn
                    + shiftReturn
                    + [.textCommit(try TextCommit("beta"))]
                    + shiftReturn
                    + [.textCommit(try TextCommit("gamma"))]
                    + enterTap)
        #expect(daemon.heldKeys.isEmpty)

        // 5. Long >4096-byte UTF-8 line splits cleanly into <=4096-byte chunks before Shift+Return.
        let longLine = String(repeating: "é", count: 2500)  // 5000 UTF-8 bytes
        let longUps = keyboard.submitTerminalText("\(longLine)\ntail")
        try daemon.apply(longUps)
        let chunkedStrings: [String] = longUps.compactMap { up in
            if case .textCommit(let tc) = up {
                #expect(tc.text.utf8.count <= TextCommit.maxBytes)
                return tc.text
            }
            return nil
        }
        #expect(chunkedStrings.count == 3)
        #expect(chunkedStrings[0] + chunkedStrings[1] == longLine)
        #expect(chunkedStrings[2] == "tail")
        #expect(Array(longUps.suffix(2)) == enterTap)
        #expect(daemon.heldKeys.isEmpty)

        // 6. Active KeyBar control latch does NOT hijack literal Write Bar prompts (e.g. "y").
        keyboard.controlLatch = .next
        let yesUps = keyboard.submitTerminalText("y")
        try daemon.apply(yesUps)
        #expect(yesUps == [.textCommit(try TextCommit("y"))] + enterTap)
        #expect(daemon.heldKeys.isEmpty)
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
                    if case .pointer(.move(let pressMove)) = began.first(where: {
                        if case .pointer(.move(let pm)) = $0,
                            pm.buttons.contains(where: { $0.button == .primary && $0.state == .pressed })
                        {
                            return true
                        }
                        return false
                    }) {
                        let expectedAnchor = Pointer.point(for: anchor, on: fit.surface, of: desk)
                        #expect(pressMove.at == expectedAnchor)
                    }
                    try daemon.apply(pointer.release(.primary, at: place, on: fit.surface, of: desk))
                    dragCount += 1
                case 4:
                    try daemon.apply(pointer.pencilBegan(at: place, on: fit.surface, of: desk))
                    try daemon.apply(pointer.pencilMoved(to: place, on: fit.surface, of: desk))
                    try daemon.apply(pointer.pencilEnded(at: place, on: fit.surface, of: desk))
                    pencilCount += 1
                case 5:
                    let phase: ScrollGesturePhase? = rng.pick([nil, .began, .changed, .ended, .cancelled])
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
                    .move(
                        try PointerMove(
                            at: Pointer.point(for: rightAt, on: fit.surface, of: desk),
                            buttons: [ButtonChange(button: .secondary, state: .pressed)]))),
                .pointer(
                    .buttons(
                        try PointerButtons(
                            buttons: [ButtonChange(button: .secondary, state: .released)]))),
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
                    .move(
                        try PointerMove(
                            at: Pointer.point(for: middleAt, on: fit.surface, of: desk),
                            buttons: [ButtonChange(button: .tertiary, state: .pressed)]))),
                .pointer(
                    .buttons(
                        try PointerButtons(
                            buttons: [ButtonChange(button: .tertiary, state: .released)]))),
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
                if case .pointer(.scroll(.discrete(let ds))) = up {
                    totalDy120 += ds.dy120
                }
            }
        }
        #expect(totalDy120 == 120)
    }

    @Test func continuousScrollDefersBeganUntilFirstNonZeroDelta() throws {
        let desk = try Desk(width: 2388, height: 1668)
        let fit = try Fit(desk, in: WindowSize(width: 1194, height: 834), pixelsPerPoint: 2)
        var pointer = Pointer()
        var daemon = ReferenceDaemonInputState()

        // Zero-delta .began is deferred (not dropped silently without marking .began pending).
        let beganZero = pointer.continuousScroll(
            dx: 0, dy: 0, phase: .began, at: nil, on: fit.surface, of: desk)
        #expect(beganZero.isEmpty)

        // First non-zero .changed promotes its phase to .began!
        let moved = pointer.continuousScroll(
            dx: 0, dy: 4.0, phase: .changed, at: nil, on: fit.surface, of: desk)
        try daemon.apply(moved)
        guard case .pointer(.scroll(.continuous(.move(let sm1))))? = moved.first else {
            Issue.record("expected continuous scroll move event")
            return
        }
        #expect(sm1.phase == .began)
        #expect(sm1.dy > 0)

        // Subsequent .changed keeps .changed, and .ended with 0 delta emits .stop(.ended).
        let moved2 = pointer.continuousScroll(
            dx: 0, dy: 2.0, phase: .changed, at: nil, on: fit.surface, of: desk)
        try daemon.apply(moved2)
        guard case .pointer(.scroll(.continuous(.move(let sm2))))? = moved2.first else {
            Issue.record("expected second continuous scroll move event")
            return
        }
        #expect(sm2.phase == .changed)

        let ended = pointer.continuousScroll(
            dx: 0, dy: 0, phase: .ended, at: nil, on: fit.surface, of: desk)
        try daemon.apply(ended)
        #expect(ended == [.pointer(.scroll(.continuous(.stop(.ended))))])

        // If a gesture begins with (0,0) and ends with (0,0) without ever moving, emit nothing.
        #expect(
            pointer.continuousScroll(
                dx: 0, dy: 0, phase: .began, at: nil, on: fit.surface, of: desk
            ).isEmpty)
        #expect(
            pointer.continuousScroll(
                dx: 0, dy: 0, phase: .ended, at: nil, on: fit.surface, of: desk
            ).isEmpty)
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

    @Test func hardwarePasteGateOrdersKeysAndRecoversCleanlyAcrossAlertFocusLoss() throws {
        var keyboard = Keyboard()
        var gate = HardwarePasteGate()
        var daemon = ReferenceDaemonInputState()

        // Case 1: Normal async paste read (no focus loss, e.g. Paste from Other Apps = Allow).
        // Ctrl is already pressed; V triggers gate, and user releases V & Ctrl while read runs.
        try daemon.apply(keyboard.press(usage: .controlLeft, modifiers: [.control]))
        #expect(daemon.heldKeys == [.controlLeft])

        let vDown = HardwarePasteGate.QueuedEvent.press(
            hid: KeyUsage.keyV.hid, modifiers: [.control], locks: [], unmodified: "v")
        gate.begin(
            triggerUsage: .keyV,
            triggerModifiers: [.control],
            triggerLocks: [],
            initialEvent: vDown)
        #expect(gate.isGating)
        let queuedVUp = gate.enqueue(.release(hid: KeyUsage.keyV.hid, modifiers: [.control]))
        let queuedCtrlUp = gate.enqueue(.release(hid: KeyUsage.controlLeft.hid, modifiers: []))
        #expect(queuedVUp && queuedCtrlUp)

        // Paste read completes and sends Up.selection first, then flushes gate in exact order.
        let flushed = gate.finish(outcome: .synced, into: &keyboard)
        #expect(!gate.isGating)
        try daemon.apply(flushed)
        #expect(
            flushed == [
                .key(Key(usage: .keyV, state: .pressed)),
                .key(Key(usage: .keyV, state: .released)),
                .key(Key(usage: .controlLeft, state: .released)),
            ])
        #expect(daemon.heldKeys.isEmpty)

        // Case 2: iOS "Allow Paste" alert steals focus mid-read -> releaseFocus() sends Up.leave,
        // user taps "Allow Paste" -> gate replays one clean balanced Ctrl+Shift+V chord!
        try daemon.apply(keyboard.press(usage: .controlLeft, modifiers: [.control]))
        try daemon.apply(keyboard.press(usage: .shiftLeft, modifiers: [.control, .shift]))
        gate.begin(
            triggerUsage: .keyV,
            triggerModifiers: [.control, .shift],
            triggerLocks: [],
            initialEvent: .press(
                hid: KeyUsage.keyV.hid, modifiers: [.control, .shift], locks: [], unmodified: "v"))
        gate.focusLost()
        try daemon.apply(keyboard.leave())
        #expect(!daemon.focused && daemon.heldKeys.isEmpty)

        let replayed = gate.finish(outcome: .synced, into: &keyboard)
        try daemon.apply(replayed)
        #expect(daemon.focused && daemon.heldKeys.isEmpty)
        #expect(
            replayed.contains(.key(Key(usage: .keyV, state: .pressed)))
                && replayed.contains(.key(Key(usage: .keyV, state: .released))))

        // Case 3: Focus lost and user taps "Don't Allow" -> gate cancels cleanly without pasting.
        gate.begin(
            triggerUsage: .keyV,
            triggerModifiers: [.control],
            triggerLocks: [],
            initialEvent: vDown)
        gate.focusLost()
        try daemon.apply(keyboard.leave())
        #expect(gate.finish(outcome: .denied, into: &keyboard).isEmpty)
        #expect(!daemon.focused && daemon.heldKeys.isEmpty)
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
        #expect(register.offer(board, session: .detached, trigger: .automatic) == nil)
        #expect(register.offer(board, session: .connecting(1), trigger: .automatic) == nil)
        #expect(board.readCount == 0)

        // 2. Once session 1 opens, `.automatic` (unified clipboard) reads & sends once.
        #expect(register.offer(board, session: .open(1), trigger: .automatic) == sel1)
        #expect(board.readCount == 1)
        #expect(register.offer(board, session: .open(1), trigger: .automatic) == nil)
        #expect(board.readCount == 1)

        // 3. Reconnect to session 2 with unchanged local clipboard: `.automatic` delivers cached
        //    selection to session 2 WITHOUT re-reading UIPasteboard (zero extra paste prompts!).
        #expect(register.offer(board, session: .detached, trigger: .automatic) == nil)
        #expect(register.offer(board, session: .connecting(2), trigger: .automatic) == nil)
        #expect(register.offer(board, session: .open(2), trigger: .automatic) == sel1)
        #expect(board.readCount == 1)
        #expect(register.offer(board, session: .open(2), trigger: .automatic) == nil)
        #expect(board.readCount == 1)

        // 4. Denied read is permanently silenced for `.automatic` (no modal re-prompt loop on
        //    sceneActive / sessionOpened!), and ONLY retries on `.explicitPaste` or new changeCount!
        board.result = .denied
        board.changeCount = 11
        #expect(register.offer(board, session: .open(2), trigger: .automatic) == nil)
        #expect(board.readCount == 2)
        // Repeated `.automatic` offers NEVER re-query pasteboard!
        #expect(register.offer(board, session: .open(2), trigger: .automatic) == nil)
        #expect(register.offer(board, session: .open(3), trigger: .automatic) == nil)
        #expect(board.readCount == 2)
        // Explicit user paste retries the previously denied changeCount and succeeds!
        board.result = .selection(sel2)
        #expect(register.offer(board, session: .open(2), trigger: .explicitPaste) == sel2)
        #expect(board.readCount == 3)
        #expect(register.offer(board, session: .open(2), trigger: .explicitPaste) == nil)
        #expect(board.readCount == 3)

        // 5. Genuinely empty pasteboard caches .empty(changeCount) and does not re-scan.
        board.result = .empty
        board.changeCount = 12
        #expect(register.offer(board, session: .open(2), trigger: .automatic) == nil)
        #expect(register.offer(board, session: .open(2), trigger: .explicitPaste) == nil)
        #expect(board.readCount == 4)

        // 6. Background -> copy new text in Safari -> return -> new session connecting -> open:
        //    detached & connecting never eat the new changeCount; `.open(3)` automatic syncs sel2!
        board.result = .selection(sel2)
        board.changeCount = 13
        #expect(register.offer(board, session: .detached, trigger: .automatic) == nil)
        #expect(register.offer(board, session: .connecting(3), trigger: .automatic) == nil)
        #expect(board.readCount == 4)
        #expect(register.offer(board, session: .open(3), trigger: .automatic) == sel2)
        #expect(board.readCount == 5)
        #expect(register.offer(board, session: .open(3), trigger: .automatic) == nil)
        #expect(board.readCount == 5)

        // 7. Inbound desktop selection via take(_:into:) NEVER echoes back on current OR new sessions.
        register.take(fromDesktop, into: board)
        #expect(board.changeCount == 14)
        #expect(register.offer(board, session: .open(3), trigger: .explicitPaste) == nil)
        #expect(register.offer(board, session: .open(4), trigger: .explicitPaste) == nil)
        #expect(board.readCount == 5)

        // 8. Concealed entry (password manager) is never read or sent on current OR new sessions.
        board.changeCount = 15
        board.isConcealed = true
        #expect(register.offer(board, session: .open(4), trigger: .explicitPaste) == nil)
        #expect(register.offer(board, session: .open(5), trigger: .explicitPaste) == nil)
        #expect(board.readCount == 5)

        // 9. Subsequent non-concealed copy syncs cleanly again.
        board.result = .selection(sel1)
        board.isConcealed = false
        board.changeCount = 16
        #expect(register.offer(board, session: .open(5), trigger: .automatic) == sel1)
        #expect(board.readCount == 6)

        // 10. A no-op write (unsupported MIME that does not advance changeCount) does not mark
        //     the current local count as remote.
        board.writeAdvancesCount = false
        register.take(fromDesktop, into: board)
        #expect(register.offer(board, session: .open(6), trigger: .automatic) == sel1)
        #expect(board.readCount == 6)
    }
}

@Suite struct TabletTests {
    @Test func sphericalTiltRollPressureAndHoverQuantizationMath() {
        // Perpendicular (altitude = pi/2) -> tilt (0, 0).
        let vertical = Tablet.quantizeSphericalTilt(
            altitudeAngle: .pi / 2, azimuthX: 1, azimuthY: 0)
        #expect(vertical.tiltX256 == 0 && vertical.tiltY256 == 0)

        // Flat pointing +X (altitude = 0, azimuth = (1, 0)) -> (+90 deg, 0) = (+23040, 0).
        let flatRight = Tablet.quantizeSphericalTilt(
            altitudeAngle: 0, azimuthX: 1, azimuthY: 0)
        #expect(flatRight.tiltX256 == 23_040 && flatRight.tiltY256 == 0)

        // 45 deg tilted toward +X -> (+45 deg, 0) = (+11520, 0).
        let tilt45X = Tablet.quantizeSphericalTilt(
            altitudeAngle: .pi / 4, azimuthX: 1, azimuthY: 0)
        #expect(tilt45X.tiltX256 == 11_520 && tilt45X.tiltY256 == 0)

        // 45 deg tilted toward -Y -> (0, -45 deg) = (0, -11520).
        let tilt45NegY = Tablet.quantizeSphericalTilt(
            altitudeAngle: .pi / 4, azimuthX: 0, azimuthY: -1)
        #expect(tilt45NegY.tiltX256 == 0 && tilt45NegY.tiltY256 == -11_520)

        // NaN/Inf safe.
        let nanTilt = Tablet.quantizeSphericalTilt(
            altitudeAngle: .nan, azimuthX: .infinity, azimuthY: -.infinity)
        #expect(nanTilt.tiltX256 == 0 && nanTilt.tiltY256 == 0)

        // Roll wraparound into [0, 92159].
        #expect(Tablet.quantizeRotation(radians: 0) == 0)
        #expect(Tablet.quantizeRotation(radians: .pi / 2) == 23_040)
        #expect(Tablet.quantizeRotation(radians: .pi) == 46_080)
        #expect(Tablet.quantizeRotation(radians: -.pi / 2) == 69_120)
        #expect(Tablet.quantizeRotation(radians: 2 * .pi) == 0)
        #expect(Tablet.quantizeRotation(degrees: 359.9999) == 0)
        #expect(Tablet.quantizeRotation(degrees: -90) == 69_120)
        #expect(Tablet.quantizeRotation(radians: .nan) == 0)

        // Pressure & hover zOffset.
        #expect(Tablet.quantizePressure(force: 0, maximumPossibleForce: 4.166) == 0)
        #expect(Tablet.quantizePressure(force: 4.166, maximumPossibleForce: 4.166) == 65_535)
        #expect(Tablet.quantizePressure(force: 2.0, maximumPossibleForce: 0) == 0)
        #expect(Tablet.quantizeUnit(0.0) == 0)
        #expect(Tablet.quantizeUnit(0.5) == 32_768)
        #expect(Tablet.quantizeUnit(1.0) == 65_535)
        #expect(Tablet.quantizeDeltaUs(seconds: 1.0 / 240.0) == 4_167)
        #expect(Tablet.quantizeDeltaUs(seconds: 5.0) == HoverPose.maxDtUs)
    }

    @Test func applePencilProHoverStroke240HzBatchingSqueezeDoubleTapAndCancel() throws {
        let desk = try Desk(width: 2752, height: 2064)
        let fit = try Fit(desk, in: WindowSize(width: 1376, height: 1032), pixelsPerPoint: 2)
        var tablet = Tablet()
        var daemon = ReferenceDaemonInputState()

        func makePose(
            x: Double,
            y: Double,
            force: Double = 0,
            zOffset: Double = 0.5,
            roll: Double = 0.25,
            dtUs: UInt32 = 0,
            tipDown: Bool = false
        ) throws -> TabletPose {
            try #require(
                Tablet.poseFromPencil(
                    at: try Place(x: x, y: y),
                    force: force,
                    maximumPossibleForce: 4.0,
                    zOffset: zOffset,
                    altitudeAngle: .pi / 3,
                    azimuthX: 1,
                    azimuthY: 0,
                    rollAngle: roll,
                    dtUs: dtUs,
                    tipDown: tipDown,
                    on: fit.surface,
                    of: desk))
        }

        // 1. Hover enters proximity with preferred .pen tool and HoverPose (distance > 0).
        let h1 = try makePose(x: 100, y: 200, zOffset: 0.75, tipDown: false)
        guard case .hover(let h1Pose) = h1 else {
            Issue.record("expected .hover pose")
            return
        }
        #expect(h1Pose.distance > 0)
        try daemon.apply(tablet.hoverEntered(pose: h1))
        #expect(tablet.isInProximity && !tablet.isTipDown)
        #expect(daemon.tabletInProximity && daemon.tabletTool == .pen && !daemon.tabletTipDown)

        // 2. Touch begins -> ContactPose (pressure > 0); hoverExited during contact MUST NOT break stroke!
        let c1 = try makePose(x: 100, y: 200, force: 1.5, zOffset: 0.3, dtUs: 0, tipDown: true)
        guard case .contact(let c1Pose) = c1 else {
            Issue.record("expected .contact pose")
            return
        }
        #expect(c1Pose.pressure > 0)
        try daemon.apply(tablet.touchBegan(poses: [c1]))
        #expect(tablet.isTipDown && daemon.tabletTipDown)
        #expect(tablet.hoverExited().isEmpty)
        #expect(daemon.tabletInProximity && daemon.tabletTipDown)

        // 3. 240 Hz batch of 150 coalesced poses splits cleanly into 64 + 64 + 22 chunks
        //    with dtUs == 0 on the first pose of every chunk!
        var burst: [TabletPose] = []
        for i in 0..<150 {
            burst.append(
                try makePose(
                    x: 100 + Double(i),
                    y: 200 + Double(i) * 0.5,
                    force: 2.0,
                    dtUs: i == 0 ? 0 : 4_167,
                    tipDown: true))
        }
        let burstUps = tablet.touchMoved(poses: burst)
        #expect(burstUps.count == 3)
        try daemon.apply(burstUps)

        // 4. Touch ends -> lifts tip via .hover while staying in proximity so lifting never flickers.
        let endPose = try makePose(x: 260, y: 280, force: 0.2, dtUs: 4_167, tipDown: true)
        try daemon.apply(tablet.touchEnded(poses: [endPose]))
        #expect(tablet.isInProximity && !tablet.isTipDown)
        #expect(daemon.tabletInProximity && !daemon.tabletTipDown)

        // 5. Squeeze began -> presses .stylus; Squeeze ended -> releases .stylus.
        let h2 = try makePose(x: 270, y: 285, zOffset: 0.4, tipDown: false)
        try daemon.apply(tablet.squeezeBegan(hoverPose: h2))
        #expect(daemon.tabletHeldButtons == [.stylus])
        try daemon.apply(tablet.squeezeEnded(hoverPose: h2))
        #expect(daemon.tabletHeldButtons.isEmpty)

        // 6. Double-Tap sends raw gesture(.doubleTap) in proximity without mutating local tool!
        let tapUpsIn = tablet.doubleTap()
        #expect(tapUpsIn == [.tablet(.gesture(.doubleTap))])
        try daemon.apply(tapUpsIn)
        #expect(daemon.tabletInProximity && daemon.tabletTool == .pen)
        #expect(daemon.tabletGestureCount == 1)

        // 7. Double-Tap while away ALSO sends raw gesture(.doubleTap) cleanly.
        try daemon.apply(tablet.hoverExited())
        #expect(!tablet.isInProximity && !daemon.tabletInProximity)
        let tapUpsAway = tablet.doubleTap()
        #expect(tapUpsAway == [.tablet(.gesture(.doubleTap))])
        try daemon.apply(tapUpsAway)
        #expect(daemon.tabletGestureCount == 2)
        try daemon.apply(tablet.hoverEntered(pose: h1))
        #expect(daemon.tabletTool == .pen)

        // 8. Leave while drawing + squeezing cleanly lifts tip, releases button, and proximityOut.
        try daemon.apply(tablet.touchBegan(poses: [c1]))
        try daemon.apply(tablet.squeezeBegan())
        #expect(daemon.tabletTipDown && daemon.tabletHeldButtons == [.stylus])
        try daemon.apply(tablet.leave())
        #expect(!tablet.isInProximity && !daemon.tabletInProximity)
        #expect(!daemon.tabletTipDown && daemon.tabletHeldButtons.isEmpty)
    }

    @Test func randomizedTabletSequencesAlwaysRespectDaemonInvariants() throws {
        var rng = Xorshift(0xA5A5_1234_9876_FEDC)
        let desk = try Desk(width: 2388, height: 1668)
        let fit = try Fit(desk, in: WindowSize(width: 1194, height: 834), pixelsPerPoint: 2)

        for _ in 0..<200 {
            var tablet = Tablet()
            var daemon = ReferenceDaemonInputState()

            for _ in 0..<40 {
                let place = try Place(x: rng.double(0, 1194), y: rng.double(0, 834))
                let pose = try #require(
                    Tablet.poseFromPencil(
                        at: place,
                        force: rng.double(0, 4),
                        maximumPossibleForce: 4.0,
                        zOffset: rng.double(0, 1),
                        altitudeAngle: rng.double(0, .pi / 2),
                        azimuthX: rng.double(-1, 1),
                        azimuthY: rng.double(-1, 1),
                        rollAngle: rng.double(-6.28, 12.56),
                        dtUs: UInt32(rng.below(10_000)),
                        tipDown: rng.once(in: 2),
                        on: fit.surface,
                        of: desk))

                switch rng.below(11) {
                case 0:
                    try daemon.apply(tablet.hoverEntered(pose: pose))
                case 1:
                    let count = rng.range(1, 5)
                    try daemon.apply(tablet.hoverMoved(poses: Array(repeating: pose, count: count)))
                case 2:
                    try daemon.apply(tablet.hoverExited())
                case 3:
                    let count = rng.range(1, 5)
                    try daemon.apply(tablet.touchBegan(poses: Array(repeating: pose, count: count)))
                case 4:
                    let count = rng.range(1, 70)
                    try daemon.apply(tablet.touchMoved(poses: Array(repeating: pose, count: count)))
                case 5:
                    try daemon.apply(tablet.touchEstimatedUpdate(pose: pose))
                case 6:
                    try daemon.apply(tablet.touchEnded(poses: rng.once(in: 2) ? [pose] : []))
                case 7:
                    try daemon.apply(tablet.touchCancelled())
                case 8:
                    try daemon.apply(
                        rng.once(in: 2)
                            ? tablet.squeezeBegan(hoverPose: rng.once(in: 2) ? pose : nil)
                            : tablet.squeezeEnded(hoverPose: rng.once(in: 2) ? pose : nil))
                case 9:
                    try daemon.apply(tablet.doubleTap())
                default:
                    try daemon.apply(tablet.leave())
                }
            }
            try daemon.apply(tablet.leave())
            #expect(!daemon.tabletInProximity && !daemon.tabletTipDown && daemon.tabletHeldButtons.isEmpty)
        }
    }

    @Test func pencilScrollClutchHoverTouchDeadzoneDrainCancelAndFocusLoss() throws {
        let desk = try Desk(width: 2388, height: 1668)
        let fit = try Fit(desk, in: WindowSize(width: 1194, height: 834), pixelsPerPoint: 2)
        var pointer = Pointer()
        var daemon = ReferenceDaemonInputState()

        func emit(_ output: PencilScrollClutch.ScrollOutput) throws -> [Up] {
            let ups = pointer.continuousScroll(
                dx: output.dx,
                dy: output.dy,
                phase: output.phase,
                at: output.anchor,
                on: fit.surface,
                of: desk)
            try daemon.apply(ups)
            return ups
        }

        // 1. Hover scroll: deadzone (<= 2.0 pt stays .armed), deduplication, natural direction * 1.8, clean .ended.
        var clutch = PencilScrollClutch.off
        let anchor = try Place(x: 500, y: 400)
        clutch.squeezeBegan(at: anchor, hasLiveContact: false)
        #expect(clutch == .armed(anchor: anchor))
        #expect(clutch.isEngaged && clutch.isSuppressingTabletInput)

        // Duplicate anchor and moves within 2.0 pt deadzone emit nothing.
        let dupAnchor = clutch.moved(to: anchor)
        let deadEdge = clutch.moved(to: try Place(x: 500, y: 398.0))
        let deadDiag = clutch.moved(to: try Place(x: 501.4, y: 398.6))
        #expect(dupAnchor == nil && deadEdge == nil && deadDiag == nil)
        #expect(clutch == .armed(anchor: anchor))

        // Crossing 2.0 pt deadzone transitions .armed -> .scrolling with natural scroll (-dy * 1.8).
        let p1 = try Place(x: 500, y: 390)
        let rawOut1 = clutch.moved(to: p1)
        let out1 = try #require(rawOut1)
        #expect(out1 == PencilScrollClutch.ScrollOutput(dx: 0, dy: 18.0, phase: .began, anchor: anchor))
        #expect(clutch == .scrolling(anchor: anchor, last: p1))
        let ups1 = try emit(out1)
        #expect(ups1.count == 1)
        #expect(daemon.heldButtons.isEmpty)

        // Duplicate point from squeeze.changed + pencilHovered is deduplicated cleanly.
        let dupP1 = clutch.moved(to: p1)
        #expect(dupP1 == nil)

        // Subsequent move emits .changed anchored at the original squeeze anchor.
        let p2 = try Place(x: 505, y: 370)
        let rawOut2 = clutch.moved(to: p2)
        let out2 = try #require(rawOut2)
        #expect(
            out2
                == PencilScrollClutch.ScrollOutput(
                    dx: -9.0, dy: 36.0, phase: .changed, anchor: anchor))
        _ = try emit(out2)

        // Releasing squeeze while hovering emits .ended and returns directly to .off.
        let rawEndOut = clutch.squeezeEnded(cancelled: false, hasLiveContact: false)
        let endOut = try #require(rawEndOut)
        #expect(endOut == PencilScrollClutch.ScrollOutput(dx: 0, dy: 0, phase: .ended, anchor: anchor))
        let endUps = try emit(endOut)
        #expect(endUps == [.pointer(.scroll(.continuous(.stop(.ended))))])
        #expect(clutch == .off)
        #expect(!clutch.isEngaged && !clutch.isSuppressingTabletInput)

        // 2. Delayed anchor (hoverPose == nil on Squeeze began) establishes anchor on first move.
        clutch.squeezeBegan(at: nil, hasLiveContact: false)
        #expect(clutch == .armed(anchor: nil))
        let setAnchor = clutch.moved(to: anchor)
        #expect(setAnchor == nil)
        #expect(clutch == .armed(anchor: anchor))
        let rawDelayedOut = clutch.moved(to: try Place(x: 500, y: 410))
        let delayedOut = try #require(rawDelayedOut)
        #expect(delayedOut.phase == .began && delayedOut.dy == -18.0 && delayedOut.anchor == anchor)
        _ = try emit(delayedOut)
        let rawCancelSqueeze = clutch.squeezeEnded(cancelled: true, hasLiveContact: false)
        let cancelSqueeze = try #require(rawCancelSqueeze)
        #expect(cancelSqueeze.phase == .cancelled)
        _ = try emit(cancelSqueeze)
        #expect(clutch == .off)

        // 3. Touch-on-glass scroll + release-while-touching transitions to .drainingTouchUntilLift
        //    so lifting or sliding never causes a stray click or text selection!
        clutch.squeezeBegan(at: anchor, hasLiveContact: false)
        let touchDown = clutch.touchBegan(at: anchor)
        #expect(touchDown.suppressed && touchDown.scroll == nil)
        let touchDrag = clutch.touchMoved(at: try Place(x: 500, y: 420))
        #expect(touchDrag.suppressed)
        let dragScroll = try #require(touchDrag.scroll)
        #expect(dragScroll.phase == .began && dragScroll.dy == -36.0)
        _ = try emit(dragScroll)

        // Release Squeeze while tip is STILL on glass -> emits .ended & enters .drainingTouchUntilLift.
        let rawReleaseOnGlass = clutch.squeezeEnded(cancelled: false, hasLiveContact: true)
        let releaseOnGlass = try #require(rawReleaseOnGlass)
        #expect(releaseOnGlass.phase == .ended)
        _ = try emit(releaseOnGlass)
        #expect(clutch == .drainingTouchUntilLift)
        #expect(!clutch.isEngaged && clutch.isSuppressingTabletInput)

        // Sliding tip while draining emits NO scroll and stays suppressed!
        let drainedMove = clutch.touchMoved(at: try Place(x: 500, y: 440))
        #expect(drainedMove.suppressed && drainedMove.scroll == nil)
        #expect(clutch == .drainingTouchUntilLift)

        // Lifting tip ends drain and suppresses tablet.touchEnded; next tap works normally!
        let suppressedLift = clutch.touchEnded()
        #expect(suppressedLift)
        #expect(clutch == .off)
        let normalTap = clutch.touchBegan(at: anchor)
        #expect(!normalTap.suppressed && normalTap.scroll == nil)

        // 4. Mid-desktop-drag guard: squeezing while ALREADY touching desktop in .off does NOT hijack.
        clutch.squeezeBegan(at: anchor, hasLiveContact: true)
        #expect(clutch == .off)

        // 5. Focus loss / teardown cancels active scroll with .cancelled and resets to .off.
        clutch.squeezeBegan(at: anchor, hasLiveContact: false)
        let rawBeginForCancel = clutch.moved(to: try Place(x: 500, y: 380))
        let beginForCancel = try #require(rawBeginForCancel)
        _ = try emit(beginForCancel)
        let rawFocusCancel = clutch.cancel()
        let focusCancel = try #require(rawFocusCancel)
        #expect(focusCancel == PencilScrollClutch.ScrollOutput(dx: 0, dy: 0, phase: .cancelled, anchor: anchor))
        let cancelUps = try emit(focusCancel)
        #expect(cancelUps == [.pointer(.scroll(.continuous(.stop(.cancelled))))])
        #expect(clutch == .off)

        // Cancelling while .armed (before scrolling began) emits nil and resets cleanly to .off.
        clutch.squeezeBegan(at: anchor, hasLiveContact: false)
        let armedCancel = clutch.cancel()
        #expect(armedCancel == nil)
        #expect(clutch == .off)
    }
}
