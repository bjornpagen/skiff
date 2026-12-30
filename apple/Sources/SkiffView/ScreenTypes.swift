import Foundation
import Skiff
import SkiffVideoToolbox
import SkiffWire

/// Non-video events forwarded from a session to its host app.
public enum ViewerEvent: Sendable {
    case open(OpenTarget)
}

/// Display refresh-rate pacing mode while a live session is visible.
public enum Pace: Equatable, Sendable {
    case full
    case systems
}

/// Configuration for attaching one session to the single lifetime desktop screen.
public struct SessionAttachment: Sendable {
    public typealias Show =
        @Sendable (VideoToolboxAV1Decoder.Picture) async throws(DecoderFault) -> Void
    public typealias DecoderFactory = @Sendable (@escaping Show) -> any VideoDecoder

    public let id: UInt64
    public let transport: any Transport
    public let diagnostics: Diagnostics
    public let pace: Pace
    public let audioEnabled: Bool
    public let micEnabled: Bool
    public let decoder: DecoderFactory
    public let onLive: @MainActor @Sendable () -> Void
    public let onEvent: @MainActor @Sendable (ViewerEvent) -> Void
    public let onEnd: @MainActor @Sendable (End) -> Void

    public init(
        id: UInt64,
        transport: any Transport,
        diagnostics: Diagnostics = .off,
        pace: Pace = .full,
        audioEnabled: Bool = false,
        micEnabled: Bool = false,
        decoder: @escaping DecoderFactory = { show in VideoToolboxAV1Decoder(show: show) },
        onLive: @escaping @MainActor @Sendable () -> Void = {},
        onEvent: @escaping @MainActor @Sendable (ViewerEvent) -> Void = { _ in },
        onEnd: @escaping @MainActor @Sendable (End) -> Void
    ) {
        self.id = id
        self.transport = transport
        self.diagnostics = diagnostics
        self.pace = pace
        self.audioEnabled = audioEnabled
        self.micEnabled = micEnabled
        self.decoder = decoder
        self.onLive = onLive
        self.onEvent = onEvent
        self.onEnd = onEnd
    }
}

/// Imperative handle allowing host apps (e.g. `SkiffApp` on background grace expiry or screen
/// lock) to synchronously tear down the active session and release IOSurface memory *before*
/// calling `endBackgroundTask`, without relying on suspended SwiftUI view updates.
@MainActor
public final class SkiffScreenController {
    var onDetach: (@MainActor (_ clearPicture: Bool) -> Void)?
    var onDeliverText: (@MainActor (_ text: String, _ submit: Bool, _ target: UInt64?) -> Bool)?
    var onDeliverPNG: (@MainActor (_ pngData: Data, _ submit: Bool, _ target: UInt64?) -> Bool)?
    var onAudioPreferences: (@MainActor (_ audioEnabled: Bool, _ micEnabled: Bool) -> Void)?

    public init() {}

    /// Synchronously detaches the active session, stops mic/audio, closes sockets, and
    /// optionally releases the retained `lastSample` pixel buffer.
    public func detachNow(clearPicture: Bool = true) {
        onDetach?(clearPicture)
    }

    /// Atomically delivers UTF-8 text directly into the target desktop window via `Up.deliver`,
    /// bypassing the viewer's system clipboard (`target == nil` delivers to the focused window).
    /// Returns `true` when queued on an open session.
    @discardableResult
    public func deliverText(_ text: String, submit: Bool, target: UInt64? = nil) -> Bool {
        onDeliverText?(text, submit, target) ?? false
    }

    /// Atomically delivers PNG bytes directly into the target desktop window via `Up.deliver`,
    /// bypassing the viewer's system clipboard (`target == nil` delivers to the focused window).
    /// Returns `true` when queued on an open session.
    @discardableResult
    public func deliverPNG(_ pngData: Data, submit: Bool, target: UInt64? = nil) -> Bool {
        onDeliverPNG?(pngData, submit, target) ?? false
    }

    /// Applies updated desktop audio / microphone preferences from Settings live.
    public func applyAudioPreferences(audioEnabled: Bool, micEnabled: Bool) {
        onAudioPreferences?(audioEnabled, micEnabled)
    }
}

/// Explicit state machine for desktop Opus playback (`Up.audio` / `Down.audioStatus`),
/// collapsing user preference, background suspension, and daemon unavailability into one
/// value so impossible combinations (e.g. playing while unavailable) are unrepresentable.
enum AudioPlaybackState: Equatable {
    /// User muted desktop audio.
    case muted
    /// User enabled desktop audio on the foreground session.
    case enabled
    /// User enabled desktop audio, temporarily silenced while the scene is in background;
    /// automatically resumes when the scene becomes active again.
    case backgroundSilenced
    /// Current session's daemon reported desktop audio unavailable (disables control).
    /// Remembers whether the user wanted audio so reconnecting restores that preference.
    case unavailable(restoreOnReconnect: Bool)

    var isControlLit: Bool {
        switch self {
        case .muted, .unavailable(restoreOnReconnect: false): false
        case .enabled, .backgroundSilenced, .unavailable(restoreOnReconnect: true): true
        }
    }

    var isControlEnabled: Bool {
        if case .unavailable = self { false } else { true }
    }

    var isEnabledForForeground: Bool {
        self == .enabled
    }

    /// Applies the authoritative Settings preference. Disabling audio unconditionally transitions
    /// to `.muted` (overriding `.backgroundSilenced` and `.unavailable`), so returning to the
    /// foreground can never revive audio after it was turned off in Settings.
    mutating func applyPreference(enabled: Bool, inBackground: Bool) {
        if enabled {
            switch self {
            case .unavailable:
                self = .unavailable(restoreOnReconnect: true)
            case .muted, .enabled, .backgroundSilenced:
                self = inBackground ? .backgroundSilenced : .enabled
            }
        } else {
            self = .muted
        }
    }

    /// Silences desktop audio while backgrounded, returning `true` when `.wantsAudio(false)` should
    /// be sent to the daemon.
    mutating func silenceForBackground() -> Bool {
        switch self {
        case .enabled:
            self = .backgroundSilenced
            return true
        case .unavailable(restoreOnReconnect: true):
            return true
        case .muted, .backgroundSilenced, .unavailable(restoreOnReconnect: false):
            return false
        }
    }

    /// Resumes desktop audio on foreground activation if still enabled, returning `true` when
    /// `.wantsAudio(true)` should be sent to the daemon.
    mutating func resumeForForeground() -> Bool {
        switch self {
        case .backgroundSilenced:
            self = .enabled
            return true
        case .enabled, .unavailable(restoreOnReconnect: true):
            return true
        case .muted, .unavailable(restoreOnReconnect: false):
            return false
        }
    }

    /// Resets transient session unavailability and background suspension before starting a
    /// new foreground session, preserving the user's audio preference across reconnects.
    mutating func prepareForForegroundSession() {
        switch self {
        case .muted, .unavailable(restoreOnReconnect: false):
            self = .muted
        case .enabled, .backgroundSilenced, .unavailable(restoreOnReconnect: true):
            self = .enabled
        }
    }

    /// Clears per-session unavailability on teardown while preserving user preference and
    /// any active background suspension.
    mutating func resetForSessionEnd(inBackground: Bool) {
        switch self {
        case .muted, .unavailable(restoreOnReconnect: false):
            self = .muted
        case .enabled, .backgroundSilenced, .unavailable(restoreOnReconnect: true):
            self = inBackground ? .backgroundSilenced : .enabled
        }
    }
}

/// Explicit state machine for microphone capture (`Up.mic` / `Up.micPacket` / `Down.micStatus`),
/// owning any in-flight OS record permission `Task` inside `.awaitingPermission` so orphaned
/// permission tasks or capturing while unavailable are unrepresentable.
enum MicrophoneState {
    /// Microphone is off and available to enable.
    case off
    /// Current session's daemon reported microphone unavailable (disables control).
    case unavailable
    /// User enabled microphone (`Up.mic(.on)` sent once open); awaiting daemon `.active`.
    case requested
    /// Daemon confirmed `.active`; awaiting OS record permission prompt for `sessionID`.
    case awaitingPermission(sessionID: UInt64, task: Task<Void, Never>)
    /// Daemon confirmed `.active` and `MicCapture` is actively streaming Opus packets.
    case capturing(sessionID: UInt64)

    var isWanted: Bool {
        switch self {
        case .off, .unavailable: false
        case .requested, .awaitingPermission, .capturing: true
        }
    }

    var isControlLit: Bool {
        switch self {
        case .off, .unavailable, .requested: false
        case .awaitingPermission, .capturing: true
        }
    }

    var isControlEnabled: Bool {
        if case .unavailable = self { false } else { true }
    }

    mutating func transition(to next: MicrophoneState) {
        if case .awaitingPermission(_, let task) = self {
            task.cancel()
        }
        self = next
    }
}

#if canImport(UIKit)
    import UIKit
    import UIKit.UIGestureRecognizerSubclass

    final class Beat: NSObject {
        @objc func beat(_ link: CADisplayLink) {}
    }

    /// Passive recognizer recording touch-up event timestamps for `Stopwatch`.
    final class Witness: UIGestureRecognizer {
        private(set) var lifted: TimeInterval = 0

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
            lifted = event.timestamp
            state = .failed
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
            state = .failed
        }
    }

    /// Weak `Viewer` adapter bridging `Driver` callbacks onto `@MainActor` `ScreenView`,
    /// tagged with `sessionID` so a closing session can never deliver stale callbacks to a
    /// newer session.
    @MainActor
    final class Onlooker: Viewer {
        private weak var screen: ScreenView?
        private let sessionID: UInt64

        init(_ screen: ScreenView, sessionID: UInt64) {
            self.screen = screen
            self.sessionID = sessionID
        }

        func opened(_ open: Open) async {
            screen?.sessionOpened(open, sessionID: sessionID)
        }

        func cursor(_ cursor: SkiffWire.Cursor) async {
            screen?.updateCursor(cursor, sessionID: sessionID)
        }

        func selection(_ selection: Selection) async {
            screen?.receiveSelection(selection, sessionID: sessionID)
        }

        func openTarget(_ target: OpenTarget) async {
            screen?.notifyEvent(.open(target), sessionID: sessionID)
        }

        func audioStatus(_ status: AudioStatus) async {
            screen?.updateAudioStatus(status, sessionID: sessionID)
        }

        func micStatus(_ status: AudioStatus) async {
            screen?.updateMicStatus(status, sessionID: sessionID)
        }
    }
#endif

/// An audio preference is not permission to capture in a hidden scene.
/// A peer confirmation only applies to the open session that requested it.
struct ForegroundMicrophone {
    enum Action { case wait, request, start }
    var enabled = false
    var confirmed: UInt64?

    func action(for id: UInt64, activity: SceneActivity, state: MicrophoneState) -> Action {
        guard enabled, activity == .foregroundActive else { return .wait }
        switch state {
        case .off: return .request
        case .requested where confirmed == id: return .start
        case .requested, .unavailable, .awaitingPermission, .capturing: return .wait
        }
    }
}
