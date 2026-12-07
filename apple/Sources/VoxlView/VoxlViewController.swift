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
    /// The session begins the first time the controller's view is seen (in a window of a
    /// scene in the foreground, with a size), since that window is what the desktop's size
    /// is asked from, and runs over `transport` until it ends: the daemon's side ended it,
    /// something of it broke, or the host closed it (`close`, or letting the controller
    /// go). `onEnd` is then called, once, on the main actor, with why (`End`; `End.closed`
    /// is the host's own close) and the picture the screen showed last. A session is not
    /// begun again: another session is another controller, which may be handed that
    /// picture (`last`) to show, dimmed, until its own first one comes.
    ///
    /// The picture is wanted while the view is seen, and the desktop is asked to be the
    /// size of the view, at the scale the session's hello says. A screen that was hidden
    /// and is seen again asks for the stream from a keyframe, and its picture is dimmed
    /// from the moment it is hidden until that keyframe is shown: a picture drawn at full
    /// light is the desktop's now. `onLive` is called each time a picture comes to a
    /// screen that had none or a dimmed one. With no picture at all the screen says what
    /// it waits for, in words on the system's glass; where the picture does not cover the
    /// view it is black. It asks for no sound and plays none.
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
        /// hello, for that cause. `onTold` is told what the session says for the app
        /// (`Told`).
        public convenience init(
            transport: any Transport, last: LastPicture = .none, diagnostics: Diagnostics = .off,
            pace: Pace = .full,
            onLive: @escaping @MainActor () -> Void = {},
            onTold: @escaping @MainActor (Told) -> Void = { _ in },
            onEnd: @escaping @MainActor (End, LastPicture) -> Void
        ) {
            self.init(
                transport: transport, last: last, diagnostics: diagnostics, pace: pace,
                decoder: { VideoToolboxAV1Decoder(show: $0) }, onLive: onLive, onTold: onTold,
                onEnd: onEnd)
        }

        /// A session over `transport`, decoded by a decoder of the host's making, which
        /// hands each picture it decodes to the `Show` it is made with. The decoder is made
        /// as the session begins.
        public init(
            transport: any Transport, last: LastPicture = .none, diagnostics: Diagnostics = .off,
            pace: Pace = .full,
            decoder: @escaping (@escaping Show) -> any VideoDecoder,
            onLive: @escaping @MainActor () -> Void = {},
            onTold: @escaping @MainActor (Told) -> Void = { _ in },
            onEnd: @escaping @MainActor (End, LastPicture) -> Void
        ) {
            screen = ScreenView(
                transport: transport, last: last, diagnostics: diagnostics, pace: pace,
                decoder: decoder, onLive: onLive, onTold: onTold, onEnd: onEnd)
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
        private let last: LastPicture
        private let diagnostics: Diagnostics
        private let pace: Pace
        private let decoder: (@escaping VoxlViewController.Show) -> any VideoDecoder
        private let onLive: @MainActor () -> Void
        private let onTold: @MainActor (Told) -> Void
        private let onEnd: @MainActor (End, LastPicture) -> Void

        /// A session over `transport`, decoded by this device's AV1 decoder. `last` is
        /// shown, dimmed, until the session's first picture comes; `diagnostics` is what
        /// the screen measures of itself and draws in a corner, which is nothing unless
        /// asked; `pace` is whether the screen asks the display for its highest rate
        /// while it is seen (`Pace`); `onLive` is told each
        /// time a picture comes to a screen that had none or a dimmed one; `onTold` what the
        /// session says for the app (`Told`); `onEnd` is told why the session ended, once,
        /// with the picture it showed last.
        public init(
            transport: any Transport, last: LastPicture = .none, diagnostics: Diagnostics = .off,
            pace: Pace = .full,
            onLive: @escaping @MainActor () -> Void = {},
            onTold: @escaping @MainActor (Told) -> Void = { _ in },
            onEnd: @escaping @MainActor (End, LastPicture) -> Void
        ) {
            self.init(
                transport: transport, last: last, diagnostics: diagnostics, pace: pace,
                decoder: { VideoToolboxAV1Decoder(show: $0) }, onLive: onLive, onTold: onTold,
                onEnd: onEnd)
        }

        /// A session over `transport`, decoded by a decoder of the host's making.
        public init(
            transport: any Transport, last: LastPicture = .none, diagnostics: Diagnostics = .off,
            pace: Pace = .full,
            decoder: @escaping (@escaping VoxlViewController.Show) -> any VideoDecoder,
            onLive: @escaping @MainActor () -> Void = {},
            onTold: @escaping @MainActor (Told) -> Void = { _ in },
            onEnd: @escaping @MainActor (End, LastPicture) -> Void
        ) {
            self.transport = transport
            self.last = last
            self.diagnostics = diagnostics
            self.pace = pace
            self.decoder = decoder
            self.onLive = onLive
            self.onTold = onTold
            self.onEnd = onEnd
        }

        public func makeUIViewController(context: Context) -> VoxlViewController {
            VoxlViewController(
                transport: transport, last: last, diagnostics: diagnostics, pace: pace,
                decoder: decoder, onLive: onLive, onTold: onTold, onEnd: onEnd)
        }

        public func updateUIViewController(_ controller: VoxlViewController, context: Context) {}

        public static func dismantleUIViewController(
            _ controller: VoxlViewController, coordinator: Void
        ) {
            controller.close()
        }
    }
#endif
