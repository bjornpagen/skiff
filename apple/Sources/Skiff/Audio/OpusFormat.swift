import AudioToolbox
import SkiffWire

/// Failures reported by native Apple `AudioToolbox` Opus encoding or decoding.
public enum OpusCodecError: Error, Equatable, Sendable, CustomStringConvertible {
    case converterCreateFailed(OSStatus)
    case converterPropertyFailed(OSStatus)
    case conversionFailed(OSStatus)
    case invalidInputSampleCount(expected: Int, got: Int)
    case emptyOutput

    public var description: String {
        switch self {
        case .converterCreateFailed(let status):
            "AudioConverterNew(kAudioFormatOpus) failed (\(status))"
        case .converterPropertyFailed(let status):
            "AudioConverterSetProperty/GetProperty failed (\(status))"
        case .conversionFailed(let status):
            "AudioConverterFillComplexBuffer failed (\(status))"
        case .invalidInputSampleCount(let expected, let got):
            "expected \(expected) interleaved PCM samples, got \(got)"
        case .emptyOutput:
            "Opus converter produced 0 output bytes"
        }
    }
}

/// Shared 48 kHz Opus format constants and Core Audio stream descriptions.
public enum OpusFormat {
    public static let sampleRate: Double = 48_000
    public static let defaultMonoBitRate: UInt32 = 48_000
    public static let defaultStereoBitRate: UInt32 = 96_000

    static let needMoreDataStatus: OSStatus = 0x736B_6D64  // 'skmd'

    static func pcmASBD(channels: AudioChannels) -> AudioStreamBasicDescription {
        let ch = UInt32(channels.count)
        let bytesPerFrame = ch * UInt32(MemoryLayout<Float>.size)
        return AudioStreamBasicDescription(
            mSampleRate: sampleRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: bytesPerFrame,
            mFramesPerPacket: 1,
            mBytesPerFrame: bytesPerFrame,
            mChannelsPerFrame: ch,
            mBitsPerChannel: 32,
            mReserved: 0)
    }

    static func opusASBD(channels: AudioChannels, samples: AudioSamples)
        -> AudioStreamBasicDescription
    {
        AudioStreamBasicDescription(
            mSampleRate: sampleRate,
            mFormatID: kAudioFormatOpus,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: samples.count,
            mBytesPerFrame: 0,
            mChannelsPerFrame: UInt32(channels.count),
            mBitsPerChannel: 0,
            mReserved: 0)
    }
}

extension AudioChannels {
    /// Channel count (`1` for mono, `2` for stereo).
    public var count: Int {
        switch self {
        case .mono: 1
        case .stereo: 2
        }
    }
}
