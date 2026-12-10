import Foundation
import Skiff
import SkiffWire

/// In-memory byte stream backing Smoke's replay and stand-in transports.
actor Played {
    private enum State {
        case holding([Arrived])
        case read(CheckedContinuation<Arrived, Never>)
        case closed
    }

    private var state = State.holding([])

    func feed(_ data: Data) {
        switch state {
        case .holding(let fed):
            state = .holding(fed + [.data(data)])
        case .read(let reader):
            state = .holding([])
            reader.resume(returning: .data(data))
        case .closed:
            break
        }
    }

    func read() async -> Arrived {
        switch state {
        case .holding(let fed):
            guard let first = fed.first else {
                return await withCheckedContinuation { state = .read($0) }
            }
            state = .holding(Array(fed.dropFirst()))
            return first
        case .read:
            preconditionFailure("a stream is read once at a time")
        case .closed:
            return .ended("closed")
        }
    }

    func close() {
        if case .read(let reader) = state {
            reader.resume(returning: .ended("closed"))
        }
        state = .closed
    }
}

struct ReplayedStream: ByteStream {
    let played: Played
    let heard: @Sendable (Data) async -> Void

    func read() async -> Arrived {
        await played.read()
    }

    func write(_ data: Data) async throws(StreamFault) {
        await heard(data)
    }

    func close() async {
        await played.close()
    }
}

struct ReplayTransport: Transport {
    let control: any ByteStream
    let lane: @Sendable () async -> ReplayedStream

    func openLane() async throws(StreamFault) -> any ByteStream {
        await lane()
    }
}

enum Daemon {
    static func capability() -> Capability {
        do throws(ProtocolError) {
            return try Capability(bytes: [UInt8](repeating: 7, count: capabilityLength))
        } catch {
            preconditionFailure("32 bytes are a capability: \(error)")
        }
    }
}
