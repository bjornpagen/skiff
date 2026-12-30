@preconcurrency import AVFoundation
import CoreMedia
import CoreVideo
import Foundation
import Skiff
import Synchronization

/// Thread-safe off-main-thread presenter wrapping `AVSampleBufferVideoRenderer`
/// (grabbed once on `@MainActor` from `AVSampleBufferDisplayLayer.sampleBufferRenderer`).
///
/// Officially thread-safe on macOS 14+ and iOS 17+: enqueues decoded `CVImageBuffer` frames
/// directly from the decoder's worker context and notifies the main actor only when a session's
/// first frame arrives, the picture dimensions change, or diagnostics need per-frame updates.
public final class SampleBufferPresenter: @unchecked Sendable {
    public struct FrameNotice: Equatable, Sendable {
        public let sessionID: UInt64
        public let desk: Desk
        public let isFirstFrame: Bool
        public let sizeChanged: Bool
        public let pipeUs: UInt32

        public init(
            sessionID: UInt64,
            desk: Desk,
            isFirstFrame: Bool,
            sizeChanged: Bool,
            pipeUs: UInt32
        ) {
            self.sessionID = sessionID
            self.desk = desk
            self.isFirstFrame = isFirstFrame
            self.sizeChanged = sizeChanged
            self.pipeUs = pipeUs
        }
    }

    /// Explicit session-ID-tagged presentation lifecycle phase carrying `alwaysNotify` directly
    /// so no separate boolean can drift out of sync with the active session.
    public enum Phase: Equatable, Sendable {
        case idle
        case awaitingFirstFrame(sessionID: UInt64, alwaysNotify: Bool)
        case presenting(sessionID: UInt64, desk: Desk, alwaysNotify: Bool)

        public var sessionID: UInt64? {
            switch self {
            case .idle: nil
            case .awaitingFirstFrame(let id, _): id
            case .presenting(let id, _, _): id
            }
        }

        /// Transitions phase for a frame belonging to `sessionID`. Returns `nil` for stale frames
        /// from an inactive session and for steady-state frames when `alwaysNotify == false`.
        public mutating func present(
            sessionID: UInt64,
            desk: Desk,
            pipeUs: UInt32
        ) -> FrameNotice? {
            switch self {
            case .idle:
                return nil
            case .awaitingFirstFrame(let activeID, let alwaysNotify):
                guard activeID == sessionID else { return nil }
                self = .presenting(sessionID: activeID, desk: desk, alwaysNotify: alwaysNotify)
                return FrameNotice(
                    sessionID: activeID,
                    desk: desk,
                    isFirstFrame: true,
                    sizeChanged: true,
                    pipeUs: pipeUs)
            case .presenting(let activeID, let currentDesk, let alwaysNotify):
                guard activeID == sessionID else { return nil }
                let sizeChanged = currentDesk != desk
                if sizeChanged {
                    self = .presenting(sessionID: activeID, desk: desk, alwaysNotify: alwaysNotify)
                }
                guard sizeChanged || alwaysNotify else { return nil }
                return FrameNotice(
                    sessionID: activeID,
                    desk: desk,
                    isFirstFrame: false,
                    sizeChanged: sizeChanged,
                    pipeUs: pipeUs)
            }
        }
    }

    private struct SendableSample: @unchecked Sendable {
        let buffer: CMSampleBuffer
    }

    private struct FormatKey: Equatable, Sendable {
        let width: Int
        let height: Int
        let pixelFormat: OSType
    }

    private struct CachedFormat: @unchecked Sendable {
        let key: FormatKey
        let description: CMVideoFormatDescription
    }

    private struct State: Sendable {
        var phase: Phase = .idle
        var lastSample: SendableSample?
        var cachedFormat: CachedFormat?
    }

    private let renderer: AVSampleBufferVideoRenderer
    private let state = Mutex(State())
    private let onActivity: @Sendable () -> Void
    private let onNotice: @Sendable (FrameNotice) -> Void

    /// Creates a presenter from a display layer's `sampleBufferRenderer`.
    /// Must be called on `@MainActor` when grabbing `layer.sampleBufferRenderer`.
    @MainActor
    public init(
        displayLayer: AVSampleBufferDisplayLayer,
        onActivity: @escaping @Sendable () -> Void = {},
        onNotice: @escaping @Sendable (FrameNotice) -> Void
    ) {
        self.renderer = displayLayer.sampleBufferRenderer
        self.onActivity = onActivity
        self.onNotice = onNotice
    }

    /// Marks the start of a new session so its first picture notifies `@MainActor` and stale
    /// frames from any prior session are dropped.
    public func beginSession(id: UInt64, alwaysNotify: Bool) {
        state.withLock {
            $0.phase = .awaitingFirstFrame(sessionID: id, alwaysNotify: alwaysNotify)
        }
    }

    /// Marks `id` ended if it is still the active session, retaining `lastSample` so the dimmed
    /// backdrop can still be restored if the display layer flushes between sessions.
    public func endSession(id: UInt64) {
        state.withLock {
            if $0.phase.sessionID == id {
                $0.phase = .idle
            }
        }
    }

    /// Releases the retained `lastSample` pixel buffer and flushes the display layer (called
    /// when entering `.asleep` so IOSurface memory is freed while backgrounded/locked).
    public func clearLastSample() {
        state.withLock { state in
            state.lastSample = nil
            state.cachedFormat = nil
            renderer.flush(removingDisplayedImage: true, completionHandler: nil)
        }
    }

    /// Enqueues a decoded `CVImageBuffer` directly onto `AVSampleBufferVideoRenderer` off the
    /// main thread, serializing session verification, enqueue, and phase update so a prior
    /// session can never enqueue over a newer session.
    public func present(
        _ picture: VideoToolboxAV1Decoder.Picture,
        sessionID: UInt64
    ) throws(DecoderFault) {
        let image = picture.image
        let width = CVPixelBufferGetWidth(image)
        let height = CVPixelBufferGetHeight(image)
        let pixelFormat = CVPixelBufferGetPixelFormatType(image)
        let formatKey = FormatKey(width: width, height: height, pixelFormat: pixelFormat)

        let (isActive, cachedDesc): (Bool, CMVideoFormatDescription?) = state.withLock { state in
            guard state.phase.sessionID == sessionID else { return (false, nil) }
            let desc = state.cachedFormat?.key == formatKey ? state.cachedFormat?.description : nil
            return (true, desc)
        }
        guard isActive else { return }

        let desk: Desk
        do throws(NotASize) {
            desk = try Desk(width: width, height: height)
        } catch {
            throw DecoderFault("a picture of \(width) x \(height) is no desktop's")
        }

        let formatDesc: CMVideoFormatDescription
        if let cachedDesc {
            formatDesc = cachedDesc
        } else {
            do {
                formatDesc = try CMVideoFormatDescription(imageBuffer: image)
            } catch {
                throw DecoderFault("a picture's format could not be described: \(error)")
            }
        }

        let sample = try Self.makeSampleBuffer(from: image, formatDescription: formatDesc)
        let boxedSample = SendableSample(buffer: sample)
        let boxedFormat = CachedFormat(key: formatKey, description: formatDesc)

        let (accepted, notice): (Bool, FrameNotice?) = try state.withLock {
            state throws(DecoderFault) -> (Bool, FrameNotice?) in
            guard state.phase.sessionID == sessionID else { return (false, nil) }
            try enqueueLocked(sample)
            state.cachedFormat = boxedFormat
            state.lastSample = boxedSample
            let notice = state.phase.present(
                sessionID: sessionID,
                desk: desk,
                pipeUs: picture.pipeUs)
            return (true, notice)
        }
        if accepted {
            onActivity()
        }
        if let notice {
            onNotice(notice)
        }
    }

    /// Re-enqueues the last displayed frame after the system required a flush or failed the
    /// display layer while backgrounded or inactive.
    public func restoreIfNeeded() {
        guard needsFlush else { return }
        state.withLock { state in
            guard let sample = state.lastSample?.buffer else { return }
            _ = try? enqueueLocked(sample)
        }
    }

    public var needsFlush: Bool {
        renderer.requiresFlushToResumeDecoding || renderer.status == .failed
    }

    /// A display layer can stop showing an image without the decoder failing.
    /// Never replay the retained backdrop from a prior session as the new live image.
    public func restoreCurrentImage(sessionID: UInt64) throws(DecoderFault) {
        try state.withLock { state throws(DecoderFault) in
            guard case .presenting(let id, _, _) = state.phase, id == sessionID,
                let sample = state.lastSample?.buffer
            else { return }
            try enqueueLocked(sample)
        }
    }

    private func enqueueLocked(_ sample: CMSampleBuffer) throws(DecoderFault) {
        if needsFlush {
            renderer.flush()
        }
        renderer.enqueue(sample)
        if renderer.status == .failed, !renderer.requiresFlushToResumeDecoding {
            let why = renderer.error.map { "\($0)" } ?? "the layer gives no cause"
            throw DecoderFault("the display took no picture: \(why)")
        }
    }

    private static func makeSampleBuffer(
        from image: CVImageBuffer,
        formatDescription: CMVideoFormatDescription
    ) throws(DecoderFault) -> CMSampleBuffer {
        let sample: CMSampleBuffer
        do {
            sample = try CMSampleBuffer(
                imageBuffer: image,
                formatDescription: formatDescription,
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
