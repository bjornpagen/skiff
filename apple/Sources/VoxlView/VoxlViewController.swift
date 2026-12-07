// The screen as a host app shows it: a view controller, and the same for SwiftUI. Given a
// transport, it runs one session and shows it; the host learns the session's end, and
// closes it by closing the screen or letting it go.
//
// What of it has run, in the simulator and on a device, and what has not, is in
// ScreenView.swift.
#if canImport(UIKit)
    import SwiftUI
    import UIKit
    import Voxl
    import VoxlVideoToolbox

    /// A voxl session's screen: the desktop's picture, drawn as it is decoded, and the
    /// keyboard, mouse or trackpad and fingers of whoever looks at it.
    ///
    /// The session begins as the controller is made and runs over `transport` until it
    /// ends: the daemon's side ended it, something of it broke, or the host closed it
    /// (`close`, or letting the controller go). `onEnd` is then called, once, on the main
    /// actor, with why (`End`; `End.closed` is the host's own close). A session is not
    /// begun again: another session is another controller.
    ///
    /// The picture is wanted while the controller's view is in a window of a scene in the
    /// foreground, and the desktop is asked to be the size of the view, at the scale the
    /// session's hello says. The screen draws no status of its own: before the first
    /// picture, and where the picture does not cover the view, it is black; after the
    /// session's end it shows the last picture. It asks for no sound and plays none.
    ///
    /// The host app's Info.plist needs `UIApplicationSupportsIndirectInputEvents` set to
    /// `YES`: without it a mouse's or trackpad's clicks arrive as a finger's, and its
    /// buttons other than the first do nothing.
    public final class VoxlViewController: UIViewController {
        /// A decoded picture, as a decoder hands it to the screen.
        public typealias Picture = VideoToolboxAV1Decoder.Picture
        /// Where a decoder's pictures go: the screen, which shows each at once. A picture
        /// the screen cannot show is a fault, for the decoder to end the session with.
        public typealias Show = @Sendable (Picture) async throws(DecoderFault) -> Void

        private let screen: ScreenView

        /// A session over `transport`, decoded by this device's AV1 decoder
        /// (`VideoToolboxAV1Decoder`): on a device that has none the session ends at its
        /// hello, for that cause.
        public convenience init(
            transport: any Transport, onEnd: @escaping @MainActor (End) -> Void
        ) {
            self.init(
                transport: transport, decoder: { VideoToolboxAV1Decoder(show: $0) }, onEnd: onEnd)
        }

        /// A session over `transport`, decoded by a decoder of the host's making, which
        /// hands each picture it decodes to the `Show` it is made with.
        public init(
            transport: any Transport, decoder: (@escaping Show) -> any VideoDecoder,
            onEnd: @escaping @MainActor (End) -> Void
        ) {
            screen = ScreenView(transport: transport, decoder: decoder, onEnd: onEnd)
            super.init(nibName: nil, bundle: nil)
        }

        @available(*, unavailable)
        public required init?(coder: NSCoder) {
            fatalError("a screen is made with its transport")
        }

        public override func loadView() {
            view = screen
        }

        /// Closes the session: `onEnd` is told `End.closed`, unless the session had ended.
        public func close() {
            screen.close()
        }
    }

    /// A voxl session's screen in SwiftUI: `VoxlViewController`, made once for the view's
    /// identity and closed when the view goes. The session is the view's: one with another
    /// identity (`id`) is another session, and a new `transport` given to the same view
    /// begins none.
    public struct VoxlScreen: UIViewControllerRepresentable {
        private let transport: any Transport
        private let decoder: (@escaping VoxlViewController.Show) -> any VideoDecoder
        private let onEnd: @MainActor (End) -> Void

        /// A session over `transport`, decoded by this device's AV1 decoder; `onEnd` is
        /// told why it ended, once.
        public init(transport: any Transport, onEnd: @escaping @MainActor (End) -> Void) {
            self.init(
                transport: transport, decoder: { VideoToolboxAV1Decoder(show: $0) }, onEnd: onEnd)
        }

        /// A session over `transport`, decoded by a decoder of the host's making.
        public init(
            transport: any Transport,
            decoder: @escaping (@escaping VoxlViewController.Show) -> any VideoDecoder,
            onEnd: @escaping @MainActor (End) -> Void
        ) {
            self.transport = transport
            self.decoder = decoder
            self.onEnd = onEnd
        }

        public func makeUIViewController(context: Context) -> VoxlViewController {
            VoxlViewController(transport: transport, decoder: decoder, onEnd: onEnd)
        }

        public func updateUIViewController(_ controller: VoxlViewController, context: Context) {}

        public static func dismantleUIViewController(
            _ controller: VoxlViewController, coordinator: Void
        ) {
            controller.close()
        }
    }
#endif
