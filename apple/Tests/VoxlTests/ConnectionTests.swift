// The hold on a desktop, step by step, against a folder of the test's own making: what it
// serves, which of its mounts listen, and whether it can be read, changed between steps as
// the world changes them. Its host does what each step says at once, as the app does, and
// nothing counts time.
import Testing
import Voxl

@testable import VoxlSockets

/// A session, as the hold knows one: by its name alone.
private struct Fake: Identifiable, Equatable, Sendable {
    let id: Int
}

/// The folder and what listens in it, and the host that does what the hold says.
private struct World {
    var served: Set<Mount> = []
    var listening: Set<Mount> = []
    var readable = true
    var sessions = 0
    var hold = Connection<Fake>.asleep

    /// The folder's files: each mount's session sockets.
    var listing: [String] {
        served.flatMap { mount in Service.session.map { "\(mount.name).\($0.rawValue)" } }
    }

    /// Steps the hold with `event`, and does what each step says until one says nothing:
    /// what it did.
    mutating func happen(_ event: Connection<Fake>.Event) -> [Connection<Fake>.Effect] {
        var done: [Connection<Fake>.Effect] = []
        var effect = hold.step(event)
        while effect != .nothing {
            done.append(effect)
            switch effect {
            case .nothing: break
            case .look: effect = hold.step(readable ? .looked(Mounts(in: listing)) : .unread("unreadable"))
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

@Suite struct TheHoldOnADesktop {
    private static let mounts = ["a", "b", "c"].map { Mount(name: $0, services: Service.session) }
    private static let mends: [End] = [.controlEnded("eof"), .laneUnopened("no"), .laneEnded("eof"), .told("bye")]
    private static let breaks: [End] = [.capability, .screen(.decoder("none")), .screen(.secondHello)]

    /// Before the app comes to the front nothing is looked for, whatever happens; its
    /// coming is a look, and a connection to the one mount there.
    @Test func nothingIsLookedForUntilTheAppComesToTheFront() {
        var world = World(served: [Self.mounts[0]], listening: [Self.mounts[0]])
        let quiet: [Connection<Fake>.Event] = [
            .changed, .asked, .chose(Self.mounts[0]), .looked(.none), .unread("x"), .live(1),
            .ended(1, .told("x")), .refused(Self.mounts[0], "x"), .opened(Self.mounts[0], Fake(id: 9)),
        ]
        for event in quiet { #expect(world.happen(event).isEmpty) }
        #expect(world.hold == .asleep)
        #expect(world.happen(.front) == [.look, .connect(Self.mounts[0])])
        #expect(world.hold == .on(Self.mounts[0], Fake(id: 1), .notYet))
    }

    /// Over generated runs of the world changing, signals, choices, pictures and ends:
    /// - each step does at most a look and a connection, and then waits for what happens;
    /// - a session that is on stays on through anything but its own end;
    /// - a session that had shown a picture and ends for what another may mend is followed
    ///   at once, with no signal, by a session with the same mount wherever the folder
    ///   still serves it and it listens;
    /// - the hold is stuck exactly where trying again could not succeed by itself, and on
    ///   what it met: no mount, a mount not listening, a session that ended before its
    ///   picture, a folder unread, or an end another session would meet again;
    /// - one stuck on what a signal may mend connects on the first signal after the world
    ///   mends it; one stuck on what it may not waits for whoever holds the device.
    @Test func reconnectingIsOnePathAndANoticeIsForWhatItCannotMend() {
        var rng = Xorshift(0xA409_3822_299F_31D0)
        var seen: [String: Int] = [:]
        for _ in 0..<500 {
            var world = World()
            for mount in Self.mounts where rng.below(2) == 0 {
                world.served.insert(mount)
                if rng.below(4) != 0 { world.listening.insert(mount) }
            }
            _ = world.happen(.front)
            if case .choosing(let mounts) = world.hold {
                #expect(mounts == world.served && mounts.count > 1)
                seen["choosing", default: 0] += 1
            }
            for _ in 0..<rng.range(1, 50) {
                let before = world.hold
                let event: Connection<Fake>.Event
                switch rng.below(12) {
                case 0:
                    // The world changes, and says so.
                    let mount = rng.pick(Self.mounts)
                    switch rng.below(4) {
                    case 0:
                        if world.served.remove(mount) == nil { world.served.insert(mount) }
                    case 1:
                        if world.listening.remove(mount) == nil { world.listening.insert(mount) }
                    case 2: world.readable = rng.below(5) != 0
                    default:
                        // It is mended: one mount, listening, in a folder that reads.
                        (world.served, world.listening, world.readable) = ([mount], [mount], true)
                    }
                    event = .changed
                case 1: event = .front
                case 2: event = .asked
                case 3:
                    if case .choosing(let mounts) = world.hold, let one = mounts.min(by: { $0.name < $1.name }) {
                        event = .chose(one)
                    } else {
                        event = .chose(rng.pick(Self.mounts))
                    }
                case 4, 5:
                    if case .on(_, let session, _) = world.hold, rng.below(4) != 0 {
                        event = .live(session.id)
                    } else {
                        event = .live(rng.range(0, world.sessions + 2))
                    }
                default:
                    let end = rng.below(3) == 0 ? rng.pick(Self.breaks) : rng.pick(Self.mends)
                    if case .on(_, let session, _) = world.hold, rng.below(3) != 0 {
                        event = .ended(session.id, end)
                    } else {
                        event = .ended(rng.range(0, world.sessions + 2), end)
                    }
                }
                let done = world.happen(event)
                #expect(done.count <= 2, "\(done)")

                // What happened to a session that was on.
                if case .on(let mount, let session, let shown) = before {
                    switch event {
                    case .ended(let id, let end) where id == session.id:
                        switch (Connection<Fake>.mends(end), shown) {
                        case (true, .live):
                            #expect(done.first == .look)
                            if world.readable, world.served.contains(mount), world.listening.contains(mount) {
                                guard case .on(let again, let next, .notYet) = world.hold else {
                                    Issue.record("\(world.hold): not reconnected")
                                    continue
                                }
                                #expect(again == mount && next.id != session.id)
                                seen["reconnected at once", default: 0] += 1
                            }
                        case (true, .notYet):
                            #expect(world.hold == .stuck(.dropped(mount, end)))
                            seen["dropped before its picture", default: 0] += 1
                        case (false, _):
                            #expect(world.hold == .stuck(.broken(mount, end)))
                            seen["broken", default: 0] += 1
                        }
                    case .live(let id) where id == session.id:
                        #expect(world.hold == .on(mount, session, .live))
                    default:
                        #expect(done.isEmpty)
                        #expect(world.hold == before, "\(event) changed a session that is on")
                        seen["on through \(String(describing: event).prefix(5))", default: 0] += 1
                    }
                }

                // A hold this step made stuck, or made choose, on what it met.
                switch world.hold == before ? Connection<Fake>.asleep : world.hold {
                case .stuck(.nothing):
                    #expect(world.readable && world.served.isEmpty)
                case .stuck(.silent(let mount, _)):
                    #expect(!world.listening.contains(mount))
                    seen["silent", default: 0] += 1
                case .stuck(.unreadable):
                    #expect(!world.readable)
                    seen["unreadable", default: 0] += 1
                case .choosing(let mounts):
                    #expect(mounts == world.served && mounts.count > 1)
                    seen["choosing", default: 0] += 1
                case .stuck(.dropped), .stuck(.broken), .asleep, .reaching, .on: break
                }
                #expect(world.hold != .asleep)
                if case .reaching = world.hold { Issue.record("a try left under way") }

                // A signal after the world is mended.
                if case .stuck(let stuck) = world.hold, rng.below(3) == 0 {
                    let mount = stuck.mount ?? rng.pick(Self.mounts)
                    (world.served, world.listening, world.readable) = ([mount], [mount], true)
                    _ = world.happen(.changed)
                    switch stuck {
                    case .nothing, .silent, .dropped:
                        #expect(world.hold == .on(mount, Fake(id: world.sessions), .notYet))
                        seen["mended by a signal", default: 0] += 1
                    case .unreadable, .broken:
                        #expect(world.hold == .stuck(stuck))
                        _ = world.happen(.asked)
                        #expect(world.hold == .on(mount, Fake(id: world.sessions), .notYet))
                        seen["mended by asking", default: 0] += 1
                    }
                }
            }
        }
        let needed = [
            "reconnected at once", "dropped before its picture", "broken", "silent", "unreadable",
            "choosing", "mended by a signal", "mended by asking", "on through front", "on through chang",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 20 }, "\(seen)")
    }

    /// The app coming back to the front is a try wherever the hold is stuck, on anything:
    /// over generated holds stuck on each cause and a world changed while the app was
    /// away, the front looks at the folder again at once, and where the folder serves the
    /// mount it was stuck on, connects to that mount (among several too), and is on with
    /// it if it listens; stuck on a mount that does not answer, it is stuck so again, on
    /// what this try met. So a desktop that went silent while the app was away is dialled
    /// again as the app comes back, and no state but asleep waits for anything else.
    @Test func comingToTheFrontDialsAgainWhateverItWasStuckOn() {
        var rng = Xorshift(0x5DEE_CE66_D1CE_4E5B)
        var seen: [String: Int] = [:]
        for _ in 0..<2000 {
            var world = World()
            for mount in Self.mounts where rng.below(2) == 0 {
                world.served.insert(mount)
                if rng.below(2) == 0 { world.listening.insert(mount) }
            }
            world.readable = rng.below(6) != 0
            _ = world.happen(.front)
            if case .choosing(let mounts) = world.hold { _ = world.happen(.chose(rng.pick(Array(mounts)))) }
            if case .on(_, let session, _) = world.hold {
                if rng.below(2) == 0 { _ = world.happen(.live(session.id)) }
                // It drops while the app is away, and the try that follows it may not answer.
                if rng.below(2) == 0 { world.listening = [] }
                _ = world.happen(.ended(session.id, rng.pick(Self.mends + Self.breaks)))
            }
            guard case .stuck(let stuck) = world.hold else { continue }

            // The world as the app finds it on its return.
            for mount in Self.mounts where rng.below(3) == 0 {
                if world.served.remove(mount) == nil { world.served.insert(mount) }
            }
            for mount in Self.mounts where rng.below(2) == 0 {
                if world.listening.remove(mount) == nil { world.listening.insert(mount) }
            }
            world.readable = rng.below(6) != 0

            let done = world.happen(.front)
            #expect(done.first == .look, "\(stuck): \(done)")
            guard world.readable, let mount = stuck.mount, world.served.contains(mount) else { continue }
            #expect(done == [.look, .connect(mount)], "\(stuck): \(done)")
            let kind = String(describing: stuck).prefix(while: { $0 != "(" })
            if world.listening.contains(mount) {
                #expect(world.hold == .on(mount, Fake(id: world.sessions), .notYet))
                seen["\(kind) dialled again", default: 0] += 1
            } else {
                guard case .stuck(.silent(mount, _)) = world.hold else {
                    Issue.record("\(stuck): \(world.hold) after a try at a mount that does not answer")
                    continue
                }
                seen["\(kind) silent again", default: 0] += 1
            }
        }
        let needed = [
            "silent dialled again", "silent silent again", "dropped dialled again", "broken dialled again",
        ]
        #expect(needed.allSatisfy { seen[$0, default: 0] > 20 }, "\(seen)")
    }

    /// Among several mounts, the one the last session was with is connected to again; with
    /// none, one is to be chosen, and the one chosen is connected to.
    @Test func amongSeveralTheLastSessionsMountIsConnectedToAgain() {
        let (a, b) = (Self.mounts[0], Self.mounts[1])
        var world = World(served: [a, b], listening: [a, b])
        #expect(world.happen(.front) == [.look])
        #expect(world.hold == .choosing([a, b]))
        #expect(world.happen(.chose(b)) == [.connect(b)])
        _ = world.happen(.live(1))
        #expect(world.happen(.ended(1, .controlEnded("eof"))) == [.look, .connect(b)])
        #expect(world.hold == .on(b, Fake(id: 2), .notYet))
    }
}
