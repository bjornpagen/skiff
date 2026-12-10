import AudioToolbox
import Foundation
import SkiffWire

/// Native 48 kHz RFC 6716 Opus encoder backed by Apple's built-in `AudioToolbox` `kAudioFormatOpus`.
///
/// Works identically on macOS 14+ and iOS/iPadOS 17+ with zero third-party C dependencies.
public final class OpusEncoder: @unchecked Sendable {
    public let channels: AudioChannels
    public let samples: AudioSamples

    private let converter: AudioConverterRef
    private var outputBuffer: [UInt8]

    public init(
        channels: AudioChannels,
        samples: AudioSamples = .ms20,
        bitRate: UInt32? = nil
    ) throws(OpusCodecError) {
        self.channels = channels
        self.samples = samples

        var inputDesc = OpusFormat.pcmASBD(channels: channels)
        var outputDesc = OpusFormat.opusASBD(channels: channels, samples: samples)
        var created: AudioConverterRef?
        let createStatus = AudioConverterNew(&inputDesc, &outputDesc, &created)
        guard createStatus == noErr, let converter = created else {
            throw .converterCreateFailed(createStatus)
        }

        var rate =
            bitRate
            ?? (channels == .mono ? OpusFormat.defaultMonoBitRate : OpusFormat.defaultStereoBitRate)
        let rateStatus = AudioConverterSetProperty(
            converter,
            kAudioConverterEncodeBitRate,
            UInt32(MemoryLayout<UInt32>.size),
            &rate)
        if rateStatus != noErr {
            AudioConverterDispose(converter)
            throw .converterPropertyFailed(rateStatus)
        }

        var quality = UInt32(kAudioConverterQuality_High)
        _ = AudioConverterSetProperty(
            converter,
            kAudioConverterCodecQuality,
            UInt32(MemoryLayout<UInt32>.size),
            &quality)

        var maxPacketSize: UInt32 = 0
        var propSize = UInt32(MemoryLayout<UInt32>.size)
        let maxStatus = AudioConverterGetProperty(
            converter,
            kAudioConverterPropertyMaximumOutputPacketSize,
            &propSize,
            &maxPacketSize)
        let capacity =
            maxStatus == noErr && maxPacketSize > 0
            ? min(Int(maxPacketSize), AudioPacket.maxOpusBytes)
            : AudioPacket.maxOpusBytes

        self.converter = converter
        self.outputBuffer = [UInt8](repeating: 0, count: capacity)
    }

    deinit {
        AudioConverterDispose(converter)
    }

    /// Encodes one frame (`samples.count * channels.count` interleaved Float32 samples)
    /// into a raw RFC 6716 Opus packet.
    public func encode(interleavedPCM: [Float]) throws(OpusCodecError) -> Data {
        try interleavedPCM.withUnsafeBufferPointer { buffer throws(OpusCodecError) in
            try encode(interleavedPCM: buffer)
        }
    }

    public func encode(interleavedPCM: UnsafeBufferPointer<Float>) throws(OpusCodecError) -> Data {
        let expectedSamples = Int(samples.count) * channels.count
        guard interleavedPCM.count == expectedSamples else {
            throw .invalidInputSampleCount(expected: expectedSamples, got: interleavedPCM.count)
        }
        guard let inputBase = interleavedPCM.baseAddress else {
            throw .invalidInputSampleCount(expected: expectedSamples, got: 0)
        }

        struct Context {
            let base: UnsafePointer<Float>
            let byteSize: UInt32
            let frameCount: UInt32
            let channelCount: UInt32
            var supplied: Bool
        }

        var context = Context(
            base: inputBase,
            byteSize: UInt32(interleavedPCM.count * MemoryLayout<Float>.size),
            frameCount: samples.count,
            channelCount: UInt32(channels.count),
            supplied: false)

        let inputProc: AudioConverterComplexInputDataProc = {
            _, ioNumberDataPackets, ioData, _, inUserData in
            guard let userData = inUserData else {
                ioNumberDataPackets.pointee = 0
                return OpusFormat.needMoreDataStatus
            }
            let ctx = userData.assumingMemoryBound(to: Context.self)
            if ctx.pointee.supplied {
                ioNumberDataPackets.pointee = 0
                return OpusFormat.needMoreDataStatus
            }
            ctx.pointee.supplied = true
            ioNumberDataPackets.pointee = ctx.pointee.frameCount
            ioData.pointee.mNumberBuffers = 1
            ioData.pointee.mBuffers.mNumberChannels = ctx.pointee.channelCount
            ioData.pointee.mBuffers.mDataByteSize = ctx.pointee.byteSize
            ioData.pointee.mBuffers.mData = UnsafeMutableRawPointer(mutating: ctx.pointee.base)
            return noErr
        }

        var packetCount: UInt32 = 1
        var packetDesc = AudioStreamPacketDescription()
        let outByteCount = UInt32(outputBuffer.count)
        let chCount = UInt32(channels.count)

        let status: OSStatus = outputBuffer.withUnsafeMutableBytes { outRaw in
            var outList = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(
                    mNumberChannels: chCount,
                    mDataByteSize: outByteCount,
                    mData: outRaw.baseAddress))
            return withUnsafeMutablePointer(to: &context) { ctxPtr in
                AudioConverterFillComplexBuffer(
                    converter,
                    inputProc,
                    ctxPtr,
                    &packetCount,
                    &outList,
                    &packetDesc)
            }
        }

        if status != noErr && status != OpusFormat.needMoreDataStatus {
            throw .conversionFailed(status)
        }
        guard packetCount >= 1 else {
            throw .emptyOutput
        }
        let encodedLength = Int(packetDesc.mDataByteSize)
        guard encodedLength > 0 && encodedLength <= outputBuffer.count else {
            throw .emptyOutput
        }
        let start = Int(packetDesc.mStartOffset)
        return Data(outputBuffer[start..<(start + encodedLength)])
    }
}
