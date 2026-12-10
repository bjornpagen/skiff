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

        // Removing the second mount mends via bounded 250 ms backoff on the next folder signal.
        world.served = [Self.mountA]
        #expect(world.happen(.changed) == [.wait(milliseconds: 250)])
        #expect(world.hold == .waiting(delayMs: 250, attempt: 1))
        #expect(!world.hold.needsSignals)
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

            // Neither folder/network signals nor returning to foreground auto-reconnects!
            #expect(world.happen(.changed).isEmpty)
            #expect(world.happen(.front).isEmpty)
            #expect(world.hold == .stuck(.broken(Self.mountA, terminalEnd)))

            // Explicit user retry (.asked) connects immediately without waiting for backoff.
            #expect(world.happen(.asked) == [.look, .connect(Self.mountA)])
            #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet))
        }
    }

    @Test func exponentialBackoffEscalatesCapsAt5sAndResetsOnFirstShownFrame() {
        #expect(ReconnectBackoff.delayMs(forAttempt: 0) == 0)
        #expect(ReconnectBackoff.delayMs(forAttempt: 1) == 250)
        #expect(ReconnectBackoff.delayMs(forAttempt: 2) == 500)
        #expect(ReconnectBackoff.delayMs(forAttempt: 3) == 1_000)
        #expect(ReconnectBackoff.delayMs(forAttempt: 4) == 2_000)
        #expect(ReconnectBackoff.delayMs(forAttempt: 5) == 5_000)
        #expect(ReconnectBackoff.delayMs(forAttempt: 9) == 5_000)

        var world = World(served: [Self.mountA], listening: [])
        #expect(world.happen(.front) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .stuck(.silent(Self.mountA, "refused"), attempt: 0))

        // Repeated failures escalate 250 -> 500 -> 1000 -> 2000 -> 5000 -> 5000 ms!
        let expected: [UInt64] = [250, 500, 1_000, 2_000, 5_000, 5_000]
        for (idx, delay) in expected.enumerated() {
            #expect(world.happen(.changed) == [.wait(milliseconds: delay)])
            #expect(world.hold == .waiting(delayMs: delay, attempt: idx + 1))
            #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
            #expect(world.hold == .stuck(.silent(Self.mountA, "refused"), attempt: idx + 1))
        }

        // Socket comes up and delivers a first frame -> backoff resets completely!
        world.listening = [Self.mountA]
        #expect(world.happen(.changed) == [.wait(milliseconds: 5_000)])
        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 1), .notYet(attempt: 7)))
        #expect(world.happen(.live(1)).isEmpty)
        #expect(world.hold == .on(Self.mountA, Fake(id: 1), .live))

        // Next transient drop after live starts fresh at 250 ms (not 5 s)!
        #expect(world.happen(.ended(1, .controlEnded("eof"))) == [.wait(milliseconds: 250)])
        #expect(world.hold == .waiting(delayMs: 250, attempt: 1))
        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet(attempt: 1)))

        // Dropping before showing a picture sticks in .dropped and next signal uses 500 ms!
        #expect(world.happen(.ended(2, .laneEnded("reset"))).isEmpty)
        #expect(world.hold == .stuck(.dropped(Self.mountA, .laneEnded("reset")), attempt: 1))
        #expect(world.happen(.changed) == [.wait(milliseconds: 500)])
        #expect(world.happen(.retry) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 3), .notYet(attempt: 2)))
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
        #expect(world.hold == .resting(Self.mountA, Fake(id: 1), .live))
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
}
