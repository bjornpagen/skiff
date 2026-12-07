import Foundation
import CoreMedia
import CoreVideo
import Synchronization
import VideoToolbox
import Voxl

/// The session's video decoder on VideoToolbox's AV1 decoder: each update is decoded by a
/// `VTDecompressionSession` made for the stream its keyframe begins, and its picture handed
/// to `show`.
///
/// **What has run, and what has not.** On 2026-12-07 the smoke app (`apple/Smoke`) played
/// the package's recording through this decoder on an iPad Pro 13-inch (M5): six AV1
/// streams (64 x 64 and 640 x 360 av01.0.04M.08, 1280 x 720 av01.0.08M.08, 1920 x 1080
/// av01.0.09M.08, 3024 x 1898 and 3840 x 2160 av01.0.13M.08), a keyframe and a delta each,
/// and all twelve pictures were decoded and shown. That is all it has decoded. It has not
/// run in a live session, on a stream longer than two pictures, or on one whose size
/// changes on the way; and on no other device. The Mac it was written on (an M2 Max) has
/// no AV1 decoder in VideoToolbox (`VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1)` is
/// false there, and making a session for AV1 returns -12906), and neither has the
/// simulator on it. What it is built from is tested: the stream's configuration and its
/// `av1C` (`AV1` in Voxl) are held to streams the daemon's encoder coded and the record its
/// recorder wrote.
///
/// There is no other decoder behind it and no software one: a device that cannot decode the
/// session's codec ends the session at the stream's first update, for that cause.
///
/// A stream is its keyframe's sequence header: the session is made at the first keyframe and
/// kept while the keyframes that follow say the same, and made again when one says otherwise
/// (the desktop changed size). Decoding is asked synchronously, so an update's picture is
/// out when `decode` returns, which is when the daemon is told the update was taken.
///
/// **A session the system took.** The system invalidates an app's decompression sessions
/// when the app leaves the front, and a session so taken answers `kVTInvalidSessionErr`
/// (-12903) from then on: on 2026-12-07 that ended a live session on an iPad as its app
/// came back. It is no fault of the stream's. A keyframe is decoded again in a session made
/// anew; a delta has nothing to be decoded against there, and is said to be lost
/// (`Decoded.lost`), which makes the session ask for the stream again from a keyframe. Only
/// a session invalid as soon as it is made is a fault. This path has compiled and never
/// run: no Mac this was written on has the decoder, and neither has its simulator.
public actor VideoToolboxAV1Decoder: VideoDecoder {
    /// A decoded picture, with the update it is of.
    public struct Picture: @unchecked Sendable {
        /// The picture, in the decoder's own pixel format.
        public let image: CVImageBuffer
        /// The update's name in the stream.
        public let version: Version
        /// How long the update was in the daemon's pipe.
        public let pipe: PipeTime

        public init(image: CVImageBuffer, version: Version, pipe: PipeTime) {
            self.image = image
            self.version = version
            self.pipe = pipe
        }
    }

    /// A stream being decoded: its configuration, and the session made for it.
    private final class Stream {
        let configuration: AV1.Configuration
        let format: CMVideoFormatDescription
        let session: VTDecompressionSession

        init(_ configuration: AV1.Configuration) throws(DecoderFault) {
            self.configuration = configuration
            let atoms = ["av1C": Data(configuration.record)] as CFDictionary
            let extensions =
                [kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms: atoms]
                as CFDictionary
            var format: CMVideoFormatDescription?
            var status = CMVideoFormatDescriptionCreate(
                allocator: kCFAllocatorDefault, codecType: kCMVideoCodecType_AV1,
                width: Int32(configuration.width), height: Int32(configuration.height),
                extensions: extensions, formatDescriptionOut: &format)
            guard status == noErr, let format else {
                throw DecoderFault("the stream's format could not be described (\(status))")
            }
            self.format = format
            // The hardware's decoder or none.
            let specification =
                [kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: true]
                as CFDictionary
            var session: VTDecompressionSession?
            status = VTDecompressionSessionCreate(
                allocator: kCFAllocatorDefault, formatDescription: format,
                decoderSpecification: specification, imageBufferAttributes: nil,
                outputCallback: nil, decompressionSessionOut: &session)
            guard status == noErr, let session else {
                throw DecoderFault("VideoToolbox made no AV1 decoder (\(status))")
            }
            self.session = session
        }

        deinit {
            VTDecompressionSessionInvalidate(session)
        }
    }

    /// What decoding one sample came to.
    private enum Out: @unchecked Sendable {
        case nothing
        case picture(CVImageBuffer)
        case failed(OSStatus)
    }

    /// What a session made of one update.
    private enum Made {
        case picture(CVImageBuffer)
        /// The system took the session: it decodes nothing more.
        case invalid
    }

    private enum Decoding {
        /// No keyframe has come.
        case nothing
        case stream(Stream)
    }

    private var decoding = Decoding.nothing
    private let show: @Sendable (Picture) async throws(DecoderFault) -> Void

    /// A decoder whose pictures go to `show`, each awaited before the next update is taken.
    /// A picture that cannot be shown is a fault of the decoder's, and ends the session as
    /// one it could not decode does.
    public init(show: @escaping @Sendable (Picture) async throws(DecoderFault) -> Void) {
        self.show = show
    }

    public func begin(codec: String) async throws(DecoderFault) {
        guard codec.hasPrefix("av01.") else {
            throw DecoderFault("the codec \(codec) is not AV1")
        }
        guard VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1) else {
            throw DecoderFault("this device cannot decode \(codec): it has no AV1 decoder")
        }
        // A stream that starts is decoded in a session of its own.
        decoding = .nothing
    }

    public func decode(_ update: VideoUpdate) async throws(DecoderFault) -> Decoded {
        let stream = try self.stream(for: update)
        let sample: ArraySlice<UInt8>
        do throws(AV1.Fault) { sample = try AV1.sample(of: update.picture) } catch {
            throw DecoderFault("an update that is no temporal unit: \(error)")
        }
        let image: CVImageBuffer
        switch try VideoToolboxAV1Decoder.picture(of: sample, in: stream) {
        case .picture(let made): image = made
        case .invalid:
            decoding = .nothing
            switch update.coding {
            case .delta: return .lost
            case .key:
                let fresh = try Stream(stream.configuration)
                decoding = .stream(fresh)
                switch try VideoToolboxAV1Decoder.picture(of: sample, in: fresh) {
                case .picture(let made): image = made
                case .invalid:
                    throw DecoderFault(
                        "VideoToolbox took a session it had only just made (\(kVTInvalidSessionErr))")
                }
            }
        }
        try await show(Picture(image: image, version: update.version, pipe: update.pipe))
        return .shown
    }

    /// One update's sample decoded in a stream's session: its picture, or that the system
    /// took the session.
    private static func picture(
        of sample: ArraySlice<UInt8>, in stream: Stream
    ) throws(DecoderFault) -> Made {

        var block: CMBlockBuffer?
        var status = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault, memoryBlock: nil, blockLength: sample.count,
            blockAllocator: kCFAllocatorDefault, customBlockSource: nil, offsetToData: 0,
            dataLength: sample.count, flags: 0, blockBufferOut: &block)
        guard status == noErr, let block else {
            throw DecoderFault("no memory for an update (\(status))")
        }
        status = sample.withUnsafeBytes { bytes in
            // An update's picture is never empty, and neither is what follows its delimiter
            // in a unit a decoder can decode: an empty one is copied as nothing.
            guard let base = bytes.baseAddress else { return noErr }
            return CMBlockBufferReplaceDataBytes(
                with: base, blockBuffer: block, offsetIntoDestination: 0, dataLength: bytes.count)
        }
        guard status == noErr else {
            throw DecoderFault("an update could not be copied (\(status))")
        }
        var buffer: CMSampleBuffer?
        var size = sample.count
        status = CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault, dataBuffer: block, formatDescription: stream.format,
            sampleCount: 1, sampleTimingEntryCount: 0, sampleTimingArray: nil,
            sampleSizeEntryCount: 1, sampleSizeArray: &size, sampleBufferOut: &buffer)
        guard status == noErr, let buffer else {
            throw DecoderFault("an update could not be made a sample (\(status))")
        }

        // No flags: the decoder is not asked to decode asynchronously, so the picture is
        // out before this returns.
        let out = Mutex(Out.nothing)
        status = VTDecompressionSessionDecodeFrame(
            stream.session, sampleBuffer: buffer, flags: [], infoFlagsOut: nil
        ) { status, _, image, _, _ in
            out.withLock { out in
                if status != noErr {
                    out = .failed(status)
                } else if let image {
                    out = .picture(image)
                }
            }
        }
        // The session says it was taken as the call returns, or as its one output.
        let came: Out = status == noErr ? out.withLock { $0 } : .failed(status)
        switch came {
        case .failed(kVTInvalidSessionErr): return .invalid
        case .failed(let status):
            throw DecoderFault("VideoToolbox could not decode an update (\(status))")
        case .nothing:
            throw DecoderFault("VideoToolbox put out no picture for an update")
        case .picture(let image): return .picture(image)
        }
    }

    /// The stream `update` is of: its keyframe's, made if it is not the one being decoded.
    private func stream(for update: VideoUpdate) throws(DecoderFault) -> Stream {
        switch (update.coding, decoding) {
        case (.delta, .stream(let stream)): return stream
        case (.delta, .nothing): throw DecoderFault("a delta before its keyframe")
        case (.key, let decoding):
            let configuration: AV1.Configuration
            do throws(AV1.Fault) {
                configuration = try AV1.configuration(ofKeyframe: update.picture)
            } catch {
                throw DecoderFault("a keyframe with no sequence header to read: \(error)")
            }
            if case .stream(let stream) = decoding, stream.configuration == configuration {
                return stream
            }
            let stream = try Stream(configuration)
            self.decoding = .stream(stream)
            return stream
        }
    }
}
