import AudioToolbox
import Foundation
import SkiffWire

/// Native 48 kHz RFC 6716 Opus decoder backed by Apple's built-in `AudioToolbox` `kAudioFormatOpus`.
public final class OpusDecoder: @unchecked Sendable {
    public let channels: AudioChannels
    public let samples: AudioSamples

    private let converter: AudioConverterRef

    public init(
        channels: AudioChannels,
        samples: AudioSamples = .ms10
    ) throws(OpusCodecError) {
        self.channels = channels
        self.samples = samples

        var inputDesc = OpusFormat.opusASBD(channels: channels, samples: samples)
        var outputDesc = OpusFormat.pcmASBD(channels: channels)
        var created: AudioConverterRef?
        let status = AudioConverterNew(&inputDesc, &outputDesc, &created)
        guard status == noErr, let converter = created else {
            throw .converterCreateFailed(status)
        }
        self.converter = converter
    }

    deinit {
        AudioConverterDispose(converter)
    }

    /// Decodes one raw RFC 6716 Opus packet into interleaved Float32 PCM samples.
    public func decode(_ packet: Data) throws(OpusCodecError) -> [Float] {
        var pcm = [Float](repeating: 0, count: Int(samples.count) * channels.count)
        let frames = try decode(packet, into: &pcm)
        let sampleCount = frames * channels.count
        if sampleCount < pcm.count {
            pcm.removeSubrange(sampleCount...)
        }
        return pcm
    }

    /// Decodes one raw RFC 6716 Opus packet into a caller-supplied buffer, returning decoded frame count.
    public func decode(_ packet: Data, into pcm: inout [Float]) throws(OpusCodecError) -> Int {
        let needed = Int(samples.count) * channels.count
        if pcm.count < needed {
            pcm = [Float](repeating: 0, count: needed)
        }

        struct Context {
            let base: UnsafeRawPointer
            let byteSize: UInt32
            let channelCount: UInt32
            var packetDesc: AudioStreamPacketDescription
            var supplied: Bool
        }

        let chCount = UInt32(channels.count)
        var outputFrames = samples.count

        let status: OSStatus = packet.withUnsafeBytes { inRaw in
            guard let inBase = inRaw.baseAddress, !packet.isEmpty else {
                return kAudio_ParamError
            }
            var context = Context(
                base: inBase,
                byteSize: UInt32(packet.count),
                channelCount: chCount,
                packetDesc: AudioStreamPacketDescription(
                    mStartOffset: 0,
                    mVariableFramesInPacket: 0,
                    mDataByteSize: UInt32(packet.count)),
                supplied: false)

            let inputProc: AudioConverterComplexInputDataProc = {
                _, ioNumberDataPackets, ioData, outDataPacketDescription, inUserData in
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
                ioNumberDataPackets.pointee = 1
                ioData.pointee.mNumberBuffers = 1
                ioData.pointee.mBuffers.mNumberChannels = ctx.pointee.channelCount
                ioData.pointee.mBuffers.mDataByteSize = ctx.pointee.byteSize
                ioData.pointee.mBuffers.mData = UnsafeMutableRawPointer(mutating: ctx.pointee.base)
                if let outDesc = outDataPacketDescription {
                    outDesc.pointee = withUnsafeMutablePointer(to: &ctx.pointee.packetDesc) { $0 }
                }
                return noErr
            }

            let outByteSize = UInt32(needed * MemoryLayout<Float>.size)
            return pcm.withUnsafeMutableBytes { outRaw in
                var outList = AudioBufferList(
                    mNumberBuffers: 1,
                    mBuffers: AudioBuffer(
                        mNumberChannels: chCount,
                        mDataByteSize: outByteSize,
                        mData: outRaw.baseAddress))
                return withUnsafeMutablePointer(to: &context) { ctxPtr in
                    AudioConverterFillComplexBuffer(
                        converter,
                        inputProc,
                        ctxPtr,
                        &outputFrames,
                        &outList,
                        nil)
                }
            }
        }

        if status != noErr && status != OpusFormat.needMoreDataStatus {
            throw .conversionFailed(status)
        }
        return Int(outputFrames)
    }
}
