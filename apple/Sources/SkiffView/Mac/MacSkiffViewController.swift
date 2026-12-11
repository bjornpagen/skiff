#if canImport(AppKit) && !canImport(UIKit)
    import AppKit
    import Foundation
    import Skiff
    import SkiffVideoToolbox
    import SkiffWire
    import SwiftUI

    /// Single-lifetime macOS AppKit controller owning one `MacScreenView` across all reconnects.
    public final class SkiffViewController: NSViewController {
        public typealias Picture = VideoToolboxAV1Decoder.Picture
        public typealias Show = SessionAttachment.Show

        private let screen = MacScreenView(frame: .zero)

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

        /// Detaches the current session, keeping the last picture dimmed unless `clearPicture` is true.
        public func detach(clearPicture: Bool = false) {
            screen.detach(clearPicture: clearPicture)
        }

        /// Explicitly closes the active session with `End.closed`.
        public func close() {
            screen.close()
        }

        /// Toggles desktop Opus playback (`Up.audio`).
        public func setAudioEnabled(_ enabled: Bool) {
            screen.setAudioEnabled(enabled)
        }

        /// Toggles microphone capture (`Up.mic` / `Up.micPacket`).
        public func setMicEnabled(_ enabled: Bool) {
            screen.setMicEnabled(enabled)
        }

        /// Atomically delivers UTF-8 text directly into the target desktop window via
        /// `Up.deliver`, bypassing `NSPasteboard` (`target == nil` delivers to the focused window).
        @discardableResult
        public func deliverText(_ text: String, submit: Bool, target: UInt64? = nil) -> Bool {
            screen.deliverText(text, submit: submit, target: target)
        }

        /// Atomically delivers PNG bytes directly into the target desktop window via
        /// `Up.deliver`, bypassing `NSPasteboard` (`target == nil` delivers to the focused window).
        @discardableResult
        public func deliverPNG(_ pngData: Data, submit: Bool, target: UInt64? = nil) -> Bool {
            screen.deliverPNG(pngData, submit: submit, target: target)
        }
    }

    /// SwiftUI wrapper for the single-lifetime macOS `SkiffViewController`.
    public struct SkiffScreen: NSViewControllerRepresentable {
        private let session: SessionAttachment?
        private let controller: SkiffScreenController?

        public init(
            session: SessionAttachment?,
            controller: SkiffScreenController? = nil
        ) {
            self.session = session
            self.controller = controller
        }

        public func makeNSViewController(context: Context) -> SkiffViewController {
            let vc = SkiffViewController()
            bindController(to: vc)
            if let session {
                vc.attach(session)
            }
            return vc
        }

        public func updateNSViewController(_ vc: SkiffViewController, context: Context) {
            bindController(to: vc)
            if let session {
                vc.attach(session)
            } else {
                vc.detach()
            }
        }

        public static func dismantleNSViewController(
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
                vc?.setAudioEnabled(audioEnabled)
                vc?.setMicEnabled(micEnabled)
            }
        }
    }
#endif
