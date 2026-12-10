import Foundation
import SkiffWire

#if canImport(CoreGraphics)
    import CoreGraphics
#endif

extension CursorImage {
    /// Minimum and maximum drawn cursor longer side in points.
    public static let drawnLeast = 24.0
    public static let drawnMost = 128.0

    /// Drawn cursor dimensions and hot spot in window points.
    public struct Drawn: Equatable, Sendable {
        public let width: Double
        public let height: Double
        public let hotX: Double
        public let hotY: Double
    }

    /// Computes drawn cursor geometry scaled to `scale` points per picture pixel,
    /// clamped to `[drawnLeast, drawnMost]` on the longer edge.
    public func drawn(atScale scale: Double) -> Drawn {
        let size = Double(max(width, height))
        let by = min(max(scale, Self.drawnLeast / size), Self.drawnMost / size)
        return Drawn(
            width: max(1, roundHalfUp(Double(width) * by)),
            height: max(1, roundHalfUp(Double(height) * by)),
            hotX: roundHalfUp(Double(hotX) * by),
            hotY: roundHalfUp(Double(hotY) * by))
    }

    #if canImport(CoreGraphics)
        /// Wraps premultiplied BGRA8 `bgra` pixels directly into a `CGImage` with zero
        /// pixel-format conversion (native CoreGraphics 32BGRA little-endian premultiplied).
        public func cgImage() -> CGImage? {
            guard let provider = CGDataProvider(data: bgra as CFData) else { return nil }
            let bitmapInfo = CGBitmapInfo(
                rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue
                    | CGBitmapInfo.byteOrder32Little.rawValue)
            return CGImage(
                width: Int(width),
                height: Int(height),
                bitsPerComponent: 8,
                bitsPerPixel: 32,
                bytesPerRow: Int(width) * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: bitmapInfo,
                provider: provider,
                decode: nil,
                shouldInterpolate: true,
                intent: .defaultIntent)
        }
    #endif
}
