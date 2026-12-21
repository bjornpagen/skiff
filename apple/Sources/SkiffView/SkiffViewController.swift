import Foundation
#if canImport(CoreGraphics)
    import CoreGraphics
#endif

/// The safe area is in the container's coordinates. A split desktop or an already
/// inset host may cover only part of the window. Leave the bottom edge to the
/// screen's keyboard layout guide, which extends to the bottom when hidden.
func desktopFrame(in bounds: CGRect, safeArea: CGRect) -> CGRect {
    let visible = bounds.intersection(safeArea)
    guard !visible.isEmpty else { return .zero }
    return CGRect(
        x: visible.minX, y: visible.minY, width: visible.width, height: bounds.maxY - visible.minY)
}

#if canImport(UIKit)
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
            let container = UIView()
            container.backgroundColor = .black
            screen.clipsToBounds = true
            container.addSubview(screen)
            view = container
        }

        public override func viewWillLayoutSubviews() {
            super.viewWillLayoutSubviews()
            // SwiftUI can ignore the safe area. Use this screen's own window,
            // including when the drawer leaves the desktop only part of it.
            var safe = view.bounds.inset(by: view.safeAreaInsets)
            if let window = view.window {
                let windowSafe = window.bounds.inset(by: window.safeAreaInsets)
                safe = safe.intersection(view.convert(windowSafe, from: window))
            }
            // Keep DisplayWish, pointer coordinates and the live or dimmed
            // picture in the same local coordinate space.
            screen.frame = desktopFrame(in: view.bounds, safeArea: safe)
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
