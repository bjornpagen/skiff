import Foundation
import Skiff
import SkiffVideoToolbox
import SkiffWire

/// Non-video events forwarded from a session to its host app.
public enum ViewerEvent: Sendable {
    case open(Link)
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
    public let decoder: DecoderFactory
    public let onLive: @MainActor @Sendable () -> Void
    public let onEvent: @MainActor @Sendable (ViewerEvent) -> Void
    public let onEnd: @MainActor @Sendable (End) -> Void

    public init(
        id: UInt64,
        transport: any Transport,
        diagnostics: Diagnostics = .off,
        pace: Pace = .full,
        decoder: @escaping DecoderFactory = { show in VideoToolboxAV1Decoder(show: show) },
        onLive: @escaping @MainActor @Sendable () -> Void = {},
        onEvent: @escaping @MainActor @Sendable (ViewerEvent) -> Void = { _ in },
        onEnd: @escaping @MainActor @Sendable (End) -> Void
    ) {
        self.id = id
        self.transport = transport
        self.diagnostics = diagnostics
        self.pace = pace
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

    public init() {}

    /// Synchronously detaches the active session, stops mic/audio, closes sockets, and
    /// optionally releases the retained `lastSample` pixel buffer.
    public func detachNow(clearPicture: Bool = true) {
        onDetach?(clearPicture)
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

        func link(_ link: Link) async {
            screen?.notifyEvent(.open(link), sessionID: sessionID)
        }

        func audioStatus(_ status: AudioStatus) async {
            screen?.updateAudioStatus(status, sessionID: sessionID)
        }

        func micStatus(_ status: AudioStatus) async {
            screen?.updateMicStatus(status, sessionID: sessionID)
        }
    }
#endif
