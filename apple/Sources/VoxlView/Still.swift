// The picture a screen showed last, drawn where no session's screen is: behind what a host
// says of a session that ended, so the desktop stays where it was, dimmed as a screen dims
// a picture that is not live, until the next session's screen takes it over in the same
// place.
//
// It has run in the simulator only, on the pictures of a stand-in for the decoder.
#if canImport(UIKit)
    import AVFoundation
    import SwiftUI
    import UIKit
    import Voxl

    extension LastPicture {
        /// How much of a picture that is not live shows through: it is plainly the
        /// desktop, and plainly not lit.
        static let dimmed: Float = 0.45
    }

    /// A last picture, fitted into the view as a screen fits it, and dimmed.
    final class StillView: UIView {
        private let pictureLayer = AVSampleBufferDisplayLayer()
        private let last: LastPicture

        init(_ last: LastPicture) {
            self.last = last
            super.init(frame: .zero)
            backgroundColor = .black
            isUserInteractionEnabled = false
            pictureLayer.videoGravity = .resize
            pictureLayer.opacity = LastPicture.dimmed
            pictureLayer.isHidden = true
            layer.addSublayer(pictureLayer)
            switch last {
            case .none: break
            case .picture(let still): pictureLayer.sampleBufferRenderer.enqueue(still.sample)
            }
            registerForTraitChanges([UITraitDisplayScale.self]) {
                (view: StillView, _: UITraitCollection) in view.setNeedsLayout()
            }
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) {
            fatalError("a still is made with its picture")
        }

        override func layoutSubviews() {
            super.layoutSubviews()
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            defer { CATransaction.commit() }
            guard case .picture(let still) = last,
                let fit = try? Fit(
                    still.desk, in: WindowSize(width: bounds.width, height: bounds.height),
                    pixelsPerPoint: traitCollection.displayScale)
            else {
                pictureLayer.isHidden = true
                return
            }
            let surface = fit.surface
            pictureLayer.frame = CGRect(
                x: surface.left, y: surface.top, width: surface.width, height: surface.height)
            pictureLayer.isHidden = false
        }
    }

    /// The picture a session's screen showed last, in SwiftUI: black where there is none.
    public struct VoxlStill: UIViewRepresentable {
        private let last: LastPicture

        public init(_ last: LastPicture) {
            self.last = last
        }

        public func makeUIView(context: Context) -> UIView {
            StillView(last)
        }

        public func updateUIView(_ view: UIView, context: Context) {}
    }
#endif
