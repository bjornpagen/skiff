import CoreMedia
import CoreVideo
import Foundation
import Skiff
import SkiffWire
import Synchronization
import VideoToolbox

/// Hardware AV1 decoder backed by VideoToolbox (`VTDecompressionSession`).
///
/// Wraps `Frame.av1` bytes into a zero-copy `CMBlockBuffer` (skipping the 2-byte temporal
/// delimiter) and hands decoded `CVImageBuffer`s to `show` synchronously off the main thread.
public actor VideoToolboxAV1Decoder: VideoDecoder {
    public struct Picture: @unchecked Sendable {
        public let image: CVImageBuffer
        public let version: UInt32
        public let pipeUs: UInt32

        public init(image: CVImageBuffer, version: UInt32, pipeUs: UInt32) {
            self.image = image
            self.version = version
            self.pipeUs = pipeUs
        }
    }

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
                allocator: kCFAllocatorDefault,
                codecType: kCMVideoCodecType_AV1,
                width: Int32(configuration.width),
                height: Int32(configuration.height),
                extensions: extensions,
                formatDescriptionOut: &format)
            guard status == noErr, let format else {
                throw DecoderFault("the stream's format could not be described (\(status))")
            }
            self.format = format

            #if os(macOS)
                let specification =
                    [kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder: true]
                    as CFDictionary
            #else
                let specification =
                    [kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: true]
                    as CFDictionary
            #endif
            let imageBufferAttributes: [CFString: Any] = [
                kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
                kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary,
            ]
            var session: VTDecompressionSession?
            status = VTDecompressionSessionCreate(
                allocator: kCFAllocatorDefault,
                formatDescription: format,
                decoderSpecification: specification,
                imageBufferAttributes: imageBufferAttributes as CFDictionary,
                outputCallback: nil,
                decompressionSessionOut: &session)
            guard status == noErr, let session else {
                throw DecoderFault("VideoToolbox made no AV1 decoder (\(status))")
            }
            let realTimeStatus = VTSessionSetProperty(
                session,
                key: kVTDecompressionPropertyKey_RealTime,
                value: kCFBooleanTrue)
            guard realTimeStatus == noErr || realTimeStatus == kVTPropertyNotSupportedErr else {
                VTDecompressionSessionInvalidate(session)
                throw DecoderFault("VideoToolbox rejected real-time decode (\(realTimeStatus))")
            }
            self.session = session
        }

        deinit {
            VTDecompressionSessionInvalidate(session)
        }
    }

    private enum Out: @unchecked Sendable {
        case nothing
        case picture(CVImageBuffer)
        case failed(OSStatus)
    }

    private enum Made {
        case picture(CVImageBuffer)
        case invalid
    }

    private enum Decoding {
        case nothing
        case stream(Stream)
    }

    private var decoding = Decoding.nothing
    private let show: @Sendable (Picture) async throws(DecoderFault) -> Void

    public init(show: @escaping @Sendable (Picture) async throws(DecoderFault) -> Void) {
        self.show = show
    }

    public func configure(codec: Codec) async throws(DecoderFault) {
        #if !os(macOS)
            guard VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1) else {
                throw DecoderFault("this device cannot decode \(codec): it has no AV1 decoder")
            }
        #endif
        decoding = .nothing
    }

    public func decode(_ frame: Frame) async throws(DecoderFault) -> Decoded {
        let stream = try self.stream(for: frame)
        do throws(AV1.Fault) {
            try AV1.validateTemporalDelimiter(in: frame.av1)
        } catch {
            throw DecoderFault("a frame that is no temporal unit: \(error)")
        }

        let image: CVImageBuffer
        switch try Self.decodeSample(frame.av1, in: stream) {
        case .picture(let made):
            image = made
        case .invalid:
            decoding = .nothing
            switch frame.coding {
            case .delta:
                return .lost
            case .key:
                let fresh = try Stream(stream.configuration)
                decoding = .stream(fresh)
                switch try Self.decodeSample(frame.av1, in: fresh) {
                case .picture(let made):
                    image = made
                case .invalid:
                    throw DecoderFault(
                        "VideoToolbox took a session it had only just made (\(kVTInvalidSessionErr))")
                }
            }
        }

        try await show(Picture(image: image, version: frame.version, pipeUs: frame.pipeUs))
        return .shown
    }

    private static func decodeSample(_ temporalUnit: Data, in stream: Stream) throws(DecoderFault)
        -> Made
    {
        let delimiterLength = AV1.temporalDelimiter.count
        let sampleLength = temporalUnit.count - delimiterLength
        let block = try ZeroCopyBlockBuffer.make(from: temporalUnit, offset: delimiterLength)

        var buffer: CMSampleBuffer?
        var size = sampleLength
        var status = CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault,
            dataBuffer: block,
            formatDescription: stream.format,
            sampleCount: 1,
            sampleTimingEntryCount: 0,
            sampleTimingArray: nil,
            sampleSizeEntryCount: 1,
            sampleSizeArray: &size,
            sampleBufferOut: &buffer)
        guard status == noErr, let buffer else {
            throw DecoderFault("an update could not be made a sample (\(status))")
        }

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

        let came: Out = status == noErr ? out.withLock { $0 } : .failed(status)
        switch came {
        case .failed(kVTInvalidSessionErr),
            .failed(kVTVideoDecoderMalfunctionErr),
            .failed(kVTVideoDecoderReferenceMissingErr),
            .failed(kVTVideoDecoderBadDataErr):
            return .invalid
        case .failed(let code):
            throw DecoderFault("VideoToolbox could not decode a frame (\(code))")
        case .nothing:
            throw DecoderFault("VideoToolbox put out no picture for a frame")
        case .picture(let image):
            return .picture(image)
        }
    }

    private func stream(for frame: Frame) throws(DecoderFault) -> Stream {
        switch (frame.coding, decoding) {
        case (.delta, .stream(let stream)):
            return stream
        case (.delta, .nothing):
            throw DecoderFault("a delta before its keyframe")
        case (.key, let current):
            let configuration: AV1.Configuration
            do throws(AV1.Fault) {
                configuration = try AV1.configuration(ofKeyframe: frame.av1)
            } catch {
                throw DecoderFault("a keyframe with no sequence header to read: \(error)")
            }
            if case .stream(let stream) = current, stream.configuration == configuration {
                return stream
            }
            let fresh = try Stream(configuration)
            self.decoding = .stream(fresh)
            return fresh
        }
    }
}
