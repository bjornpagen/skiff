// Skiff: tap the icon, see the desktop.
//
// The host app that mounts the desktop exposes its control and lane Unix sockets inside
// the shared app group's folder (`Mounts`). One lifetime `SkiffScreen` stays mounted for the
// app's entire run; when reconnecting or stuck, it dims its live `AVSampleBufferDisplayLayer`
// natively under the spinner or notice.
import Network
import Skiff
import SkiffSockets
import SkiffView
import SkiffWire
import SwiftUI
import Synchronization
import UIKit

@main
struct SkiffApp: App {
    private let build = Build(of: .main)

    init() {
        UserDefaults.standard.register(defaults: [
            "SkiffAudioEnabled": false,
            "SkiffMicEnabled": false,
        ])
    }

    var body: some Scene {
        WindowGroup {
            Group {
                switch build {
                case .has(let folder, let mounter): DeskView(folder: folder, mounter: mounter)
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

private enum Build {
    case has(folder: String, mounter: URL?)
    case lacks(String)

    init(of bundle: Bundle) {
        guard let group = bundle.object(forInfoDictionaryKey: "SkiffAppGroup") as? String,
            let mounter = bundle.object(forInfoDictionaryKey: "SkiffMounterURL") as? String
        else {
            self = .lacks("Its Info.plist is not the app's.")
            return
        }
        guard !group.isEmpty else {
            self = .lacks("It names no app group (SKIFF_APP_GROUP).")
            return
        }
        guard
            let folder = FileManager.default.containerURL(
                forSecurityApplicationGroupIdentifier: group)?.appendingPathComponent("dg", isDirectory: true)
        else {
            self = .lacks("It is not signed for its app group's folder.")
            return
        }
        if mounter.isEmpty {
            self = .has(folder: folder.path, mounter: nil)
        } else if let url = URL(string: mounter) {
            self = .has(folder: folder.path, mounter: url)
        } else {
            self = .lacks("What it names to open is no URL (SKIFF_MOUNTER_URL).")
        }
    }
}

private struct DeskView: View {
    /// Background grace window keeping the already-unwatched (`Up.unwatch`) session warm across
    /// brief app switches (e.g. jumping to Safari to copy from an HTML artifact), bounded above by
    /// UIKit's background-task expiration and cut short immediately when the device locks.
    ///
    /// @limitKind provisional
    /// @owner SkiffApp (DeskView background grace window in SkiffApp.swift)
    /// @unit seconds
    /// @scope one unlocked background stay before tearing down both Unix sockets to `.asleep`
    /// @guards avoids both reconnect/keyframe/.stale flash on <30 s Safari switches and overnight
    ///   idle socket/radio retention when the user leaves the app
    /// @measure record distribution of Safari-artifact round-trip background durations on the client tablet
    /// @origin chosen within UIKit's ~30 s beginBackgroundTask budget (2026-12-09)
    /// @recorded 2026-12-09
    private static let backgroundGraceSeconds: UInt64 = 30

    let folder: String
    let mounter: URL?
    @State private var connection = Connection<SocketTransport>.asleep
    @State private var screenController: SkiffScreenController
    @State private var surface: SurfaceState
    @State private var mountTask: Task<Void, Never>?
    @State private var mounting = false
    private struct BackgroundLease {
        let id: UIBackgroundTaskIdentifier
        let expiration: Task<Void, Never>
    }

    @State private var grace: BackgroundLease?
    private struct RetryAlarm {
        let deadline: ContinuousClock.Instant
        let task: Task<Void, Never>
    }
    @State private var retryAlarm: RetryAlarm?
    @State private var connectTask: Task<Void, Never>?
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var open

    init(folder: String, mounter: URL?) {
        self.folder = folder
        self.mounter = mounter
        let controller = SkiffScreenController()
        let surfaceState = SurfaceState(
            onDeliverText: { text, submit, target in
                controller.deliverText(text, submit: submit, target: target)
            },
            onDeliverPNG: { pngData, submit, target in
                controller.deliverPNG(pngData, submit: submit, target: target)
            },
            onOpenExternal: { url, completion in
                UIApplication.shared.open(url, options: [:]) { accepted in
                    Task { @MainActor in
                        completion(accepted)
                    }
                }
            })
        _screenController = State(initialValue: controller)
        _surface = State(initialValue: surfaceState)
    }

    private var activeSession: SessionAttachment? {
        guard let transport = connection.heldSession else { return nil }
        let id = transport.id
        return SessionAttachment(
            id: id,
            transport: transport,
            diagnostics: Self.diagnostics,
            pace: Self.pace,
            audioEnabled: Self.audioEnabled,
            micEnabled: Self.micEnabled,
            onLive: { happen(.live(id)) },
            onEvent: { event in self.handleEvent(event) },
            onEnd: { end in happen(.ended(id, end)) })
    }

    private var screenID: String {
        if case .on(_, _, .live) = connection { return "skiff.desktop.live" }
        return "skiff.desktop.waiting"
    }

    var body: some View {
        GeometryReader { proxy in
            let size = proxy.size
            let desktopWidth = surface.desktopWidth(in: size)

            ZStack(alignment: .topLeading) {
                // Single lifetime ScreenView: ALWAYS mounted in the exact same structural identity
                // position across .hidden / .collapsed / .split / .sheet so SkiffViewController
                // is never dismantled or recreated. Keeps the last frame natively dimmed while
                // reconnecting.
                SkiffScreen(session: activeSession, controller: screenController)
                    .accessibilityIdentifier(screenID)
                    .frame(width: desktopWidth, height: size.height)
                    .transaction { $0.animation = nil }

                connectionOverlay
                    .frame(width: desktopWidth, height: size.height)

                if size.width > 0, size.height > 0 {
                    SurfaceOverlayLayer(
                        surface: surface,
                        containerSize: size,
                        safeAreaInsets: proxy.safeAreaInsets)
                }
            }
            .frame(width: size.width, height: size.height)
            .coordinateSpace(name: SurfaceLayout.coordinateSpaceName)
        }
        .ignoresSafeArea()
        .onChange(of: phase, initial: true) { _, now in
            switch now {
            case .active:
                happen(.front)
                cancelBackgroundGrace()
                screenController.applyAudioPreferences(
                    audioEnabled: Self.audioEnabled,
                    micEnabled: Self.micEnabled)
            case .background:
                cancelMount()
                beginBackgroundGrace()
            case .inactive:
                break
            @unknown default:
                break
            }
        }
        .onReceive(
            NotificationCenter.default.publisher(
                for: UIApplication.protectedDataWillBecomeUnavailableNotification)
        ) { _ in
            // Screen locked: tear down sockets & IOSurface immediately for zero overnight power.
            happen(.background)
        }
        .onReceive(
            NotificationCenter.default.publisher(for: UIApplication.willEnterForegroundNotification)
        ) { _ in
            // Sync Settings toggles before UIScene.didActivateNotification so resumeAudioForForeground
            // can never transiently revive audio after the user disabled it in Settings.app.
            screenController.applyAudioPreferences(
                audioEnabled: Self.audioEnabled,
                micEnabled: Self.micEnabled)
        }
        .onReceive(
            NotificationCenter.default.publisher(for: UserDefaults.didChangeNotification)
        ) { _ in
            screenController.applyAudioPreferences(
                audioEnabled: Self.audioEnabled,
                micEnabled: Self.micEnabled)
        }
        .task(id: phase == .active && connection.needsSignals) {
            guard phase == .active, connection.needsSignals else { return }
            for await _ in Signals.of(folder: folder) { happen(.changed) }
        }
    }

    @ViewBuilder private var connectionOverlay: some View {
        if mounting && connection.needsMount {
            Reaching()
        } else if let fault = connection.prolongedTransientFault {
            transientNotice(fault)
        } else {
            switch connection {
            case .asleep, .on, .resting:
                EmptyView()
            case .reaching, .waiting:
                Reaching()
            case .stuck(let stuck):
                notice(stuck)
            }
        }
    }

    private func beginBackgroundGrace() {
        guard grace == nil else { return }
        happen(.enteredBackground)
        guard case .resting(_, _, _, let stay) = connection else { return }
        let taskID = UIApplication.shared.beginBackgroundTask(withName: "skiff.background-grace") {
            let teardown = {
                MainActor.assumeIsolated {
                    happen(.expired(stay))
                }
            }
            if Thread.isMainThread {
                teardown()
            } else {
                DispatchQueue.main.sync(execute: teardown)
            }
        }
        guard taskID != .invalid else {
            happen(.expired(stay))
            return
        }
        guard case .resting(_, _, _, let current) = connection, current === stay else {
            UIApplication.shared.endBackgroundTask(taskID)
            return
        }
        let expiration = Task {
            try? await Task.sleep(for: .seconds(Self.backgroundGraceSeconds))
            guard !Task.isCancelled else { return }
            happen(.expired(stay))
        }
        grace = BackgroundLease(id: taskID, expiration: expiration)
    }

    private func cancelPendingReconnectWork() {
        retryAlarm?.task.cancel()
        retryAlarm = nil
        connectTask?.cancel()
        connectTask = nil
    }

    private func cancelBackgroundGrace() {
        guard let lease = grace else { return }
        grace = nil
        lease.expiration.cancel()
        UIApplication.shared.endBackgroundTask(lease.id)
    }

    private func cancelMount() {
        mountTask?.cancel()
        mountTask = nil
        mounting = false
    }

    // The extension can wake after the view, and publication can beat the
    // directory observer. Bound both races to one foreground recovery.
    private func requestMountIfNeeded() {
        guard phase == .active, connection.needsMount, mountTask == nil else { return }
        mounting = true
        mountTask = Task { @MainActor in
            for delay in [0, 350, 1500, 4000] {
                if delay > 0 { try? await Task.sleep(for: .milliseconds(delay)) }
                guard !Task.isCancelled else { return }
                guard phase == .active, connection.needsMount else { break }
                MountRequest.send(in: folder)
                try? await Task.sleep(for: .milliseconds(250))
                guard !Task.isCancelled else { return }
                guard phase == .active else { break }
                if case .stuck = connection, connection.needsMount { happen(.asked) }
            }
            if !Task.isCancelled { mounting = false }
        }
    }

    private func retry() {
        cancelMount()
        happen(.asked)
    }

    private func happen(_ event: Connection<SocketTransport>.Event) {
        if case .front = event { cancelMount() }
        defer {
            switch connection {
            case .asleep, .resting, .on(_, _, .live): cancelMount()
            default: requestMountIfNeeded()
            }
        }
        var effect = connection.step(event)
        while true {
            switch connection {
            case .asleep:
                cancelPendingReconnectWork()
                // A peer can close during grace. Release the retained IOSurface
                // synchronously before UIKit can suspend us, on every sleep path.
                screenController.detachNow(clearPicture: true)
                cancelBackgroundGrace()
            case .on, .resting, .stuck, .reaching:
                retryAlarm?.task.cancel()
                retryAlarm = nil
            case .waiting:
                break
            }

            switch effect {
            case .nothing:
                return
            case .look:
                do {
                    let listing = try FileManager.default.contentsOfDirectory(atPath: folder)
                    effect = connection.step(.looked(Mounts(in: listing)))
                } catch {
                    effect = connection.step(.unread(error.localizedDescription))
                }
            case .connect(let mount):
                // Run blocking Unix socket connect() off @MainActor.
                connectTask?.cancel()
                let targetFolder = folder
                connectTask = Task {
                    do throws(StreamFault) {
                        let transport = try await mount.openAsync(in: targetFolder)
                        guard !Task.isCancelled else {
                            await transport.control.close()
                            return
                        }
                        happen(.opened(mount, transport))
                    } catch {
                        guard !Task.isCancelled else { return }
                        happen(.refused(mount, error.why))
                    }
                }
                return
            case .wait(let milliseconds):
                let deadline = ContinuousClock.now.advanced(by: .milliseconds(milliseconds))
                if let alarm = retryAlarm, alarm.deadline <= deadline { return }
                retryAlarm?.task.cancel()
                let task = Task {
                    do { try await Task.sleep(until: deadline, clock: .continuous) }
                    catch { return }
                    guard !Task.isCancelled else { return }
                    retryAlarm = nil
                    happen(.retry)
                }
                retryAlarm = RetryAlarm(deadline: deadline, task: task)
                return
            }
        }
    }

    @ViewBuilder private func transientNotice(_ fault: TransientFault) -> some View {
        let cause: String =
            switch fault {
            case .silent(_, let why): why
            case .dropped(_, let end): "\(end)"
            }
        Notice(
            title: "Reconnecting to \(fault.mount.name)",
            cause: cause,
            retrying: true
        ) {
            AdaptiveActions {
                Button("Try again") { retry() }.buttonStyle(.glassProminent)
                if let mounter {
                    Button("Open Device Gate") { open(mounter) }.buttonStyle(.glass)
                }
            }
        }
    }

    @ViewBuilder private func notice(_ stuck: Stuck) -> some View {
        switch stuck {
        case .nothing:
            Notice(title: "Desktop unavailable", cause: "Turn on Device Gate, then open Skiff again.") { mend("Try again") }
        case .multiple:
            Notice(
                title: "Choose one desktop",
                cause: "Check the desktop connection in Device Gate."
            ) { mend("Try again") }
        case .unreadable(let why):
            Notice(title: "Can’t read the desktop folder", cause: why) {
                Button("Try again") { retry() }.buttonStyle(.glassProminent)
            }
        case .broken(let mount, let end):
            Notice(title: end.headline(of: mount), cause: "\(end)") {
                Button("Connect again") { retry() }.buttonStyle(.glassProminent)
            }
        }
    }

    @ViewBuilder private func mend(_ again: String) -> some View {
        if let mounter {
            AdaptiveActions {
                Button("Open Device Gate") { open(mounter) }.buttonStyle(.glassProminent)
                Button(again) { retry() }.buttonStyle(.glass)
            }
        } else {
            Button(again) { retry() }.buttonStyle(.glassProminent)
        }
    }

    private static var diagnostics: Diagnostics {
        UserDefaults.standard.bool(forKey: "SkiffTimings") ? .timings : .off
    }

    private static var pace: Pace {
        UserDefaults.standard.bool(forKey: "SkiffSystemPace") ? .systems : .full
    }

    private static var audioEnabled: Bool {
        UserDefaults.standard.bool(forKey: "SkiffAudioEnabled")
    }

    private static var micEnabled: Bool {
        UserDefaults.standard.bool(forKey: "SkiffMicEnabled")
    }

    private func handleEvent(_ event: ViewerEvent) {
        switch event {
        case .open(let target):
            switch target {
            case .external(let url):
                if let foundationURL = url.foundationURL {
                    surface.openExternal(foundationURL)
                } else {
                    surface.showToast("Could not open link", isError: true)
                }
            case .surface(.show(let show)):
                surface.open(show)
            case .surface(.dismiss):
                surface.dismiss()
            }
        }
    }
}

/// Keep the live video surface out of the glass hierarchy.
private struct SkiffSignature: View {
    var body: some View {
        HStack(spacing: 9) {
            Canvas { context, size in
                let scale = min(size.width / 752, size.height / 661)
                context.scaleBy(x: scale, y: scale)
                var hull = Path()
                hull.addLines([CGPoint(x: 0, y: 521), CGPoint(x: 752, y: 521),
                    CGPoint(x: 618, y: 661), CGPoint(x: 128, y: 661)])
                hull.closeSubpath()
                hull.addLines([CGPoint(x: 410, y: 465), CGPoint(x: 410, y: 167),
                    CGPoint(x: 698, y: 465)])
                hull.closeSubpath()
                context.fill(hull, with: .foreground)
                var sail = Path()
                sail.addLines([CGPoint(x: 46, y: 465), CGPoint(x: 354, y: 0),
                    CGPoint(x: 354, y: 465)])
                sail.closeSubpath()
                context.fill(sail, with: .color(Color(.displayP3, red: 1, green: 0.255, blue: 0.155)))
            }
            .frame(width: 26, height: 23)
            .accessibilityHidden(true)
            Text("Skiff").font(.title3.bold()).tracking(-0.65)
        }
    }
}

private struct Reaching: View {
    var body: some View {
        HStack(spacing: 18) {
            SkiffSignature()
            ProgressView().controlSize(.small).accessibilityLabel("Connecting to desktop")
        }
        .padding(.vertical, 14).padding(.horizontal, 22)
        .glassEffect(.regular, in: .capsule)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct AdaptiveActions<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) { content }.fixedSize(horizontal: true, vertical: false)
            VStack(alignment: .leading, spacing: 12) { content }
        }
    }
}

private enum Signals {
    private struct PathState: Sendable {
        var sawInitialSnapshot = false
        var lastStatus: NWPath.Status?
    }

    static func of(folder: String) -> AsyncStream<Void> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { words in
            let path = NWPathMonitor()
            let state = Mutex(PathState())
            path.pathUpdateHandler = { current in
                // Drop NWPathMonitor's initial synchronous snapshot so re-arming Signals
                // never creates a zero-backoff reconnect spin loop.
                let shouldYield = state.withLock { s -> Bool in
                    if !s.sawInitialSnapshot {
                        s.sawInitialSnapshot = true
                        s.lastStatus = current.status
                        return false
                    }
                    if current.status == .satisfied || current.status != s.lastStatus {
                        s.lastStatus = current.status
                        return true
                    }
                    return false
                }
                if shouldYield {
                    words.yield()
                }
            }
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

extension End {
    fileprivate func headline(of mount: Mount) -> String {
        switch self {
        case .closed: "The session with desktop \(mount.name) was closed."
        case .displaced: "Another viewer took over desktop \(mount.name)."
        case .mismatch: "This app and desktop \(mount.name) use different protocol versions."
        case .refused: "Desktop \(mount.name) refused input from this app."
        case .controlEnded, .laneRefused, .laneUnattached, .laneEnded:
            "The connection to desktop \(mount.name) was lost."
        case .decoder: "The picture of desktop \(mount.name) could not be shown."
        case .controlMalformed, .laneMalformed, .beforeOpen, .unexpectedOpen,
            .unexpectedLaneAttached, .deltaBeforeKeyframe:
            "Desktop \(mount.name) sent something this app does not understand."
        }
    }
}

private struct Notice<Controls: View>: View {
    let title: String
    var cause: String?
    var retrying: Bool = false
    @ViewBuilder var controls: Controls

    var body: some View {
        ViewThatFits(in: .vertical) {
            message.fixedSize(horizontal: false, vertical: true)
            ScrollView { message }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var message: some View {
        GlassEffectContainer(spacing: 16) {
            VStack(alignment: .leading, spacing: 18) {
                VStack(alignment: .leading, spacing: 14) {
                    HStack {
                        SkiffSignature()
                        Spacer()
                        if retrying { ProgressView().controlSize(.small) }
                    }
                    Divider()
                    Text(title)
                        .font(.title.bold()).tracking(-0.75)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                    if let cause {
                        Text(cause).font(.callout).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                }
                .padding(26)
                .frame(maxWidth: .infinity, alignment: .leading)
                .glassEffect(.regular, in: .rect(cornerRadius: 28))
                controls.controlSize(.large)
            }
            .frame(maxWidth: 456, alignment: .leading)
            .padding(24)
        }
    }
}

extension Notice where Controls == EmptyView {
    init(title: String, cause: String? = nil, retrying: Bool = false) {
        self.init(title: title, cause: cause, retrying: retrying) {}
    }
}
