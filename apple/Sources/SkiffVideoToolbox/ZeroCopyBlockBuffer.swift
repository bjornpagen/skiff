import CoreMedia
import Foundation
import Skiff

/// Wraps a `Data` buffer directly into a `CMBlockBuffer` starting at `offset` with zero
/// payload copy, retaining the underlying `NSData` until CoreMedia releases the block buffer.
public enum ZeroCopyBlockBuffer {
    public static func make(from data: Data, offset: Int) throws(DecoderFault) -> CMBlockBuffer {
        guard offset >= 0 && offset < data.count else {
            throw DecoderFault("empty AV1 sample after stripping \(offset)-byte prefix")
        }
        let boxed = data as NSData
        let totalLength = boxed.length
        let sampleLength = totalLength - offset
        guard sampleLength > 0 else {
            throw DecoderFault("empty AV1 sample after stripping \(offset)-byte prefix")
        }

        let retained = Unmanaged.passRetained(boxed)
        var blockSource = CMBlockBufferCustomBlockSource(
            version: kCMBlockBufferCustomBlockSourceVersion,
            AllocateBlock: nil,
            FreeBlock: { refCon, _, _ in
                guard let refCon else { return }
                Unmanaged<NSData>.fromOpaque(refCon).release()
            },
            refCon: retained.toOpaque())

        var block: CMBlockBuffer?
        let status = CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault,
            memoryBlock: UnsafeMutableRawPointer(mutating: boxed.bytes),
            blockLength: totalLength,
            blockAllocator: nil,
            customBlockSource: &blockSource,
            offsetToData: offset,
            dataLength: sampleLength,
            flags: 0,
            blockBufferOut: &block)

        guard status == noErr, let block else {
            retained.release()
            throw DecoderFault("CMBlockBufferCreateWithMemoryBlock failed (\(status))")
        }
        return block
    }
}
