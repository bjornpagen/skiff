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

        /// Atomically delivers UTF-8 text directly into the target desktop window via
        /// `Up.deliver`, bypassing the viewer's system clipboard (`target == nil` delivers to the
        /// focused window).
        @discardableResult
        public func deliverText(_ text: String, submit: Bool, target: UInt64? = nil) -> Bool {
            screen.deliverText(text, submit: submit, target: target)
        }

        /// Atomically delivers PNG bytes directly into the target desktop window via
        /// `Up.deliver`, bypassing the viewer's system clipboard (`target == nil` delivers to the
        /// focused window).
        @discardableResult
        public func deliverPNG(_ pngData: Data, submit: Bool, target: UInt64? = nil) -> Bool {
            screen.deliverPNG(pngData, submit: submit, target: target)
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
    /// synchronous background teardown before `endBackgroundTask` and atomic content delivery.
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
            controller?.onDeliverText = { [weak vc] text, submit, target in
                vc?.deliverText(text, submit: submit, target: target) ?? false
            }
            controller?.onDeliverPNG = { [weak vc] pngData, submit, target in
                vc?.deliverPNG(pngData, submit: submit, target: target) ?? false
            }
            controller?.onAudioPreferences = { [weak vc] audioEnabled, micEnabled in
                vc?.applyAudioPreferences(audioEnabled: audioEnabled, micEnabled: micEnabled)
            }
        }
    }
#endif
