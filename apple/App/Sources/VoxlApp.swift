// Voxl: tap the icon, see the desktop.
//
// The app holds no key, no host and no network. Whatever mounts a desktop on this device
// serves it as Unix sockets in an app group's folder (`Mounts`), and the app is signed
// to open that folder: that is all it knows of where the desktop is, and the system is
// what lets it in. With one desktop mounted it opens into it; with several it lists them;
// with none it says so.
//
// Its hold on the desktop is one state (`Connection`): reconnecting is the session's own
// way, one path whatever ended it. A session that had shown a picture and dropped, in
// front or while the app was away, is connected again at once, the last picture held in
// memory and shown dimmed with the system's spinner until the new one comes. The app
// becoming active, the network's path changing and the folder's files changing are each a
// try where one may now succeed; nothing is tried on a clock. A notice is shown only where
// trying again cannot succeed by itself, with its cause and one thing to do.
//
// What the desktop opens (`voxl open`) opens in another app, never in this one: a web link
// in the system's handler of it, and a file in the Files app, fetched whole from the
// desktop's files and saved where the Files app shows it (`DesktopFile.receive`). The app
// holds no viewer: while a file is fetched its name is said in a line over the desktop,
// and if it cannot be handed on, why, for a moment. Nothing of it waits on the session: a
// fetch is a connection of its own, and goes on or fails by itself across a reconnect.
// Where the mount serves that service, a control in the picture's top corner browses the
// desktop's files, downloads them and uploads into them (`FilesBrowser`).
//
// A URL of the scheme `voxl` opens the app (Info.plist), and that is all it does: nothing
// of the URL is read, and coming to the front is what looks for the desktop.
//
// The picture is the whole display, black where it does not reach, and the app is the
// desktop: there is nothing to close. Whatever else it draws is the system's glass.
//
// Two things are hidden in the system's Settings, each off unless switched on: the
// timings, which draw how long keys, pointer buttons and scrolls take to be answered, and
// how long the decoder takes over an update (`Diagnostics`); and leaving the display's rate to the system, where the app otherwise
// asks for the display's highest while a desktop is shown (`Pace`).
//
// What has run: an earlier build, on a device, connected to a real mount. The hold as it
// is here has run in its tests alone (ConnectionTests), against a folder of the tests'
// making: not in the simulator, not on a device, not against a network that changes. The
// hand-off of an opened file has run in the simulator, against a stand-in mount: a page and
// a picture opened in the Files app, and a refusal and a refused connection were said. The
// first file it ever handed on opened the Files app without the file: the Files app had
// not yet seen the app's Documents. Every one after opened as it should.
import Network
import SwiftUI
import Voxl
import VoxlSockets
import VoxlView

@main
struct VoxlApp: App {
    private let build = Build(of: .main)

    var body: some Scene {
        WindowGroup {
            Group {
                switch build {
                case .has(let folder, let mounter): Desk(folder: folder, mounter: mounter)
                case .lacks(let what): Notice(title: "This build cannot find a desktop.", cause: what)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.black)
            .ignoresSafeArea()
            .statusBarHidden()
            .persistentSystemOverlays(.hidden)
            .preferredColorScheme(.dark)
        }
    }
}

/// What the build says of where the desktops are, read once (App.xcconfig, Info.plist).
private enum Build {
    /// The path of the app group's folder, and the URL that opens whatever mounts
    /// desktops in it, if the build names one.
    case has(folder: String, mounter: URL?)
    case lacks(String)

    init(of bundle: Bundle) {
        guard let group = bundle.object(forInfoDictionaryKey: "VoxlAppGroup") as? String,
            let mounter = bundle.object(forInfoDictionaryKey: "VoxlMounterURL") as? String
        else {
            self = .lacks("Its Info.plist is not the app's.")
            return
        }
        guard !group.isEmpty else {
            self = .lacks("It names no app group (VOXL_APP_GROUP).")
            return
        }
        guard
            let folder = FileManager.default.containerURL(
                forSecurityApplicationGroupIdentifier: group)
        else {
            self = .lacks("It is not signed for its app group's folder.")
            return
        }
        if mounter.isEmpty {
            self = .has(folder: folder.path, mounter: nil)
        } else if let url = URL(string: mounter) {
            self = .has(folder: folder.path, mounter: url)
        } else {
            self = .lacks("What it names to open is no URL (VOXL_MOUNTER_URL).")
        }
    }
}

private struct Desk: View {
    let folder: String
    let mounter: URL?
    @State private var connection = Connection<SocketTransport>.asleep
    /// The picture the last session showed, and the mount it is of: in memory, and
    /// nowhere else.
    @State private var kept = Kept.nothing
    /// The desktop's files, browsed over it, if they are.
    @State private var browsing: Browsing?
    /// The file the desktop opened last, on its way to the Files app, or why it did not
    /// get there, if that is being said.
    @State private var handing: Handing?
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var open

    var body: some View {
        Group {
            switch connection {
            case .asleep: Color.clear
            case .reaching(let mount):
                Reaching().background { VoxlStill(kept.last(of: mount)) }
            case .choosing(let mounts):
                Notice(title: "Desktops") {
                    VStack(spacing: 12) {
                        ForEach(mounts.sorted(by: listed), id: \.self) { mount in
                            Button { happen(.chose(mount)) } label: {
                                Text(mount.name).frame(minWidth: 160)
                            }
                            .buttonStyle(.glass)
                        }
                    }
                }
            case .on(let mount, let transport, _):
                let id = transport.id
                VoxlScreen(
                    transport: transport, last: kept.last(of: mount),
                    diagnostics: Desk.diagnostics, pace: Desk.pace,
                    onLive: { happen(.live(id)) },
                    onTold: { told in self.told(told, by: id, of: mount) },
                    onEnd: { end, last in
                        kept = .picture(of: mount, last)
                        happen(.ended(id, end))
                    }
                )
                // Another connection is another screen.
                .id(id)
                .overlay(alignment: .topTrailing) {
                    if let shared = heard[id], let files = mount.files(in: folder) {
                        Button {
                            browsing = Browsing(place: FilesPlace(files: files, shared: shared))
                        } label: {
                            Label("Files", systemImage: "folder").labelStyle(.iconOnly)
                        }
                        .buttonStyle(.glass)
                        .controlSize(.large)
                        .padding()
                    }
                }
            case .stuck(let stuck):
                notice(stuck)
                    // The desktop stays where it was, dimmed, under what is said of it.
                    .background { VoxlStill(kept.last(of: stuck.mount)) }
            }
        }
        .overlay(alignment: .top) {
            if let handing {
                Said(handing).onTapGesture { self.handing = nil }
            }
        }
        // What could not be handed on is said for a moment, then goes.
        .task(id: handing) {
            guard case .failed? = handing?.what else { return }
            let said = handing
            try? await Task.sleep(for: Handing.failureSaid)
            if handing == said { handing = nil }
        }
        .sheet(item: $browsing) { browsing in
            FilesBrowser(place: browsing.place) { self.browsing = nil }
        }
        // The app's becoming active, at its launch and on each return, is a signal.
        .onChange(of: phase, initial: true) { _, now in
            if now == .active { happen(.front) }
        }
        // So is the network's path changing, and the folder's files.
        .task {
            for await _ in Signals.of(folder: folder) { happen(.changed) }
        }
    }

    /// Where each session's hello said the desktop's files are, by its transport.
    @State private var heard: [SocketTransport.ID: Hello.Files] = [:]

    /// Steps the connection with `event`, and does what each step says, looking at the
    /// folder and connecting to a mount there, until a step says nothing more.
    private func happen(_ event: Connection<SocketTransport>.Event) {
        var effect = connection.step(event)
        while true {
            switch effect {
            case .nothing: return
            case .look:
                do {
                    let listing = try FileManager.default.contentsOfDirectory(atPath: folder)
                    effect = connection.step(.looked(Mounts(in: listing)))
                } catch {
                    effect = connection.step(.unread(error.localizedDescription))
                }
            case .connect(let mount):
                do throws(StreamFault) {
                    effect = connection.step(.opened(mount, try mount.open(in: folder)))
                } catch {
                    effect = connection.step(.refused(mount, error.why))
                }
            }
        }
    }

    /// What is said where connecting again cannot succeed by itself: what happened, its
    /// cause, and the one thing to do.
    @ViewBuilder private func notice(_ stuck: Stuck) -> some View {
        switch stuck {
        case .nothing:
            Notice(title: "No desktop is mounted.") { mend("Look again") }
        case .silent(let mount, let why):
            Notice(title: "Desktop \(mount.name) does not answer.", cause: why) { mend("Try again") }
        case .dropped(let mount, let end):
            Notice(title: end.headline(of: mount), cause: "\(end)") { mend("Try again") }
        case .unreadable(let why):
            Notice(title: "The desktops' folder cannot be read.", cause: why) {
                Button("Look again") { happen(.asked) }.buttonStyle(.glassProminent)
            }
        case .broken(let mount, let end):
            Notice(title: end.headline(of: mount), cause: "\(end)") {
                Button("Connect again") { happen(.asked) }.buttonStyle(.glassProminent)
            }
        }
    }

    /// The one thing to do where the mount is what is wanting: open what mounts it, if the
    /// build names it (coming back is a try); with nothing to open, try again.
    @ViewBuilder private func mend(_ again: String) -> some View {
        if let mounter {
            Button("Open the mounting app") { open(mounter) }.buttonStyle(.glassProminent)
        } else {
            Button(again) { happen(.asked) }.buttonStyle(.glassProminent)
        }
    }

    /// What a session's screen measures of itself: nothing, unless the switch in the
    /// app's page of the system's Settings is on (Settings.bundle, whose key this is; the
    /// launch argument `-VoxlTimings YES` says the same). It is read as a screen is made.
    private static var diagnostics: Diagnostics {
        UserDefaults.standard.bool(forKey: "VoxlTimings") ? .timings : .off
    }

    /// Whether a session's screen asks the display for its highest rate, which it does
    /// unless the other switch on that page is on: the two are there to be compared.
    private static var pace: Pace {
        UserDefaults.standard.bool(forKey: "VoxlSystemPace") ? .systems : .full
    }

    /// What a session said for the app: where the desktop's files are, kept with the
    /// session; or something the desktop opens, in another app: a link in the system's own
    /// handler of it, a file in the Files app.
    private func told(_ told: Told, by id: SocketTransport.ID, of mount: Mount) {
        switch told {
        case .files(let files): heard = [id: files]
        case .open(.link(let link)): UIApplication.shared.open(link.url)
        case .open(.file(let file)): hand(file, of: mount)
        }
    }

    /// Fetches `file` from `mount`'s files into the app's Documents, and opens it
    /// in the Files app; said over the desktop while it is fetched, and if it fails, why.
    private func hand(_ file: DesktopFile, of mount: Mount) {
        let fetching = Handing(name: file.name, what: .fetching)
        handing = fetching
        Task {
            do throws(Unhanded) {
                guard let files = mount.files(in: folder) else { throw .unserved }
                let url = try await file.receive(from: files, into: .documentsDirectory)
                guard await UIApplication.shared.open(url) else { throw .unopened }
                if handing == fetching { handing = nil }
            } catch {
                handing = Handing(name: file.name, what: .failed(error.why))
            }
        }
    }

    /// The order names are listed in for people.
    private func listed(_ one: Mount, before other: Mount) -> Bool {
        switch one.name.localizedStandardCompare(other.name) {
        case .orderedAscending: true
        case .orderedDescending: false
        case .orderedSame: one.name < other.name
        }
    }
}

/// A picture kept from a session that ended, and the mount it is of.
private enum Kept {
    case nothing
    case picture(of: Mount, LastPicture)

    /// The picture kept of `mount`, if it is that mount's.
    func last(of mount: Mount?) -> LastPicture {
        switch self {
        case .picture(let of, let last) where of == mount: last
        case .picture, .nothing: .none
        }
    }
}

/// A try under way, said quietly: the system's spinner on its glass, no words.
private struct Reaching: View {
    var body: some View {
        ProgressView()
            .padding(14)
            .glassEffect(.regular, in: .circle)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The system's word that a try may now meet something else: the network's path changed,
/// or the files of the folder the desktops are mounted in did. Each word says only that,
/// so one waiting says all that wait.
private enum Signals {
    static func of(folder: String) -> AsyncStream<Void> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { words in
            let path = NWPathMonitor()
            path.pathUpdateHandler = { _ in words.yield() }
            path.start(queue: .main)
            let descriptor = Darwin.open(folder, O_EVTONLY)
            let files: (any DispatchSourceFileSystemObject)? =
                descriptor < 0
                ? nil
                : DispatchSource.makeFileSystemObjectSource(
                    fileDescriptor: descriptor, eventMask: [.write, .delete, .rename], queue: .main)
            files?.setEventHandler { words.yield() }
            files?.setCancelHandler { close(descriptor) }
            files?.resume()
            words.onTermination = { _ in
                path.cancel()
                files?.cancel()
            }
        }
    }
}

/// The desktop's files, browsed over it, each time anew.
private struct Browsing: Identifiable {
    let id = UUID()
    let place: FilesPlace
}

/// A file the desktop opened, on its way to the Files app, each time anew.
private struct Handing: Equatable {
    /// How long why a file could not be handed on is said before it goes: long enough to
    /// read its line, and a tap takes it away sooner. Provisional: unmeasured; what would
    /// measure it is how long its words take to read.
    static let failureSaid = Duration.seconds(6)

    enum What: Equatable {
        /// It is being fetched from the desktop.
        case fetching
        /// It was not handed on, and why.
        case failed(String)
    }

    let id = UUID()
    /// Its name.
    let name: String
    let what: What
}

/// What is said of a file on its way to the Files app: a line on the system's glass at the
/// top of the desktop.
private struct Said: View {
    let handing: Handing

    init(_ handing: Handing) {
        self.handing = handing
    }

    var body: some View {
        VStack(spacing: 4) {
            switch handing.what {
            case .fetching:
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Opening \(handing.name)").font(.callout.weight(.semibold))
                }
            case .failed(let why):
                Label("\(handing.name) could not be opened.", systemImage: "exclamationmark.triangle")
                    .font(.callout.weight(.semibold))
                Text(why).font(.footnote.monospaced()).foregroundStyle(.secondary)
            }
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .glassEffect(.regular, in: .rect(cornerRadius: 22))
        .frame(maxWidth: 520)
        .padding(.top, 24)
        .transition(.move(edge: .top).combined(with: .opacity))
    }
}

extension End {
    /// Why a session with `mount` ended, in plain words: what happened, as whoever holds
    /// the device met it. What the session itself says of its end goes small beneath.
    fileprivate func headline(of mount: Mount) -> String {
        switch self {
        case .closed: "The session with desktop \(mount.name) was closed."
        case .controlEnded, .laneUnopened, .laneEnded:
            "The connection to desktop \(mount.name) was lost."
        case .told: "Desktop \(mount.name) ended the session."
        case .screen(.decoder): "The picture of desktop \(mount.name) could not be shown."
        case .control, .text, .binary, .capability, .lane, .screen(.secondHello),
            .screen(.deltaBeforeItsKeyframe):
            "Desktop \(mount.name) sent something this app does not understand."
        }
    }
}

/// What the app says where there is no session: what happened, in plain words on the
/// system's glass; what the system or the session said of it, small beneath; and under
/// them what can be done about it.
private struct Notice<Controls: View>: View {
    let title: String
    var cause: String?
    @ViewBuilder var controls: Controls
    /// Whether the notice has come in: it fades in over what is behind it.
    @State private var come = false

    var body: some View {
        GlassEffectContainer(spacing: 24) {
            VStack(spacing: 24) {
                VStack(spacing: 10) {
                    Text(title).font(.title3.weight(.semibold))
                    if let cause {
                        Text(cause).font(.footnote.monospaced()).foregroundStyle(.secondary)
                    }
                }
                .multilineTextAlignment(.center)
                .padding(.horizontal, 28)
                .padding(.vertical, 22)
                .glassEffect(.regular, in: .rect(cornerRadius: 26))
                .frame(maxWidth: 440)
                controls.controlSize(.large)
            }
            .padding(32)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .opacity(come ? 1 : 0)
        .onAppear { withAnimation(.easeOut) { come = true } }
    }
}

extension Notice where Controls == EmptyView {
    init(title: String, cause: String? = nil) {
        self.init(title: title, cause: cause) {}
    }
}
