#if canImport(UIKit)
    import SwiftUI
    import UIKit
    import Voxl
    import VoxlVideoToolbox
    import VoxlWire

    /// Single-lifetime UIKit controller owning one `ScreenView` across all reconnects.
    public final class VoxlViewController: UIViewController {
        public typealias Picture = VideoToolboxAV1Decoder.Picture
        public typealias Show = SessionAttachment.Show

        private let screen = ScreenView()

        public init() {
            super.init(nibName: nil, bundle: nil)
        }

        @available(*, unavailable)
        public required init?(coder: NSCoder) {
            fatalError("VoxlViewController is constructed programmatically")
        }

        public override func loadView() {
            view = screen
        }

        /// Attaches a session to the lifetime screen (no-op if `attachment.id` is already active).
        public func attach(_ attachment: SessionAttachment) {
            screen.attach(attachment)
        }

        /// Detaches the current session, keeping the last picture dimmed on `AVSampleBufferDisplayLayer`.
        public func detach() {
            screen.detach()
        }

        /// Explicitly closes the active session with `End.closed`.
        public func close() {
            screen.close()
        }
    }

    /// SwiftUI wrapper for the single-lifetime `VoxlViewController`.
    ///
    /// Pass `session: SessionAttachment?`: when non-nil, attaches that session to the single
    /// `ScreenView`; when nil (reconnecting or stuck), detaches and keeps the last displayed
    /// frame dimmed natively on `AVSampleBufferDisplayLayer`.
    public struct VoxlScreen: UIViewControllerRepresentable {
        private let session: SessionAttachment?

        public init(session: SessionAttachment?) {
            self.session = session
        }

        public func makeUIViewController(context: Context) -> VoxlViewController {
            let controller = VoxlViewController()
            if let session {
                controller.attach(session)
            }
            return controller
        }

        public func updateUIViewController(_ controller: VoxlViewController, context: Context) {
            if let session {
                controller.attach(session)
            } else {
                controller.detach()
            }
        }

        public static func dismantleUIViewController(
            _ controller: VoxlViewController, coordinator: Void
        ) {
            controller.close()
        }
    }
#endif
