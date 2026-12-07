// Voxl: tap the icon, see the desktop.
//
// The app holds no key, no host and no network. Whatever mounts a desktop on this device
// serves it as Unix sockets in an app group's folder (`Mounts`), and the app is signed
// to open that folder: that is all it knows of where the desktop is, and the system is
// what lets it in. With one desktop mounted it opens into it; with several it lists them;
// with none it says so.
//
// It connects once each time it comes to the front, at launch and on each return: there
// and then with no session on, and in place of a session that turns out to have ended
// while the app was away (`Front`). It connects once more each time it is asked. Nothing
// is tried twice by itself.
//
// What the desktop opens (`voxl open`) opens here: a web link in the system's handler of
// it, a file in a viewer over the desktop that loads it, and what sits beside and below it,
// from the desktop's files service (`FileViewer`). Where the mount serves that service, a
// control in the picture's top corner browses the desktop's files, downloads them and
// uploads into them (`FilesBrowser`).
//
// A URL of the scheme `voxl` opens the app (Info.plist), and that is all it does: nothing
// of the URL is read, and coming to the front is what looks for the desktop.
//
// The picture is the whole display, black where it does not reach, and the app is the
// desktop: there is nothing to close. Whatever else it draws is the system's glass.
//
// Two things are hidden in the system's Settings, each off unless switched on: the
// timings, which draw how long keys and pointer buttons take to be answered
// (`Diagnostics`); and leaving the display's rate to the system, where the app otherwise
// asks for the display's highest while a desktop is shown (`Pace`).
//
// What has run: in the simulator, each thing it has in front (`Front`), against a stand-in
// that listened at a mount's two sockets in the simulator's own folder for the app group
// and sent nothing, so no picture. On a device it has never run: not the system letting it
// into the folder, not a connection to a real mount, not a desktop.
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
    @State private var front = Front.launched
    /// What is over the desktop, if anything is: a file it opened, or its files.
    @State private var over: Over?
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var open

    var body: some View {
        Group {
            switch front {
            case .launched: Color.clear
            case .unread(let why):
                Notice(title: "The desktops' folder cannot be read.", cause: why) {
                    Button("Look again", action: look).buttonStyle(.glassProminent)
                }
            case .nothing:
                Notice(title: "No desktop is mounted.") {
                    absent(or: "Look again", look)
                }
            case .choosing(let mounts):
                Notice(title: "Desktops") {
                    VStack(spacing: 12) {
                        ForEach(mounts.sorted(by: listed), id: \.self) { mount in
                            Button { connect(to: mount, showing: .none) } label: {
                                Text(mount.name).frame(minWidth: 160)
                            }
                            .buttonStyle(.glass)
                        }
                    }
                }
            case .silent(let mount, let fault, let last):
                Notice(title: "Desktop \(mount.name) does not answer.", cause: fault.why) {
                    absent(or: "Connect again") { connect(to: mount, showing: last) }
                }
                .background { VoxlStill(last) }
            case .showing(let session):
                let id = session.transport.id
                let mount = session.mount
                VoxlScreen(
                    transport: session.transport, last: session.last,
                    diagnostics: Desk.diagnostics, pace: Desk.pace,
                    onLive: { front.live(id) },
                    onTold: { told in self.told(told, by: id, of: mount) },
                    onEnd: { end, last in front.ended(id, end, last, in: folder) }
                )
                // Another connection is another screen.
                .id(id)
                .overlay(alignment: .topTrailing) {
                    if case .files(let shared) = session.files, let files = mount.files(in: folder) {
                        Button {
                            over = Over(.files(FilesPlace(files: files, shared: shared)))
                        } label: {
                            Label("Files", systemImage: "folder").labelStyle(.iconOnly)
                        }
                        .buttonStyle(.glass)
                        .controlSize(.large)
                        .padding()
                    }
                }
            case .ended(let mount, let end, let last):
                Notice(title: end.headline(of: mount), cause: "\(end)") {
                    Button("Connect again") { connect(to: mount, showing: last) }
                        .buttonStyle(.glassProminent)
                }
                // The desktop stays where it was, dimmed, under what is said of it.
                .background { VoxlStill(last) }
            }
        }
        .sheet(item: $over) { over in
            switch over.what {
            case .file(let file, .some(let files)):
                FileViewer(file: file, files: files) { self.over = nil }
            case .file(let file, .none):
                FilesUnreachable(file: file) { self.over = nil }
            case .files(let place):
                FilesBrowser(place: place) { self.over = nil }
            }
        }
        // The first word is the launch, where `was` is `now`; after it, coming to the
        // front is leaving the background. Either way it is said once.
        .onChange(of: phase, initial: true) { was, now in
            if now != .background, was == now || was == .background {
                front.cameToFront(in: folder)
            }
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
    /// session; or something the desktop opens, a link in the system's own handler of it
    /// and a file in a viewer over the desktop.
    private func told(_ told: Told, by id: SocketTransport.ID, of mount: Mount) {
        switch told {
        case .files(let files): front.heard(id, files: files)
        case .open(.link(let link)): UIApplication.shared.open(link.url)
        case .open(.file(let file)): over = Over(.file(file, mount.files(in: folder)))
        }
    }

    private func look() {
        front = .look(in: folder, keeping: .nothing)
    }

    private func connect(to mount: Mount, showing last: LastPicture) {
        front = .connect(to: mount, in: folder, showing: last)
    }

    /// What there is to do where no desktop answers: open what mounts one, if the build
    /// names it, which is the one thing that helps, with trying again said quietly under
    /// it; and with nothing to open, trying again.
    @ViewBuilder private func absent(or again: String, _ act: @escaping () -> Void) -> some View {
        if let mounter {
            VStack(spacing: 16) {
                Button("Open the mounting app") { open(mounter) }.buttonStyle(.glassProminent)
                Button(again, action: act).buttonStyle(.plain).foregroundStyle(.secondary)
            }
        } else {
            Button(again, action: act).buttonStyle(.glassProminent)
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

/// What is over the desktop, each time anew.
private struct Over: Identifiable {
    enum What {
        /// A file the desktop opened, and its mount's files service, if it serves one.
        case file(DesktopFile, FilesSocket?)
        /// The desktop's files, browsed.
        case files(FilesPlace)
    }

    let id = UUID()
    let what: What

    init(_ what: What) {
        self.what = what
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
