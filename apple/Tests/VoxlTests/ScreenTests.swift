import Foundation
import Synchronization
import Testing

#if canImport(CoreGraphics)
    import CoreGraphics
#endif

@testable import Voxl
@testable import VoxlWire

@Suite struct ScreenTests {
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

        // Sight visibility transitions.
        let hidden = Sight.hidden
        let shown1 = Sight(
            inWindow: true, inForeground: true, size: WindowSize(width: 1194, height: 834), scale: 2.0)
        let shown2 = Sight(
            inWindow: true, inForeground: true, size: WindowSize(width: 1000, height: 600), scale: 1.5)
        #expect(hidden.inputs(becoming: shown1) == [.display(wish1), .wantsVideo(true)])
        #expect(shown1.inputs(becoming: shown1).isEmpty)
        #expect(shown1.inputs(becoming: shown2) == [.display(wish2)])
        #expect(shown2.inputs(becoming: .hidden) == [.say(.leave), .wantsVideo(false)])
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

    @Test func onScreenKeyboardComposesSettlesAndDeletes() {
        var osk = OnScreenKeyboard()
        #expect(osk.deleteBackward() == .delete(before: 1, after: 0))
        osk.compose("hel")
        #expect(osk.composing == "hel")
        #expect(osk.deleteBackward() == nil)
        #expect(osk.composing == "he")
        #expect(osk.replace(1..<2, with: "i") == .commit("hi"))
        #expect(osk.composing.isEmpty)
        osk.compose("world")
        #expect(osk.settle() == .commit("world"))
        #expect(osk.insert("") == nil)
        osk.compose("dropped")
        osk.dismissed()
        #expect(osk.composing.isEmpty)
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

    @Test func displayCadenceBoostsOnlyOnIdleEdgeAndDropsToIdleAfterHoldDuration() {
        let now = Mutex<UInt64>(10_000_000_000)
        let gate = DisplayCadenceGate(nowNs: { now.withLock { $0 } })

        #expect(!gate.isBoosted)
        // First frame/input transitions .idle -> .boosted (returns true -> single @MainActor wake).
        #expect(gate.recordActivity())
        #expect(gate.isBoosted)

        // Sustained 120 fps frames while .boosted all return false (zero @MainActor hops).
        for _ in 0..<120 {
            now.withLock { $0 += 8_333_333 }
            #expect(!gate.recordActivity())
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

        // Next frame wakes immediately on .idle -> .boosted edge.
        now.withLock { $0 += 50_000_000 }
        #expect(gate.recordActivity())
        #expect(gate.isBoosted)

        // Focus loss / hide suspends immediately to .idle.
        gate.suspend()
        #expect(!gate.isBoosted)
    }
}
