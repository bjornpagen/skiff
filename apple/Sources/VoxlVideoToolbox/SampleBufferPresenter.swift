@preconcurrency import AVFoundation
import CoreMedia
import CoreVideo
import Foundation
import Synchronization
import Voxl

/// Thread-safe off-main-thread presenter wrapping `AVSampleBufferVideoRenderer`
/// (grabbed once on `@MainActor` from `AVSampleBufferDisplayLayer.sampleBufferRenderer`).
///
/// Officially thread-safe on macOS 14+ and iOS 17+: enqueues decoded `CVImageBuffer` frames
/// directly from the decoder's worker context and notifies the main actor only when a session's
/// first frame arrives, the picture dimensions change, or diagnostics need per-frame updates.
public final class SampleBufferPresenter: @unchecked Sendable {
    public struct FrameNotice: Equatable, Sendable {
        public let desk: Desk
        public let isFirstFrame: Bool
        public let sizeChanged: Bool
        public let pipeUs: UInt32
    }

    private struct SendableSample: @unchecked Sendable {
        let buffer: CMSampleBuffer
    }

    private struct State: Sendable {
        var lastDesk: Desk?
        var hasPresentedInSession = false
        var alwaysNotify = false
        var lastSample: SendableSample?
    }

    private let renderer: AVSampleBufferVideoRenderer
    private let state = Mutex(State())
    private let onNotice: @Sendable (FrameNotice) -> Void

    /// Creates a presenter from a display layer's `sampleBufferRenderer`.
    /// Must be called on `@MainActor` when grabbing `layer.sampleBufferRenderer`.
    @MainActor
    public init(
        displayLayer: AVSampleBufferDisplayLayer,
        onNotice: @escaping @Sendable (FrameNotice) -> Void
    ) {
        self.renderer = displayLayer.sampleBufferRenderer
        self.onNotice = onNotice
    }

    /// Marks the start of a new session so its first picture notifies `@MainActor`.
    public func beginSession(alwaysNotify: Bool) {
        state.withLock {
            $0.hasPresentedInSession = false
            $0.alwaysNotify = alwaysNotify
        }
    }

    /// Enqueues a decoded `CVImageBuffer` directly onto `AVSampleBufferVideoRenderer` off the
    /// main thread, recovering automatically via `flush()` when required.
    public func present(_ picture: VideoToolboxAV1Decoder.Picture) throws(DecoderFault) {
        let image = picture.image
        let width = CVPixelBufferGetWidth(image)
        let height = CVPixelBufferGetHeight(image)
        let desk: Desk
        do throws(NotASize) {
            desk = try Desk(width: width, height: height)
        } catch {
            throw DecoderFault("a picture of \(width) x \(height) is no desktop's")
        }

        let sample = try Self.makeSampleBuffer(from: image)
        try enqueue(sample)
        let boxedSample = SendableSample(buffer: sample)

        let notice: FrameNotice? = state.withLock { state in
            let isFirst = !state.hasPresentedInSession
            let sizeChanged = state.lastDesk != desk
            state.hasPresentedInSession = true
            state.lastDesk = desk
            state.lastSample = boxedSample
            guard isFirst || sizeChanged || state.alwaysNotify else { return nil }
            return FrameNotice(
                desk: desk,
                isFirstFrame: isFirst,
                sizeChanged: sizeChanged,
                pipeUs: picture.pipeUs)
        }
        if let notice {
            onNotice(notice)
        }
    }

    /// Re-enqueues the last displayed frame after the system required a flush while backgrounded.
    public func restoreIfNeeded() {
        guard renderer.requiresFlushToResumeDecoding else { return }
        let sample = state.withLock { $0.lastSample?.buffer }
        guard let sample else { return }
        _ = try? enqueue(sample)
    }

    private func enqueue(_ sample: CMSampleBuffer) throws(DecoderFault) {
        if renderer.requiresFlushToResumeDecoding || renderer.status == .failed {
            renderer.flush()
        }
        renderer.enqueue(sample)
        if renderer.status == .failed, !renderer.requiresFlushToResumeDecoding {
            let why = renderer.error.map { "\($0)" } ?? "the layer gives no cause"
            throw DecoderFault("the display took no picture: \(why)")
        }
    }

    private static func makeSampleBuffer(from image: CVImageBuffer) throws(DecoderFault)
        -> CMSampleBuffer
    {
        let sample: CMSampleBuffer
        do {
            sample = try CMSampleBuffer(
                imageBuffer: image,
                formatDescription: try CMVideoFormatDescription(imageBuffer: image),
                sampleTiming: CMSampleTimingInfo(
                    duration: .invalid,
                    presentationTimeStamp: .invalid,
                    decodeTimeStamp: .invalid))
        } catch {
            throw DecoderFault("a picture could not be made a sample to show: \(error)")
        }
        guard
            let attachments = CMSampleBufferGetSampleAttachmentsArray(
                sample, createIfNecessary: true) as NSArray?,
            let dict = attachments.firstObject as? NSMutableDictionary
        else {
            throw DecoderFault("a picture's sample cannot be marked to show at once")
        }
        dict[kCMSampleAttachmentKey_DisplayImmediately] = true
        return sample
    }
}
