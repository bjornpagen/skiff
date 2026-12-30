import Skiff
import Testing

@testable import SkiffSockets

private struct Fake: Identifiable, Equatable, Sendable {
    let id: Int
}

private struct World {
    var served: Set<Mount> = []
    var listening: Set<Mount> = []
    var readable = true
    var sessions = 0
    var hold = Connection<Fake>.asleep

    var listing: [String] {
        served.flatMap { mount in Service.allCases.map { "\(mount.name).\($0.rawValue)" } }
    }

    mutating func happen(_ event: Connection<Fake>.Event) -> [Connection<Fake>.Effect] {
        var done: [Connection<Fake>.Effect] = []
        var effect = hold.step(event)
        while effect != .nothing {
            done.append(effect)
            switch effect {
            case .nothing:
                break
            case .wait:
                // Caller drives `.retry` explicitly to assert exact backoff delays.
                return done
            case .look:
                effect = hold.step(readable ? .looked(Mounts(in: listing)) : .unread("unreadable"))
            case .connect(let mount):
                if listening.contains(mount) {
                    sessions += 1
                    effect = hold.step(.opened(mount, Fake(id: sessions)))
                } else {
                    effect = hold.step(.refused(mount, "refused"))
                }
            }
        }
        return done
    }
}

@Suite struct ConnectionTests {
    private static let mountA = Mount(name: "a")
    private static let mountB = Mount(name: "b")

    @Test func multipleMountsSticksWithNoticeAndMendsWhenReducedToOne() {
        var world = World(served: [Self.mountA, Self.mountB], listening: [Self.mountA, Self.mountB])
        #expect(world.happen(.front) == [.look])
        #expect(world.hold == .stuck(.multiple))
        #expect(world.hold.needsSignals)
        #expect(world.hold.prolongedTransientFault == nil)

        // Removing the second mount mends via bounded 250 ms backoff on the next folder signal.
        world.served = [Self.mountA]
        #expect(world.happen(.changed) == [.wait(milliseconds: 250)])
        #expect(world.hold == .waiting(delayMs: 250, attempt: 1, fault: nil))
        #expect(world.hold.needsSignals)
        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 1), .notYet(attempt: 1)))
    }

    @Test func displacedAndSchemaMismatchNeverAutoReconnect() {
        for terminalEnd in [End.displaced, End.mismatch] {
            var world = World(served: [Self.mountA], listening: [Self.mountA])
            _ = world.happen(.front)
            _ = world.happen(.live(1))
            #expect(world.hold == .on(Self.mountA, Fake(id: 1), .live))

            // Even though the session was live, displaced/mismatch must NOT auto-reconnect!
            #expect(world.happen(.ended(1, terminalEnd)).isEmpty)
            #expect(world.hold == .stuck(.broken(Self.mountA, terminalEnd)))
            #expect(!world.hold.needsSignals)
            #expect(world.hold.prolongedTransientFault == nil)

            // Neither folder/network signals nor returning to foreground auto-reconnects!
            #expect(world.happen(.changed).isEmpty)
            #expect(world.happen(.front).isEmpty)
            #expect(world.hold == .stuck(.broken(Self.mountA, terminalEnd)))

            // Explicit user retry (.asked) connects immediately without waiting for backoff.
            #expect(world.happen(.asked) == [.look, .connect(Self.mountA)])
            #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet))
        }
    }

    @Test func transientRefusalsAndPreFrameDropsAutoRetryWithBackoffAndSteadyNotice() {
        #expect(ReconnectBackoff.delayMs(forAttempt: 0) == 0)
        #expect(ReconnectBackoff.delayMs(forAttempt: 1) == 250)
        #expect(ReconnectBackoff.delayMs(forAttempt: 2) == 500)
        #expect(ReconnectBackoff.delayMs(forAttempt: 3) == 1_000)
        #expect(ReconnectBackoff.delayMs(forAttempt: 4) == 2_000)
        #expect(ReconnectBackoff.delayMs(forAttempt: 5) == 5_000)
        #expect(ReconnectBackoff.delayMs(forAttempt: 9) == 5_000)

        let silentFault = TransientFault.silent(Self.mountA, "refused")
        var world = World(served: [Self.mountA], listening: [])
        // First refusal immediately schedules 250 ms retry (attempt 1) instead of dead-ending!
        #expect(world.happen(.front) == [.look, .connect(Self.mountA), .wait(milliseconds: 250)])
        #expect(world.hold == .waiting(delayMs: 250, attempt: 1, fault: silentFault))
        #expect(world.hold.needsSignals)
        #expect(world.hold.prolongedTransientFault == nil)

        // Subsequent automatic retries escalate 500 -> 1000 -> 2000 -> 5000 -> 5000 ms!
        let nextDelays: [UInt64] = [500, 1_000, 2_000, 5_000, 5_000]
        for (offset, delay) in nextDelays.enumerated() {
            let attempt = offset + 2
            #expect(world.happen(.retry) == [.look, .connect(Self.mountA), .wait(milliseconds: delay)])
            #expect(world.hold == .waiting(delayMs: delay, attempt: attempt, fault: silentFault))
            #expect(
                world.hold.prolongedTransientFault == (attempt >= 3 ? silentFault : nil),
                "attempt \(attempt)")
        }

        // Network/mount signal cuts short a 5 s wait to a bounded 250 ms debounce while preserving notice.
        #expect(world.happen(.changed) == [.wait(milliseconds: 250)])
        #expect(world.hold == .waiting(delayMs: 250, attempt: 1, fault: silentFault))

        // Socket comes up -> connecting keeps fault through .notYet until first frame arrives!
        world.listening = [Self.mountA]
        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 1), .notYet(attempt: 1, fault: silentFault)))

        // Dropping BEFORE showing a picture auto-retries at attempt 2 (500 ms), then attempt 3 (1 s)
        // where prolongedTransientFault surfaces steadily without flickering across retries!
        let laneDrop = End.laneEnded("the connection closed")
        let dropFault = TransientFault.dropped(Self.mountA, laneDrop)
        #expect(world.happen(.ended(1, laneDrop)) == [.wait(milliseconds: 500)])
        #expect(world.hold == .waiting(delayMs: 500, attempt: 2, fault: dropFault))
        #expect(world.hold.prolongedTransientFault == nil)

        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet(attempt: 2, fault: dropFault)))
        #expect(world.happen(.ended(2, laneDrop)) == [.wait(milliseconds: 1_000)])
        #expect(world.hold == .waiting(delayMs: 1_000, attempt: 3, fault: dropFault))
        #expect(world.hold.prolongedTransientFault == dropFault)

        // Retry #3 stays non-flickering during .on(.notYet) until first frame (.live) clears it!
        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 3), .notYet(attempt: 3, fault: dropFault)))
        #expect(world.hold.prolongedTransientFault == dropFault)
        #expect(world.happen(.live(3)).isEmpty)
        #expect(world.hold == .on(Self.mountA, Fake(id: 3), .live))
        #expect(world.hold.prolongedTransientFault == nil)

        // Next transient drop after live starts fresh at 250 ms (attempt 1)!
        let eof = End.controlEnded("eof")
        #expect(world.happen(.ended(3, eof)) == [.wait(milliseconds: 250)])
        #expect(world.hold == .waiting(delayMs: 250, attempt: 1, fault: .dropped(Self.mountA, eof)))

        // Manual retry (.asked) during a stalled .on(.notYet) tears down and reconnects immediately!
        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.happen(.asked) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 5), .notYet))
    }

    @Test func backgroundFromAnyStateTransitionsToAsleepAndSuppressesBackgroundReconnects() {
        // 1. From .reaching (before .looked completes).
        var reaching = Connection<Fake>.asleep
        #expect(reaching.step(.front) == .look)
        #expect(reaching == .reaching)
        #expect(!reaching.needsSignals)
        #expect(reaching.step(.background) == .nothing)
        #expect(reaching == .asleep)

        // 2. From .waiting (during backoff timer).
        var waitingWorld = World(served: [Self.mountA], listening: [Self.mountA])
        _ = waitingWorld.happen(.front)
        _ = waitingWorld.happen(.live(1))
        #expect(waitingWorld.happen(.ended(1, .controlEnded("eof"))) == [.wait(milliseconds: 250)])
        #expect(waitingWorld.happen(.enteredBackground).isEmpty)
        #expect(waitingWorld.hold == .asleep)
        #expect(waitingWorld.happen(.retry).isEmpty)

        // 3. From .on (.notYet and .live).
        for becomeLive in [false, true] {
            var world = World(served: [Self.mountA], listening: [Self.mountA])
            _ = world.happen(.front)
            if becomeLive { _ = world.happen(.live(1)) }
            #expect(world.happen(.background).isEmpty)
            #expect(world.hold == .asleep)

            // No event while .asleep may reconnect until .front arrives.
            #expect(world.happen(.changed).isEmpty)
            #expect(world.happen(.retry).isEmpty)
            #expect(world.happen(.ended(1, .controlEnded("eof"))).isEmpty)
            #expect(world.happen(.live(1)).isEmpty)
            #expect(world.happen(.asked).isEmpty)
            #expect(world.happen(.background).isEmpty)
            #expect(world.hold == .asleep)

            // Returning to foreground reconnects cleanly.
            #expect(world.happen(.front) == [.look, .connect(Self.mountA)])
            #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet))
        }

        // 4. From .stuck (both transient and broken).
        var stuckWorld = World(served: [], listening: [])
        _ = stuckWorld.happen(.front)
        #expect(stuckWorld.hold == .stuck(.nothing))
        #expect(stuckWorld.hold.needsSignals)
        #expect(stuckWorld.happen(.background).isEmpty)
        #expect(stuckWorld.hold == .asleep)
        #expect(!stuckWorld.hold.needsSignals)
        stuckWorld.served = [Self.mountA]
        stuckWorld.listening = [Self.mountA]
        #expect(stuckWorld.happen(.changed).isEmpty)
        #expect(stuckWorld.hold == .asleep)
    }

    @Test func backgroundGraceWindowResumesInstantlyNeverReconnectsInBackgroundAndScopesSignals() {
        var world = World(served: [Self.mountA], listening: [Self.mountA])
        #expect(!world.hold.needsSignals)
        _ = world.happen(.front)
        _ = world.happen(.live(1))
        #expect(world.hold == .on(Self.mountA, Fake(id: 1), .live))
        #expect(!world.hold.needsSignals)
        #expect(world.hold.heldSession == Fake(id: 1))

        // Brief switch to Safari -> .resting keeps session alive with zero signals!
        #expect(world.happen(.enteredBackground).isEmpty)
        guard case .resting(let mount, let session, .live, _) = world.hold else {
            Issue.record("background entry did not keep the live viewer")
            return
        }
        #expect(mount == Self.mountA)
        #expect(session == Fake(id: 1))
        #expect(!world.hold.needsSignals)
        #expect(world.hold.heldSession == Fake(id: 1))

        // Returning within grace window resumes .on immediately with zero reconnect!
        #expect(world.happen(.front).isEmpty)
        #expect(world.hold == .on(Self.mountA, Fake(id: 1), .live))
        #expect(world.sessions == 1)

        // If remote drops while .resting, sleep immediately without background reconnect!
        #expect(world.happen(.enteredBackground).isEmpty)
        #expect(world.happen(.ended(1, .controlEnded("eof"))).isEmpty)
        #expect(world.hold == .asleep)
        #expect(world.hold.heldSession == nil)
        #expect(world.sessions == 1)

        // Returning after .asleep reconnects cleanly.
        #expect(world.happen(.front) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet))

        // Grace expiry / screen lock (.background) from .resting tears down to .asleep.
        #expect(world.happen(.enteredBackground).isEmpty)
        #expect(world.happen(.background).isEmpty)
        #expect(world.hold == .asleep)
        #expect(world.hold.heldSession == nil)
    }

    @Test func expiredGraceBelongsToOneBackgroundStayEvenWhenTheSessionIsReused() {
        var state = Connection<Fake>.on(Self.mountA, Fake(id: 1), .notYet)
        #expect(state.step(.enteredBackground) == .nothing)
        guard case .resting(_, _, _, let old) = state else {
            Issue.record("missing initial background stay")
            return
        }
        #expect(state.step(.live(1)) == .nothing)
        #expect(state.step(.front) == .nothing)
        #expect(state.step(.expired(old)) == .nothing)
        #expect(state == .on(Self.mountA, Fake(id: 1), .live))

        #expect(state.step(.enteredBackground) == .nothing)
        guard case .resting(_, _, _, let current) = state else {
            Issue.record("missing second background stay")
            return
        }
        #expect(current !== old)
        #expect(state.step(.expired(old)) == .nothing)
        #expect(state == .resting(Self.mountA, Fake(id: 1), .live, current))
        #expect(state.step(.expired(current)) == .nothing)
        #expect(state == .asleep)
        #expect(state.step(.front) == .look)
        #expect(state.step(.expired(current)) == .nothing)
        #expect(state == .reaching)
    }
}

@Test func foregroundRecoversOnlyAMissingOrStaleMount() {
    typealias State = Connection<Fake>
    let mount = Mount(name: "1")
    var state = State.on(mount, Fake(id: 1), .live)
    #expect(state.step(.enteredBackground) == .nothing)
    #expect(!state.needsMount)
    #expect(state.step(.background) == .nothing)
    #expect(!state.needsMount)
    #expect(state.step(.front) == .look)
    #expect(state.step(.looked(.none)) == .nothing)
    #expect(state.needsMount)
    #expect(state.step(.asked) == .look)
    #expect(state.step(.looked(.one(mount))) == .connect(mount))
    #expect(state.step(.refused(mount, "stale")) == .wait(milliseconds: 250))
    #expect(state.needsMount)
    #expect(state.step(.retry) == .look)
    #expect(state.step(.looked(.one(mount))) == .connect(mount))
    #expect(state.step(.opened(mount, Fake(id: 2))) == .nothing)
    #expect(state.step(.live(2)) == .nothing)
    #expect(!state.needsMount)
    #expect(!State.stuck(.multiple).needsMount)
    #expect(!State.stuck(.broken(mount, .displaced)).needsMount)
    #expect(!State.stuck(.broken(mount, .mismatch)).needsMount)
}
