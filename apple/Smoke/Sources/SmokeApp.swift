// The smoke app: the package's screen (`VoxlScreen`) with no network behind it, to see on a
// device what cannot be seen where the package is written. It does two things, and says in
// words what each came to:
//
//   Decode the recording   plays the package's recorded AV1 streams through the device's
//                          own decoder (`VideoToolboxAV1Decoder`) onto the screen.
//   Stand-in desktop       runs a session whose pictures are drawn, not decoded, and show
//                          what the desktop was told and what was typed, so the screen,
//                          the window's size and every input can be tried anywhere.
//
// Either can be begun as the app is launched, by its name as an argument (`decoder`,
// `stand-in`); with `timings` beside it the stand-in's screen times its inputs.
import SwiftUI
import Voxl
import VoxlVideoToolbox
import VoxlView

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

    /// What the app was launched to do.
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
                Text("voxl smoke").font(.largeTitle.bold())
                choice(
                    "Decode the recording",
                    "Plays six recorded AV1 streams, from 64 x 64 to 3840 x 2160, through this device's own decoder, and says what each came to.",
                    .decoding)
                choice(
                    "Stand-in desktop",
                    "Runs a session whose pictures are drawn, not decoded, and show what the desktop was told: the window's size, what is typed on the on-screen keyboard or a hardware one, the mouse and fingers can be tried. Needs no AV1 decoder.",
                    .standingIn)
            }
            .padding(40)
            .frame(maxWidth: 640)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(ground.ignoresSafeArea())
        case .decoding: DecodingScreen { doing = .choosing }
        case .standingIn: StandInScreen { doing = .choosing }
        }
    }

    private func choice(_ name: String, _ what: String, _ does: Doing) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button(name) { doing = does }.buttonStyle(.glass)
            Text(what).foregroundStyle(.secondary)
        }
    }
}

/// What the app draws behind its own screens: black in the dark, as a display that is
/// off where nothing is drawn, and the system's background in the light.
private let ground = Color(
    uiColor: UIColor { $0.userInterfaceStyle == .dark ? .black : .systemBackground })

/// Words over the screen, where they cover the least of it: a surface of the system's
/// glass, and the way back beside it.
private struct Words: View {
    let lines: [String]
    /// A second thing to do, beside the way back: its name and what it does.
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

// MARK: Decode the recording

/// What became of one recorded stream.
private enum Outcome {
    case waiting
    /// Its session runs, and has shown this many pictures.
    case playing(shown: Int)
    case ended(shown: Int, End)
}

@MainActor @Observable
private final class Decoding {
    private(set) var streams: [(recording: Recording, outcome: Outcome)] = []

    enum Playing {
        /// Nothing is played yet.
        case reading
        /// The app has no recording to play, and why.
        case nothing(String)
        /// The session of the stream at this place runs over this transport.
        case stream(Int, ReplayTransport)
        /// Every stream was played: the last one's screen, which shows its last picture.
        case done(Int, ReplayTransport)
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
            if case .stream(let last, let transport) = playing { playing = .done(last, transport) }
            return
        }
        let recording = streams[at].recording
        let player = await RecordingPlayer(recording, updates: try recording.updates())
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

    /// What the run has come to, in words.
    var words: [String] {
        var lines: [String] = []
        switch playing {
        case .reading: return ["Reading the recording."]
        case .nothing(let why): return ["Nothing was played: \(why)."]
        case .stream: lines.append("Playing the recording through this device's AV1 decoder.")
        case .done:
            let whole = streams.filter {
                if case .ended(shown: 2, .told(RecordingPlayer.ended)) = $0.outcome { true } else { false }
            }
            lines.append(
                whole.count == streams.count
                    ? "This device's AV1 decoder decoded every stream. The last picture is shown."
                    : "\(whole.count) of \(streams.count) streams were decoded and shown.")
        }
        for (recording, outcome) in streams {
            let name = "\(recording.width) x \(recording.height) (\(recording.codec))"
            switch outcome {
            case .waiting: lines.append("\(name): not played yet")
            case .playing(let shown): lines.append("\(name): playing, \(shown) of 2 pictures shown")
            case .ended(shown: 2, .told(RecordingPlayer.ended)):
                lines.append("\(name): both pictures decoded and shown")
            case .ended(let shown, let end):
                lines.append("\(name): \(shown) of 2 pictures shown. Ended: \(end)")
            }
        }
        return lines
    }
}

private struct DecodingScreen: View {
    let back: () -> Void
    @State private var decoding = Decoding()

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            Color.black.ignoresSafeArea()
            switch decoding.playing {
            case .reading, .nothing: EmptyView()
            case .stream(let at, let transport), .done(let at, let transport):
                VoxlScreen(
                    transport: transport,
                    decoder: { show in
                        VideoToolboxAV1Decoder { [decoding] picture async throws(DecoderFault) in
                            try await show(picture)
                            await decoding.shown(at)
                        }
                    },
                    onEnd: { end, _ in Task { await decoding.ended(at, end) } }
                )
                .id(at)
                .ignoresSafeArea()
            }
            Words(lines: decoding.words, back: back)
        }
        .task { await decoding.begin() }
    }
}

// MARK: Stand-in desktop

private struct StandInScreen: View {
    let back: () -> Void
    @Environment(\.displayScale) private var displayScale

    private enum Session {
        case making
        /// A session runs: the count of sessions made before it, which tells its screen
        /// from theirs, and the picture the one before it showed last.
        case running(Int, ReplayTransport, LastPicture)
        /// The session ended: its last picture stays, as a host keeps it.
        case ended(Int, End, LastPicture)
    }

    @State private var session = Session.making

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            Color.black.ignoresSafeArea()
            switch session {
            case .making: EmptyView()
            case .running(let made, let transport, let last):
                VoxlScreen(
                    transport: transport, last: last,
                    // Launched with the word `timings`, the screen times its inputs.
                    diagnostics: ProcessInfo.processInfo.arguments.contains("timings") ? .timings : .off,
                    decoder: { StandInDecoder(show: $0) },
                    onEnd: { end, last in session = .ended(made, end, last) }
                )
                .id(made)
                .ignoresSafeArea()
            case .ended(_, _, let last): VoxlStill(last).ignoresSafeArea()
            }
            switch session {
            case .making, .running: Words(lines: words, back: back)
            case .ended(let made, _, let last):
                Words(lines: words, also: [("Again", { begin(made + 1, showing: last) })], back: back)
            }
        }
        .task { begin(0, showing: .none) }
    }

    /// Another session with another stand-in desktop, its screen showing `last` until its
    /// own first picture comes. The stand-in desktop is asked for at the display's own
    /// scale, so its picture is drawn a pixel to a pixel.
    private func begin(_ made: Int, showing last: LastPicture) {
        Task { session = .running(made, await StandInDaemon(scale: displayScale).transport, last) }
    }

    private var words: [String] {
        switch session {
        case .making: ["Making the stand-in desktop."]
        case .running:
            [
                "Stand-in desktop: its pictures are drawn, not decoded.",
                "Enter the line lose and its decoder loses the stream; end, and the session ends.",
            ]
        case .ended(_, let end, _): ["The stand-in's session ended: \(end)."]
        }
    }
}
