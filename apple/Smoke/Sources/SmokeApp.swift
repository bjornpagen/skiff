import Skiff
import SkiffVideoToolbox
import SkiffView
import SkiffWire
import SwiftUI

@main
struct SmokeApp: App {
    var body: some Scene {
        WindowGroup {
            Root()
        }
    }
}

private enum Doing {
    case choosing
    case decoding
    case standingIn

    init(arguments: [String]) {
        if arguments.contains("decoder") {
            self = .decoding
        } else if arguments.contains("stand-in") {
            self = .standingIn
        } else {
            self = .choosing
        }
    }
}

private struct Root: View {
    @State private var doing = Doing(arguments: ProcessInfo.processInfo.arguments)

    var body: some View {
        switch doing {
        case .choosing:
            VStack(alignment: .leading, spacing: 24) {
                Text("skiff smoke").font(.largeTitle.bold())
                choice(
                    "Decode the recording",
                    "Plays six recorded AV1 streams from av1.binpb through this device's VideoToolbox decoder.",
                    .decoding)
                choice(
                    "Stand-in desktop",
                    "Runs an in-process SkiffWire stand-in session with live drawing for simulator testing.",
                    .standingIn)
            }
            .padding(40)
            .frame(maxWidth: 640)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(ground.ignoresSafeArea())
        case .decoding:
            DecodingScreen { doing = .choosing }
        case .standingIn:
            StandInScreen { doing = .choosing }
        }
    }

    private func choice(_ name: String, _ what: String, _ does: Doing) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button(name) { doing = does }.buttonStyle(.glass)
            Text(what).foregroundStyle(.secondary)
        }
    }
}

private let ground = Color(
    uiColor: UIColor { $0.userInterfaceStyle == .dark ? .black : .systemBackground })

private struct Words: View {
    let lines: [String]
    var also: [(name: String, does: () -> Void)] = []
    let back: () -> Void

    var body: some View {
        GlassEffectContainer {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(lines.indices, id: \.self) { Text(lines[$0]) }
                }
                .font(.system(.footnote, design: .monospaced))
                .padding(16)
                .glassEffect(.regular, in: .rect(cornerRadius: 26))
                HStack(spacing: 12) {
                    Button("Back", action: back).buttonStyle(.glass)
                    ForEach(also.indices, id: \.self) {
                        Button(also[$0].name, action: also[$0].does).buttonStyle(.glass)
                    }
                }
            }
        }
        .padding(12)
    }
}

// MARK: Decode av1.binpb

private enum Outcome {
    case waiting
    case playing(shown: Int)
    case ended(shown: Int, End)
}

@MainActor @Observable
private final class Decoding {
    private(set) var streams: [(recording: Recording, outcome: Outcome)] = []

    enum Playing {
        case reading
        case nothing(String)
        case stream(Int, ReplayTransport)
        case done
    }

    private(set) var playing = Playing.reading

    func begin() async {
        do throws(Recording.Unreadable) {
            streams = try Recording.bundled().map { ($0, .waiting) }
            try await play(0)
        } catch {
            playing = .nothing(error.description)
        }
    }

    private func play(_ at: Int) async throws(Recording.Unreadable) {
        guard streams.indices.contains(at) else {
            playing = .done
            return
        }
        let recording = streams[at].recording
        let player = await RecordingPlayer(recording, frames: try recording.frames())
        streams[at].outcome = .playing(shown: 0)
        playing = .stream(at, player.transport)
    }

    func shown(_ at: Int) {
        if case .playing(let shown) = streams[at].outcome {
            streams[at].outcome = .playing(shown: shown + 1)
        }
    }

    func ended(_ at: Int, _ end: End) async {
        if case .playing(let shown) = streams[at].outcome {
            streams[at].outcome = .ended(shown: shown, end)
        }
        do throws(Recording.Unreadable) { try await play(at + 1) } catch {
            playing = .nothing(error.description)
        }
    }

    var words: [String] {
        var lines: [String] = []
        switch playing {
        case .reading: return ["Reading av1.binpb."]
        case .nothing(let why): return ["Nothing was played: \(why)."]
        case .stream: lines.append("Playing av1.binpb through VideoToolbox AV1 decoder.")
        case .done:
            let whole = streams.filter {
                if case .ended(shown: 2, .controlEnded) = $0.outcome { true } else { false }
            }
            lines.append("\(whole.count) of \(streams.count) streams decoded and shown.")
        }
        for (recording, outcome) in streams {
            let name = "\(recording.width) x \(recording.height) (\(recording.codec))"
            switch outcome {
            case .waiting: lines.append("\(name): waiting")
            case .playing(let shown): lines.append("\(name): playing, \(shown) of 2 shown")
            case .ended(shown: 2, .controlEnded): lines.append("\(name): both pictures decoded")
            case .ended(let shown, let end): lines.append("\(name): \(shown)/2 shown (\(end))")
            }
        }
        return lines
    }
}

private struct DecodingScreen: View {
    let back: () -> Void
    @State private var decoding = Decoding()

    private var activeSession: SessionAttachment? {
        guard case .stream(let at, let transport) = decoding.playing else { return nil }
        let model = decoding
        return SessionAttachment(
            id: UInt64(at + 1),
            transport: transport,
            decoder: { show in
                VideoToolboxAV1Decoder { picture async throws(DecoderFault) in
                    try await show(picture)
                    await model.shown(at)
                }
            },
            onEnd: { end in Task { await model.ended(at, end) } })
    }

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            SkiffScreen(session: activeSession).ignoresSafeArea()
            Words(lines: decoding.words, back: back)
        }
        .task { await decoding.begin() }
    }
}

// MARK: Stand-in desktop

private struct StandInScreen: View {
    let back: () -> Void

    private enum Mode {
        case making
        case running(UInt64, ReplayTransport)
        case ended(UInt64, End)
    }

    @State private var mode = Mode.making

    private var activeSession: SessionAttachment? {
        guard case .running(let id, let transport) = mode else { return nil }
        let diagnostics: Diagnostics =
            ProcessInfo.processInfo.arguments.contains("timings") ? .timings : .off
        return SessionAttachment(
            id: id,
            transport: transport,
            diagnostics: diagnostics,
            decoder: { StandInDecoder(show: $0) },
            onEnd: { end in mode = .ended(id, end) })
    }

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            SkiffScreen(session: activeSession).ignoresSafeArea()
            switch mode {
            case .making, .running:
                Words(lines: words, back: back)
            case .ended(let id, _):
                Words(lines: words, also: [("Again", { begin(id + 1) })], back: back)
            }
        }
        .task { begin(1) }
    }

    private func begin(_ id: UInt64) {
        Task { mode = .running(id, await StandInDaemon().transport) }
    }

    private var words: [String] {
        switch mode {
        case .making: ["Making the stand-in desktop."]
        case .running:
            [
                "Stand-in desktop: SkiffWire protocol, pictures drawn in-process.",
                "Enter 'lose' to simulate decoderLost; 'end' to end the session.",
            ]
        case .ended(_, let end): ["The stand-in session ended: \(end)."]
        }
    }
}
