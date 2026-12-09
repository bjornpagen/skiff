import Testing
import Voxl

@testable import VoxlSockets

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
            case .nothing: break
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

        // Removing the second mount mends automatically on the next folder signal.
        world.served = [Self.mountA]
        #expect(world.happen(.changed) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 1), .notYet))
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

            // Neither folder/network signals nor returning to foreground auto-reconnects!
            #expect(world.happen(.changed).isEmpty)
            #expect(world.happen(.front).isEmpty)
            #expect(world.hold == .stuck(.broken(Self.mountA, terminalEnd)))

            // Explicit user retry (.asked) connects again.
            #expect(world.happen(.asked) == [.look, .connect(Self.mountA)])
            #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet))
        }
    }

    @Test func transientDropAfterLiveReconnectsImmediately() {
        var world = World(served: [Self.mountA], listening: [Self.mountA])
        _ = world.happen(.front)
        _ = world.happen(.live(1))
        #expect(world.happen(.ended(1, .controlEnded("eof"))) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet))

        // Dropping before showing a picture sticks in .dropped until next signal.
        #expect(world.happen(.ended(2, .laneEnded("reset"))).isEmpty)
        #expect(world.hold == .stuck(.dropped(Self.mountA, .laneEnded("reset"))))
        #expect(world.happen(.changed) == [.look, .connect(Self.mountA)])
        #expect(world.hold == .on(Self.mountA, Fake(id: 3), .notYet))
    }

    @Test func backgroundFromAnyStateTransitionsToAsleepAndSuppressesBackgroundReconnects() {
        // 1. From .reaching (before .looked completes).
        var reaching = Connection<Fake>.asleep
        #expect(reaching.step(.front) == .look)
        #expect(reaching == .reaching)
        #expect(reaching.step(.background) == .nothing)
        #expect(reaching == .asleep)

        // 2. From .on (.notYet and .live).
        for becomeLive in [false, true] {
            var world = World(served: [Self.mountA], listening: [Self.mountA])
            _ = world.happen(.front)
            if becomeLive { _ = world.happen(.live(1)) }
            #expect(world.happen(.background).isEmpty)
            #expect(world.hold == .asleep)

            // No event while .asleep may reconnect until .front arrives.
            #expect(world.happen(.changed).isEmpty)
            #expect(world.happen(.ended(1, .controlEnded("eof"))).isEmpty)
            #expect(world.happen(.live(1)).isEmpty)
            #expect(world.happen(.asked).isEmpty)
            #expect(world.happen(.background).isEmpty)
            #expect(world.hold == .asleep)

            // Returning to foreground reconnects cleanly.
            #expect(world.happen(.front) == [.look, .connect(Self.mountA)])
            #expect(world.hold == .on(Self.mountA, Fake(id: 2), .notYet))
        }

        // 3. From .stuck (both transient and broken).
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
