#if canImport(UIKit)
    import Foundation
    import Skiff
    import SkiffVideoToolbox
    import SkiffWire
    import SwiftUI
    import UIKit

    /// Single-lifetime UIKit controller owning one `ScreenView` across all reconnects.
    public final class SkiffViewController: UIViewController {
        public typealias Picture = VideoToolboxAV1Decoder.Picture
        public typealias Show = SessionAttachment.Show

        private let screen = ScreenView()

        public init() {
            super.init(nibName: nil, bundle: nil)
        }

        @available(*, unavailable)
        public required init?(coder: NSCoder) {
            fatalError("SkiffViewController is constructed programmatically")
        }

        public override func loadView() {
            view = screen
        }

        /// Attaches a session to the lifetime screen (no-op if `attachment.id` is already active).
        public func attach(_ attachment: SessionAttachment) {
            screen.attach(attachment)
        }

        /// Detaches the current session, keeping the last picture dimmed on
        /// `AVSampleBufferDisplayLayer` unless `clearPicture` is true (e.g. entering `.asleep`).
        public func detach(clearPicture: Bool = false) {
            screen.detach(clearPicture: clearPicture)
        }

        /// Explicitly closes the active session with `End.closed`.
        public func close() {
            screen.close()
        }

        /// Immediately pushes `text` (or reads `UIPasteboard.general` when nil) as `Up.selection`
        /// on the active session.
        public func pushClipboardText(_ text: String? = nil) {
            screen.pushClipboardText(text)
        }

        /// Immediately pushes lossless PNG bytes as `Up.selection(image/png)` on the active
        /// session.
        public func pushClipboardPNG(_ pngData: Data) {
            screen.pushClipboardPNG(pngData)
        }

        /// Optional local interceptor for Apple Pencil Double-Tap over the desktop screen.
        public var onPencilDoubleTap: (@MainActor () -> Bool)? {
            get { screen.onPencilDoubleTap }
            set { screen.onPencilDoubleTap = newValue }
        }

        /// Applies updated desktop audio / microphone preferences from Settings live.
        public func applyAudioPreferences(audioEnabled: Bool, micEnabled: Bool) {
            screen.configureAudioPreferences(
                audioEnabled: audioEnabled,
                micEnabled: micEnabled,
                liveSync: true)
        }
    }

    /// SwiftUI wrapper for the single-lifetime `SkiffViewController`.
    ///
    /// Pass `session: SessionAttachment?`: when non-nil, attaches that session to the single
    /// `ScreenView`; when nil (reconnecting or stuck), detaches and keeps the last displayed
    /// frame dimmed natively on `AVSampleBufferDisplayLayer`. Pass `controller:` to support
    /// synchronous background teardown before `endBackgroundTask` and instant clipboard handoff.
    public struct SkiffScreen: UIViewControllerRepresentable {
        private let session: SessionAttachment?
        private let controller: SkiffScreenController?

        public init(
            session: SessionAttachment?,
            controller: SkiffScreenController? = nil
        ) {
            self.session = session
            self.controller = controller
        }

        public func makeUIViewController(context: Context) -> SkiffViewController {
            let vc = SkiffViewController()
            bindController(to: vc)
            if let session {
                vc.attach(session)
            }
            return vc
        }

        public func updateUIViewController(_ vc: SkiffViewController, context: Context) {
            bindController(to: vc)
            if let session {
                vc.attach(session)
            } else {
                vc.detach()
            }
        }

        public static func dismantleUIViewController(
            _ vc: SkiffViewController, coordinator: Void
        ) {
            vc.close()
        }

        private func bindController(to vc: SkiffViewController) {
            controller?.onDetach = { [weak vc] clearPicture in
                vc?.detach(clearPicture: clearPicture)
            }
            controller?.onSyncClipboard = { [weak vc] text in
                vc?.pushClipboardText(text)
            }
            controller?.onSyncClipboardPNG = { [weak vc] pngData in
                vc?.pushClipboardPNG(pngData)
            }
            controller?.onAudioPreferences = { [weak vc] audioEnabled, micEnabled in
                vc?.applyAudioPreferences(audioEnabled: audioEnabled, micEnabled: micEnabled)
            }
            vc.onPencilDoubleTap = { [weak controller] in
                controller?.onPencilDoubleTap?() ?? false
            }
        }
    }
#endif
