// The recording the device's decoder is tried on: the package's fixture av1.jsonl, six AV1
// streams the daemon's encoder coded, from 64 x 64 to 3840 x 2160, each a keyframe and a
// delta after it. Each is played as a session of its own, so one stream the decoder
// refuses says nothing of the others.
import Foundation
import Voxl

/// One recorded stream: a line of the fixture.
struct Recording: Decodable, Sendable {
    let width: Int
    let height: Int
    /// The stream's codec, as its session's hello names it.
    let codec: String
    /// Its keyframe and the delta after it, in hex: an AV1 temporal unit each.
    let key: String
    let delta: String

    /// Why the app has no recording to play.
    struct Unreadable: Error, CustomStringConvertible {
        let description: String
    }

    /// The recordings the app was built with.
    static func bundled() throws(Unreadable) -> [Recording] {
        guard let file = Bundle.main.url(forResource: "av1", withExtension: "jsonl") else {
            throw Unreadable(description: "the app was built without its recording, av1.jsonl")
        }
        do {
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n")
            return try lines.map { try JSONDecoder().decode(Recording.self, from: Data($0.utf8)) }
        } catch {
            throw Unreadable(description: "the recording, av1.jsonl, cannot be read: \(error)")
        }
    }

    /// The stream's two updates, as a lane carries them. Hex that is none, or a picture
    /// of no bytes, is a recording that cannot be read.
    func updates() throws(Unreadable) -> [VideoUpdate] {
        var updates: [VideoUpdate] = []
        for (coding, hex, version) in [(Coding.key, key, 1), (.delta, delta, 2)] {
            let digits = Array(hex.utf8)
            guard digits.count.isMultiple(of: 2) else {
                throw Unreadable(description: "the recording's \(width) x \(height) is not hex")
            }
            var picture: [UInt8] = []
            for at in stride(from: 0, to: digits.count - 1, by: 2) {
                guard let byte = UInt8(String(decoding: digits[at...at + 1], as: UTF8.self), radix: 16)
                else { throw Unreadable(description: "the recording's \(width) x \(height) is not hex") }
                picture.append(byte)
            }
            do {
                updates.append(
                    try VideoUpdate(
                        coding: coding, version: Version(UInt32(version)),
                        pipe: PipeTime(tenthsOfAMillisecond: 0), picture: picture))
            } catch {
                throw Unreadable(description: "the recording's \(width) x \(height) has no picture")
            }
        }
        return updates
    }
}

/// The far end of a session that plays one recorded stream: the session's opening, the
/// stream's two updates on the lane, and, once the viewer took the last, the word that the
/// recording ended.
actor RecordingPlayer {
    static let ended = "the recording ended"

    private let control = Played()
    private let frames: [Frame]
    /// What the viewer has said on the control stream, cut into its messages.
    private var said = Framer()

    init(_ recording: Recording, updates: [VideoUpdate]) async {
        frames = updates.enumerated().map {
            Frame(sequence: FrameSequence(UInt32($0.offset)), message: .video($0.element))
        }
        await control.feed(Daemon.capability().framed)
        await control.feed(Daemon.hello(codec: recording.codec, scale: 1).framed)
    }

    nonisolated var transport: ReplayTransport {
        ReplayTransport(control: ReplayedStream(played: control) { await self.hear($0) }) {
            let lane = Played()
            return ReplayedStream(played: lane) { _ in await self.attached(lane) }
        }
    }

    /// The viewer wrote a lane's first bytes: the lane is confirmed, and carries the
    /// stream, from its keyframe.
    private func attached(_ lane: Played) async {
        await control.feed(Down.attached.framed)
        for frame in frames { await lane.feed(frame.framed) }
    }

    /// The viewer said something: once it took the last update, the recording has ended.
    private func hear(_ bytes: [UInt8]) async {
        said.push(bytes)
        while let message = try? said.next() {
            guard case .took(let sequence)? = try? Up(decoding: message),
                sequence == frames.last?.sequence
            else { continue }
            await control.feed(Daemon.close(why: RecordingPlayer.ended).framed)
        }
    }
}
