import Foundation
import Synchronization
import Testing

#if canImport(CoreGraphics)
    import CoreGraphics
#endif
#if canImport(UIKit)
    import UIKit
#endif

@testable import Skiff
@testable import SkiffView
@testable import SkiffWire

@Suite struct ScreenTests {
    @Test func desktopClearsHousingButKeepsTheBottomForTheKeyboardGuide() throws {
        let portrait = CGRect(x: 0, y: 0, width: 393, height: 852)
        let safe = CGRect(x: 0, y: 59, width: 393, height: 759)
        let frame = desktopFrame(in: portrait, safeArea: safe)
        #expect(frame == CGRect(x: 0, y: 59, width: 393, height: 793))
        let size = WindowSize(width: frame.width, height: frame.height)
        let wish = DisplayTarget.wish(for: size, scale: 3)
        #expect(wish == (try DisplayWish(width: 1179, height: 2379, scale120: 360)))

        let tablet = CGRect(x: 0, y: 0, width: 1194, height: 834)
        #expect(desktopFrame(in: tablet, safeArea: tablet) == tablet)
        #expect(desktopFrame(in: tablet, safeArea: .null) == .zero)
    }

    @Test func desktopOnlyInsetsSidesThatOverlapTheHousing() {
        let landscape = CGRect(x: 0, y: 0, width: 852, height: 393)
        let safe = CGRect(x: 59, y: 0, width: 734, height: 372)
        let full = desktopFrame(in: landscape, safeArea: safe)
        #expect(full == CGRect(x: 59, y: 0, width: 734, height: 393))

        // Opening the drawer narrows the desktop from the right. An already
        // inset host sees the same window safe area in its own coordinates.
        let split = CGRect(x: 0, y: 0, width: 500, height: 393)
        let left = desktopFrame(in: split, safeArea: safe)
        #expect(left == CGRect(x: 59, y: 0, width: 441, height: 393))
        #expect(desktopFrame(in: split, safeArea: safe.offsetBy(dx: -59, dy: 0)) == split)
    }

    @Test func fitSnapsHeightToWholeDisplayPixelsAndCentersSurface() throws {
        var rng = Xorshift(0x9E37_79B9_7F4A_7C15)
        for _ in 0..<1000 {
            let desk = try Desk(width: rng.range(1, 5000), height: rng.range(1, 5000))
            let window = WindowSize(width: rng.double(10, 3000), height: rng.double(10, 3000))
            let scale = Double(rng.range(1, 4))
            let fit = try Fit(desk, in: window, pixelsPerPoint: scale)
            let s = fit.surface
            let close = { (a: Double, b: Double) in abs(a - b) <= 1e-9 * max(1, abs(a), abs(b)) }

            #expect(close(s.width, Double(desk.width) * fit.scale))
            #expect(close(s.height, Double(desk.height) * fit.scale))
            #expect(close(s.left * 2 + s.width, window.width))
            #expect(close(s.top * 2 + s.height, window.height))
            let devicePixels = s.height * scale
            #expect(close(devicePixels, devicePixels.rounded()))
        }

        let desk = try Desk(width: 1920, height: 1080)
        #expect(throws: NotASize.self) {
            _ = try Fit(desk, in: WindowSize(width: 0, height: 600), pixelsPerPoint: 2)
        }
        #expect(throws: NotASize.self) {
            _ = try Fit(desk, in: WindowSize(width: 800, height: 600), pixelsPerPoint: 0)
        }
    }

    @Test func displayTargetAndSightEmitScaleAwareDisplayWishes() throws {
        var target = DisplayTarget()

        // Non-8-aligned Retina iPad Pro 11" (1194 x 834 @ 2x -> 2388 x 1668, scale_120 = 240).
        let asked1 = target.ask(window: WindowSize(width: 1194, height: 834), scale: 2.0)
        let wish1 = try #require(asked1)
        #expect(wish1 == (try DisplayWish(width: 2388, height: 1668, scale120: 240)))
        // Duplicate suppressed.
        #expect(target.ask(window: WindowSize(width: 1194, height: 834), scale: 2.0) == nil)

        // Fractional scale (1.5x -> scale_120 = 180) triggers new wish.
        let asked2 = target.ask(window: WindowSize(width: 1000, height: 600), scale: 1.5)
        let wish2 = try #require(asked2)
        #expect(wish2 == (try DisplayWish(width: 1500, height: 900, scale120: 180)))

        // Invalid dimensions produce nil.
        #expect(DisplayTarget.wish(for: WindowSize(width: 0, height: 100), scale: 2.0) == nil)
        #expect(DisplayTarget.wish(for: WindowSize(width: 100, height: .nan), scale: 2.0) == nil)

        // Sight visibility transitions + SceneActivity gating (keyboard dismissal during
        // .foregroundInactive holds last shown DisplayWish without firing RandR resizes!).
        let hidden = Sight.hidden
        let shown1 = Sight(
            inWindow: true, activity: .foregroundActive, size: WindowSize(width: 1194, height: 834),
            scale: 2.0)
        let shown2 = Sight(
            inWindow: true, activity: .foregroundActive, size: WindowSize(width: 1000, height: 600),
            scale: 1.5)
        #expect(hidden.inputs(becoming: shown1) == [.display(wish1), .wantsVideo(true)])
        #expect(shown1.inputs(becoming: shown1).isEmpty)
        #expect(shown1.inputs(becoming: shown2) == [.display(wish2)])
        #expect(shown2.inputs(becoming: .hidden) == [.say(.leave), .wantsVideo(false)])

        // During .foregroundInactive (e.g. iPadOS dismissing keyboard right before .background),
        // updated(...) preserves the prior DisplayWish and emits ZERO DisplayWish inputs!
        let heldDuringKeyboardDismiss = shown1.updated(
            inWindow: true, activity: .foregroundInactive,
            size: WindowSize(width: 1032, height: 1376), scale: 2.0)
        #expect(heldDuringKeyboardDismiss == shown1)
        #expect(shown1.inputs(becoming: heldDuringKeyboardDismiss).isEmpty)

        // Entering .background transitions cleanly to .hidden.
        let backgrounded = heldDuringKeyboardDismiss.updated(
            inWindow: true, activity: .background,
            size: WindowSize(width: 1032, height: 1376), scale: 2.0)
        #expect(backgrounded == .hidden)
    }

    @Test func transientViewportLossHoldsVideoButLeavingTheWindowStopsIt() throws {
        let valid = WindowSize(width: 1032, height: 1376)
        let old = Sight(inWindow: true, activity: .foregroundActive, size: valid, scale: 2)
        let empty = WindowSize(width: 0, height: 0)
        for size in [empty, WindowSize(width: 1032, height: 0), WindowSize(width: .nan, height: 50)] {
            let interim = old.updatingViewport(
                inWindow: true, activity: .foregroundActive, size: size, scale: 2)
            #expect(old.inputs(becoming: interim).isEmpty)
            #expect(Sight.hidden.updatingViewport(
                inWindow: true, activity: .foregroundActive, size: size, scale: 2) == .hidden)
            let settled = interim.updatingViewport(
                inWindow: true, activity: .foregroundActive,
                size: WindowSize(width: 1032, height: 1054), scale: 2)
            let wish = try DisplayWish(width: 2064, height: 2108, scale120: 240)
            #expect(interim.inputs(becoming: settled) == [.display(wish)])
        }
        let away = old.updatingViewport(
            inWindow: true, activity: .foregroundInactive, size: empty, scale: 2)
        #expect(away == old)
        for next in [
            away.updatingViewport(inWindow: false, activity: .foregroundActive, size: valid, scale: 2),
            away.updatingViewport(inWindow: true, activity: .background, size: empty, scale: 2),
        ] {
            #expect(away.inputs(becoming: next) == [.say(.leave), .wantsVideo(false)])
        }
    }

    @Test func layerLossRestoresOnceWithoutNewFramesOrLocalInput() {
        var layer = DisplayRecovery.awaitingFirstImage
        func observe(
            ready: Bool, visible: Bool = true, flush: Bool = false,
            replay: Bool = false, expect state: DisplayRecovery
        ) {
            let result = layer.shouldReplay(ready: ready, visible: visible, needsFlush: flush)
            #expect(result == replay)
            #expect(layer == state)
        }
        observe(ready: false, expect: .awaitingFirstImage)
        observe(ready: true, expect: .ready)
        observe(ready: false, replay: true, expect: .restoring)
        observe(ready: false, expect: .restoring)
        observe(ready: true, expect: .ready)
        observe(ready: false, visible: false, expect: .lostWhileInactive)
        observe(ready: false, replay: true, expect: .restoring)
        observe(ready: false, expect: .restoring)
        observe(ready: true, visible: false, expect: .ready)
        observe(ready: true, expect: .ready)

        layer = .awaitingFirstImage
        observe(ready: false, flush: true, replay: true, expect: .restoring)
        observe(ready: false, flush: true, expect: .restoring)
        observe(ready: true, expect: .ready)
        observe(ready: true, flush: true, replay: true, expect: .restoring)
    }

    @Test func cursorImageDrawsWithinBoundsAndCreatesBGRA8CGImage() throws {
        // 2x2 premultiplied BGRA8 image.
        let bgra = Data([
            255, 0, 0, 255,     // pure blue
            0, 255, 0, 255,     // pure green
            0, 0, 255, 255,     // pure red
            0, 0, 0, 0,         // transparent
        ])
        let cursor = try CursorImage(width: 2, height: 2, hotX: 1, hotY: 0, bgra: bgra)
        let drawn = cursor.drawn(atScale: 1.0)
        #expect(drawn.width == CursorImage.drawnLeast)
        #expect(drawn.height == CursorImage.drawnLeast)
        #expect(drawn.hotX == 12 && drawn.hotY == 0)

        #if canImport(CoreGraphics)
            let cg = try #require(cursor.cgImage())
            #expect(cg.width == 2 && cg.height == 2)
            #expect(cg.alphaInfo == .premultipliedFirst)
            #expect(cg.byteOrderInfo == .order32Little)
        #endif
    }

    @Test func onScreenKeyboardRollingCushionSupportsRepeatedBackspaceAndWisprFlowProxy() {
        var osk = OnScreenKeyboard()
        let initial = OnScreenKeyboard.targetCushionCount
        #expect(osk.cushionCount == initial)
        #expect(osk.documentUTF16Length == initial)
        #expect(osk.selectedUTF16Range == initial..<initial)
        #expect(osk.markedUTF16Range == nil)
        #expect(osk.normalizationNeed == .none)
        #expect(osk.documentSubstring(in: (initial - 1)..<initial) == " ")

        // Simulate an out-of-process third-party keyboard extension (e.g. Wispr Flow) whose local
        // UITextDocumentProxy optimistically removes 1 char per deleteBackward() and receives a
        // fresh snapshot whenever TextEntry asynchronously runs normalize() at low-water.
        var proxyBeforeInput = osk.documentText
        var remoteDeletes = 0
        var normalizations = 0
        for _ in 0..<500 {
            #expect(!proxyBeforeInput.isEmpty, "proxy context must never drain to empty")
            // iPadOS 27+ selects the last code unit right before calling deleteBackward().
            let len = osk.documentUTF16Length
            osk.selectDocumentRange((len - 1)..<len)
            #expect(osk.selection == .trailing(utf16Count: 1))
            #expect(osk.selectedUTF16Range == (len - 1)..<len)

            let emitted = osk.deleteBackward()
            #expect(emitted == [.delete(before: 1, after: 0)])
            remoteDeletes += 1
            #expect(osk.selection == .caretAtEnd)
            #expect(osk.cushionCount >= 1)
            #expect(osk.documentUTF16Length >= 1)

            proxyBeforeInput.removeLast()
            if osk.normalizationNeed == .immediate {
                let normalized = osk.normalize()
                #expect(normalized)
                proxyBeforeInput = osk.documentText
                normalizations += 1
                #expect(osk.cushionCount == initial)
                #expect(osk.normalizationNeed == .none)
            }
        }
        #expect(remoteDeletes == 500)
        #expect(normalizations > 5)
        #expect(!proxyBeforeInput.isEmpty)

        // Idle normalization refills when cushion dropped below idleCushionFloor.
        var idleOsk = OnScreenKeyboard()
        for _ in 0..<(OnScreenKeyboard.targetCushionCount - OnScreenKeyboard.idleCushionFloor) {
            #expect(idleOsk.deleteBackward() == [.delete(before: 1, after: 0)])
            #expect(idleOsk.normalizationNeed == .none)
        }
        #expect(idleOsk.deleteBackward() == [.delete(before: 1, after: 0)])
        #expect(idleOsk.normalizationNeed == .whenIdle)
        let idleNormalized = idleOsk.normalize()
        #expect(idleNormalized)
        #expect(idleOsk.cushionCount == initial)
        #expect(idleOsk.normalizationNeed == .none)

        // OS hold-to-delete acceleration selecting all synthetic cushion spaces MUST clamp to 1
        // remote delete and request immediate proxy sync rather than nuking 64 remote chars!
        var accel = OnScreenKeyboard()
        accel.selectDocumentRange(0..<accel.documentUTF16Length)
        #expect(accel.deleteBackward() == [.delete(before: 1, after: 0)])
        #expect(accel.cushionCount == initial - 1)
        #expect(accel.normalizationNeed == .immediate)
        let accelNormalized = accel.normalize()
        #expect(accelNormalized)
        #expect(accel.cushionCount == initial)

        // Pure insertion at offset 0 (0..<0) MUST NOT emit a spurious backward delete!
        var pure = OnScreenKeyboard()
        #expect(pure.replaceDocumentRange(0..<0, with: "") == [])
        #expect(pure.replaceDocumentRange(0..<0, with: "hello") == [.commit("hello")])
        #expect(pure.history == "hello")
        #expect(pure.normalizationNeed == .immediate)
        let pureNormalized = pure.normalize()
        #expect(pureNormalized)

        // Cushion boundary edits: preserving space prefix emits no delete; replacing cushion
        // emits exactly 1 delete plus replacement text.
        var boundary = OnScreenKeyboard()
        let end = boundary.documentUTF16Length
        #expect(boundary.replaceDocumentRange((end - 1)..<end, with: " ") == [])
        #expect(boundary.replaceDocumentRange((end - 1)..<end, with: " hi") == [.commit("hi")])
        #expect(boundary.history == "hi")
        boundary.dismissed()
        let end2 = boundary.documentUTF16Length
        #expect(
            boundary.replaceDocumentRange((end2 - 1)..<end2, with: "x")
                == [.delete(before: 1, after: 0), .commit("x")])
        #expect(boundary.history == "x")

        // Wispr Flow word rewrite inside history strips common prefix and deletes exact chars!
        var rewrite = OnScreenKeyboard()
        #expect(rewrite.insert("teh") == [.commit("teh")])
        let rStart = rewrite.cushionCount
        let rEnd = rewrite.documentUTF16Length
        #expect(
            rewrite.replaceDocumentRange(rStart..<rEnd, with: "the")
                == [.delete(before: 2, after: 0), .commit("he")])
        #expect(rewrite.history == "the")

        // Emoji (2 UTF-16 code units, 1 Character): iPadOS selects (len-2)..<len and deletes 1 char!
        #expect(rewrite.insert("😀") == [.commit("😀")])
        let emojiEnd = rewrite.documentUTF16Length
        rewrite.selectDocumentRange((emojiEnd - 2)..<emojiEnd)
        #expect(rewrite.deleteBackward() == [.delete(before: 1, after: 0)])
        #expect(rewrite.history == "the")

        // Return (\n) clears history so documentContextBeforeInput never ends in a newline,
        // and flags immediate async proxy sync so subsequent Backspace works immediately.
        #expect(rewrite.insert("\n") == [.commit("\n")])
        #expect(rewrite.history.isEmpty)
        #expect(rewrite.normalizationNeed == .immediate)
        let rewriteNormalized = rewrite.normalize()
        #expect(rewriteNormalized)
        #expect(rewrite.deleteBackward() == [.delete(before: 1, after: 0)])

        // Active IME composition suppresses normalization until settled or dismissed.
        var ime = OnScreenKeyboard()
        for _ in 0..<50 { _ = ime.deleteBackward() }
        #expect(ime.normalizationNeed == .immediate)
        ime.compose("hel")
        #expect(ime.composing == "hel")
        #expect(ime.normalizationNeed == .none)
        let imeNormalized = ime.normalize()
        #expect(!imeNormalized)
        let cStart = ime.settledUTF16Length
        #expect(ime.markedUTF16Range == cStart..<(cStart + 3))
        #expect(ime.documentSubstring(in: cStart..<(cStart + 3)) == "hel")
        #expect(ime.deleteBackward() == [])
        #expect(ime.composing == "he")
        #expect(ime.replace(1..<2, with: "i") == [.commit("hi")])
        #expect(ime.composing.isEmpty)
        #expect(ime.history == "hi")
        #expect(ime.normalizationNeed == .immediate)

        ime.compose("abc")
        let abcStart = ime.settledUTF16Length
        #expect(ime.replaceDocumentRange((abcStart + 1)..<(abcStart + 3), with: "z") == [.commit("az")])
        #expect(ime.composing.isEmpty)

        ime.compose("world")
        #expect(ime.settle() == [.commit("world")])
        #expect(ime.insert("") == [])
        ime.compose("dropped")
        ime.dismissed()
        #expect(ime.composing.isEmpty)
        #expect(ime.history.isEmpty)
        #expect(ime.cushionCount == initial)
        #expect(ime.normalizationNeed == .none)
    }

    @Test func screenShowingStaysLiveAcrossVisibilityChangesWithoutFramesAndDimsOnlyOnSessionStop()
        throws
    {
        let desk = try Desk(width: 2388, height: 1668)
        let window = WindowSize(width: 1194, height: 834)
        let wish = try #require(DisplayTarget.wish(for: window, scale: 2.0))
        let fit = try Fit(desk, in: window, pixelsPerPoint: 2.0)

        var showing = ScreenShowing.nothing(.open)
        showing.attach()
        #expect(showing == .nothing(.open))
        showing.opened()
        #expect(showing == .nothing(.picture))
        showing.receiveFrame(desk)
        showing.lay { _ in .at(fit) }
        #expect(showing == .live(desk, .at(fit)))

        // Transient hide -> show (e.g. Control Center / app switcher / idle desktop returning 0
        // frames) MUST keep .live instead of getting stuck in .stale!
        showing.sightChanged(from: .shown(wish), to: .hidden)
        #expect(showing == .live(desk, .at(fit)))
        showing.sightChanged(from: .hidden, to: .shown(wish))
        #expect(showing == .live(desk, .at(fit)))

        // Only session teardown/end transitions .live -> .stale.
        showing.sessionStopped()
        #expect(showing == .stale(desk, .at(fit)))
    }

    @Test func microphoneWaitsForForegroundAndCurrentPeerConfirmation() {
        var demand = ForegroundMicrophone()
        #expect(demand.action(for: 7, activity: .foregroundActive, state: .off) == .wait)
        demand.enabled = true
        for phase: SceneActivity in [.background, .foregroundInactive] {
            #expect(demand.action(for: 7, activity: phase, state: .off) == .wait)
            #expect(demand.action(for: 7, activity: phase, state: .requested) == .wait)
        }
        #expect(demand.action(for: 7, activity: .foregroundActive, state: .off) == .request)
        #expect(demand.action(for: 7, activity: .foregroundActive, state: .requested) == .wait)
        demand.confirmed = 7
        #expect(demand.action(for: 7, activity: .background, state: .requested) == .wait)
        #expect(demand.action(for: 7, activity: .foregroundInactive, state: .requested) == .wait)
        #expect(demand.action(for: 8, activity: .foregroundActive, state: .requested) == .wait)
        #expect(demand.action(for: 7, activity: .foregroundActive, state: .requested) == .start)
        #expect(demand.action(for: 7, activity: .foregroundActive, state: .capturing(sessionID: 7)) == .wait)
        demand.enabled = false
        #expect(demand.action(for: 7, activity: .foregroundActive, state: .requested) == .wait)
    }

    @Test func slowVideoCanNeitherRequestNorSustainHighRefresh() {
        for interval: UInt64 in [33_333_333, 41_666_667, 100_000_000, 500_000_000] {
            var cadence = DisplayCadence.idle
            for i: UInt64 in 0..<10 {
                #expect(cadence.recordFrame(at: interval * i) == false)
            }
            #expect(cadence.recordInput(at: interval * 10) == true)
            var tick = interval * 11
            while tick < interval * 10 + DisplayCadence.holdDurationNs {
                #expect(cadence.recordFrame(at: tick) == false)
                tick += interval
            }
            #expect(cadence.checkCooldown(at: interval * 10 + DisplayCadence.holdDurationNs) == .fellIdle)
        }
    }

    @Test func disabledDisplayIgnoresLateFramesAndResumesWithoutStaleBoost() {
        let now = Mutex<UInt64>(0)
        let gate = DisplayCadenceGate(enabled: false, nowNs: { now.withLock { $0 } })
        #expect(!gate.recordInput())
        #expect(!gate.recordFrame())
        #expect(!gate.recordFrame())
        gate.setEnabled(true)
        #expect(!gate.recordFrame())
        now.withLock { $0 = DisplayCadence.frameBurstWindowNs }
        #expect(gate.recordFrame())
        gate.setEnabled(true)
        #expect(gate.isBoosted)
        gate.setEnabled(false)
        #expect(!gate.isBoosted)
        #expect(gate.checkCooldown() == .fellIdle)
        gate.setEnabled(true)
        #expect(!gate.recordFrame())
        #expect(gate.recordInput())
    }

    @Test func fastPairAcrossCooldownAndOutOfOrderDelivery() {
        var cadence = DisplayCadence.idle
        let hold = DisplayCadence.holdDurationNs
        #expect(cadence.recordInput(at: 0) == true)
        #expect(cadence.recordFrame(at: hold - 1) == false)
        #expect(cadence.checkCooldown(at: hold) == .fellIdle)
        #expect(cadence.recordFrame(at: 1) == false)
        #expect(cadence.recordFrame(at: hold + 1) == true)
        #expect(cadence.recordInput(at: 1) == false)
        #expect(cadence.recordFrame(at: 0) == false)
        #expect(cadence.checkCooldown(at: hold + 1) == .continueWaiting(remainingNs: hold))
    }

    @Test func displayCadenceIgnoresBlinksBoostsOnInputAndSustainedVideo() {
        let now = Mutex<UInt64>(10_000_000_000)
        let gate = DisplayCadenceGate(nowNs: { now.withLock { $0 } })

        #expect(DisplayCadence.holdDurationNs == 120_000_000)
        #expect(DisplayCadence.frameBurstWindowNs == 20_000_000)
        #expect(!gate.isBoosted)

        // Lone cursor blinks / 1 Hz status ticks (500 ms apart > 20 ms burst window) MUST NOT
        // wake 120 Hz ProMotion!
        for _ in 0..<5 {
            #expect(!gate.recordFrame())
            #expect(!gate.isBoosted)
            now.withLock { $0 += 500_000_000 }
        }

        // Two frames within 20 ms (e.g. 16 ms apart = real motion) wake 120 Hz on the 2nd frame.
        #expect(!gate.recordFrame())
        #expect(!gate.isBoosted)
        now.withLock { $0 += 16_000_000 }
        #expect(gate.recordFrame())
        #expect(gate.isBoosted)

        // Sustained 120 fps frames while .boosted all return false (zero @MainActor hops).
        for _ in 0..<120 {
            now.withLock { $0 += 8_333_333 }
            #expect(!gate.recordFrame())
        }
        #expect(gate.isBoosted)

        // Half a hold window after last frame: still boosted, returns exact remaining wait.
        now.withLock { $0 += DisplayCadence.holdDurationNs / 2 }
        #expect(gate.checkCooldown() == .continueWaiting(remainingNs: DisplayCadence.holdDurationNs / 2))
        #expect(gate.isBoosted)

        // Once the full hold window elapses with no new activity, transitions cleanly to .idle.
        now.withLock { $0 += DisplayCadence.holdDurationNs / 2 }
        #expect(gate.checkCooldown() == .fellIdle)
        #expect(!gate.isBoosted)

        // Local user input boosts IMMEDIATELY from .idle (and from .primed) without waiting for 2 frames.
        now.withLock { $0 += 50_000_000 }
        #expect(gate.recordInput())
        #expect(gate.isBoosted)

        // Focus loss / hide suspends immediately to .idle.
        gate.suspend()
        #expect(!gate.isBoosted)
        #expect(!gate.recordFrame())
        #expect(gate.recordInput())
        #expect(gate.isBoosted)
    }

    @Test func timedStreamOnlyConformsToFramedByteStreamWhenBaseDoes() {
        struct RawStream: ByteStream {
            func read() async -> Arrived { .ended("eof") }
            func write(_ data: Data) async throws(StreamFault) {}
            func close() async {}
        }
        struct FramedStream: FramedByteStream {
            func read() async -> Arrived { .ended("eof") }
            func readMessage() async -> FramedArrived { .ended("eof") }
            func write(_ data: Data) async throws(StreamFault) {}
            func close() async {}
        }
        struct PairTransport: Transport {
            let control: any ByteStream
            let laneStream: any ByteStream
            func openLane() async throws(StreamFault) -> any ByteStream { laneStream }
        }

        let stopwatch = Stopwatch()
        let rawTransport = TimedTransport(
            timed: PairTransport(control: RawStream(), laneStream: RawStream()),
            stopwatch: stopwatch)
        #expect(!(rawTransport.control is any FramedByteStream))

        let framedTransport = TimedTransport(
            timed: PairTransport(control: FramedStream(), laneStream: FramedStream()),
            stopwatch: stopwatch)
        #expect(framedTransport.control is any FramedByteStream)
    }

    @Test func audioPlaybackStateSettingsSyncOverridesBackgroundSilenceCleanly() {
        var state = AudioPlaybackState.muted

        // Enable in foreground -> background -> disable in Settings while backgrounded:
        // returning to foreground must stay .muted and never revive audio!
        state.applyPreference(enabled: true, inBackground: false)
        #expect(state == .enabled)
        let silenced1 = state.silenceForBackground()
        #expect(silenced1)
        #expect(state == .backgroundSilenced)

        state.applyPreference(enabled: false, inBackground: true)
        #expect(state == .muted)
        let resumedWhileMuted = state.resumeForForeground()
        #expect(!resumedWhileMuted)
        #expect(state == .muted)

        // Even if foreground resume runs before Settings sync arrives, disabling audio
        // unconditionally overrides .enabled -> .muted.
        state.applyPreference(enabled: true, inBackground: false)
        let silenced2 = state.silenceForBackground()
        #expect(silenced2)
        let resumed2 = state.resumeForForeground()
        #expect(resumed2)
        #expect(state == .enabled)
        state.applyPreference(enabled: false, inBackground: false)
        #expect(state == .muted)

        // Enabling audio while backgrounded arms .backgroundSilenced and resumes on foreground.
        state.applyPreference(enabled: true, inBackground: true)
        #expect(state == .backgroundSilenced)
        let resumed3 = state.resumeForForeground()
        #expect(resumed3)
        #expect(state == .enabled)

        // Disabling audio while .unavailable unconditionally clears restoreOnReconnect to .muted.
        state = .unavailable(restoreOnReconnect: true)
        state.applyPreference(enabled: false, inBackground: false)
        #expect(state == .muted)
    }

    @MainActor
    @Test func screenControllerDeliverReturnsFalseWhenUnboundAndForwardsWhenBound() {
        let controller = SkiffScreenController()
        #expect(!controller.deliverText("hello", submit: true))
        #expect(!controller.deliverText("hello", submit: true, target: 42))
        #expect(!controller.deliverPNG(Data([0x89, 0x50, 0x4E, 0x47]), submit: false))
        #expect(!controller.deliverPNG(Data([0x89, 0x50, 0x4E, 0x47]), submit: false, target: 42))

        var recordedText: (String, Bool, UInt64?)?
        var recordedPNG: (Data, Bool, UInt64?)?
        controller.onDeliverText = { text, submit, target in
            recordedText = (text, submit, target)
            return true
        }
        controller.onDeliverPNG = { data, submit, target in
            recordedPNG = (data, submit, target)
            return true
        }

        let png = Data([0x89, 0x50, 0x4E, 0x47])
        #expect(controller.deliverText("ship it", submit: true))
        #expect(recordedText?.0 == "ship it" && recordedText?.1 == true && recordedText?.2 == nil)
        #expect(controller.deliverText("targeted", submit: false, target: 77))
        #expect(recordedText?.0 == "targeted" && recordedText?.1 == false && recordedText?.2 == 77)

        #expect(controller.deliverPNG(png, submit: false))
        #expect(recordedPNG?.0 == png && recordedPNG?.1 == false && recordedPNG?.2 == nil)
        #expect(controller.deliverPNG(png, submit: true, target: 88))
        #expect(recordedPNG?.0 == png && recordedPNG?.1 == true && recordedPNG?.2 == 88)
    }

    #if canImport(UIKit)
        @MainActor
        @Test func dimmedPictureUsesTheSameScreenAcrossResizeAndReconnect() throws {
            let controller = SkiffViewController()
            let host = try #require(controller.view)
            host.frame = CGRect(x: 0, y: 0, width: 734, height: 393)
            host.layoutIfNeeded()
            let screen = try #require(host.subviews.compactMap { $0 as? ScreenView }.first)
            #expect(screen.room.layoutFrame == host.bounds)
            let desk = try Desk(width: 1468, height: 786)
            screen.showing.receiveFrame(desk)
            screen.lay()
            screen.mark()
            let live = screen.pictureLayer.frame
            #expect(live == screen.bounds)

            screen.rest()
            screen.mark()
            #expect(screen.pictureLayer.frame == live)
            #expect(screen.pictureLayer.opacity == ScreenView.dimmedOpacity)

            host.frame.size.width = 441
            host.layoutIfNeeded()
            let dimmed = screen.pictureLayer.frame
            #expect(dimmed != live)
            screen.showing.receiveFrame(desk)
            screen.lay()
            screen.mark()
            #expect(screen.pictureLayer.frame == dimmed)
            #expect(screen.pictureLayer.opacity == 1)
        }
    #endif

    #if canImport(AppKit) && !canImport(UIKit)
        @MainActor
        @Test func macAppKitSkiffViewControllerLoadsFlippedScreenViewAndDeliverRequiresOpenSession() {
            let vc = SkiffViewController()
            let view = vc.view
            #expect(view.isFlipped)
            #expect(view.wantsLayer)
            #expect(!vc.deliverText("hello", submit: true))
            #expect(!vc.deliverText("hello", submit: true, target: 42))
            #expect(!vc.deliverPNG(Data([0x89, 0x50, 0x4E, 0x47]), submit: false))
            #expect(!vc.deliverPNG(Data([0x89, 0x50, 0x4E, 0x47]), submit: false, target: 42))
            vc.detach(clearPicture: true)
            vc.close()
        }
    #endif
}
