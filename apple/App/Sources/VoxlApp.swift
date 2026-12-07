// Voxl: tap the icon, see the desktop.
//
// The app holds no key, no host and no network. Whatever mounts a desktop on this device
// serves it as two Unix sockets in an app group's folder (`Mounts`), and the app is signed
// to open that folder: that is all it knows of where the desktop is, and the system is
// what lets it in. With one desktop mounted it opens into it; with several it lists them;
// with none it says so.
//
// It connects once when it comes to the front with no session on, at launch and on each
// return, and once more each time it is asked. Nothing is tried again by itself.
//
// A URL of the scheme `voxl` opens the app (Info.plist), and that is all it does: nothing
// of the URL is read, and coming to the front is what looks for the desktop.
//
// The picture is the whole display, black where it does not reach, and the app is the
// desktop: there is nothing to close. Whatever else it draws is the system's glass.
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
                case .lacks(let what): Notice(title: "This build cannot find a desktop.", detail: what)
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
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var open

    var body: some View {
        Group {
            switch front {
            case .launched: Color.clear
            case .unread(let why):
                Notice(title: "The desktops' folder cannot be read.", detail: why) {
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
                            Button { connect(to: mount) } label: {
                                Text(mount.name).frame(minWidth: 160)
                            }
                            .buttonStyle(.glass)
                        }
                    }
                }
            case .silent(let mount, let fault):
                Notice(title: "Desktop \(mount.name) does not answer.", detail: fault.why) {
                    absent(or: "Connect again") { connect(to: mount) }
                }
            case .showing(let mount, let transport):
                VoxlScreen(transport: transport) { front = .ended(mount, $0) }
            case .ended(let mount, let end):
                Notice(title: "Desktop \(mount.name) ended.", detail: "\(end)") {
                    Button("Connect again") { connect(to: mount) }.buttonStyle(.glassProminent)
                }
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

    private func look() {
        front = .look(in: folder)
    }

    private func connect(to mount: Mount) {
        front = .connect(to: mount, in: folder)
    }

    /// What there is to do where no desktop answers: open what mounts one, if the build
    /// names it, and try again.
    @ViewBuilder private func absent(or again: String, _ act: @escaping () -> Void) -> some View {
        if let mounter {
            Button("Open the mounting app") { open(mounter) }.buttonStyle(.glassProminent)
            Button(again, action: act).buttonStyle(.glass)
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

/// What the app says where there is no picture: a few words on the system's glass, and
/// under them what can be done about it.
private struct Notice<Controls: View>: View {
    let title: String
    var detail: String?
    @ViewBuilder var controls: Controls

    var body: some View {
        GlassEffectContainer(spacing: 20) {
            VStack(spacing: 20) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(title).font(.title2.bold())
                    if let detail { Text(detail).foregroundStyle(.secondary) }
                }
                .padding(24)
                .glassEffect(.regular, in: .rect(cornerRadius: 26))
                .frame(maxWidth: 480)
                HStack(spacing: 12) { controls }.controlSize(.large)
            }
            .padding(40)
        }
    }
}

extension Notice where Controls == EmptyView {
    init(title: String, detail: String? = nil) {
        self.init(title: title, detail: detail) {}
    }
}
