/// The desktop's picture fitted inside the viewer's window: aspect-preserving, centered,
/// with height snapped to whole display pixels.
public struct Fit: Equatable, Sendable {
    /// Where the picture is drawn, in window points.
    public let surface: Surface
    /// Window points per desktop picture pixel.
    public let scale: Double

    public init(_ desk: Desk, in window: WindowSize, pixelsPerPoint: Double) throws(NotASize) {
        guard pixelsPerPoint.isFinite, pixelsPerPoint > 0,
            window.width.isFinite, window.height.isFinite,
            window.width > 0, window.height > 0
        else { throw NotASize() }
        let (deskWidth, deskHeight) = (Double(desk.width), Double(desk.height))
        let fit = min(window.width / deskWidth, window.height / deskHeight)
        let deviceHeight = max(1, (fit * deskHeight * pixelsPerPoint).rounded(.down))
        let scale = deviceHeight / pixelsPerPoint / deskHeight
        let (width, height) = (deskWidth * scale, deskHeight * scale)
        surface = try Surface(
            left: (window.width - width) / 2,
            top: (window.height - height) / 2,
            width: width,
            height: height)
        self.scale = scale
    }
}
