// The desktop's cursor as a viewer draws it (`render` in web/src/client/cursor.ts): the
// stream's pictures have no cursor in them, and the viewer draws the cursor's image where
// its own pointer is, so the pointer moves with no stream between hand and eye.

extension Cursor.Image {
    /// The bounds of a drawn cursor's longer side, in points (`MIN_CURSOR_PX` and
    /// `MAX_CURSOR_PX` in web/src/client/cursor.ts, which a test reads that file to hold
    /// these to): 24 is the standard pointer's size, so a desktop drawn small keeps a
    /// pointer of the usual size.
    public static let drawnLeast = 24.0
    public static let drawnMost = 128.0

    /// A cursor's image as it is drawn: its size and its hot spot, in points.
    public struct Drawn: Equatable, Sendable {
        public let width: Double
        public let height: Double
        /// The point of the drawn image that is the pointer's place.
        public let hotX: Double
        public let hotY: Double
    }

    /// The image as drawn where a desktop pixel is `scale` points (`Fit.scale`): at the
    /// picture's scale, but its longer side never under `drawnLeast` nor over `drawnMost`,
    /// each side a whole number of points and at least one.
    public func drawn(atScale scale: Double) -> Drawn {
        let size = Double(max(width, height))
        let by = min(max(scale, Cursor.Image.drawnLeast / size), Cursor.Image.drawnMost / size)
        return Drawn(
            width: max(1, roundHalfUp(Double(width) * by)),
            height: max(1, roundHalfUp(Double(height) * by)),
            hotX: roundHalfUp(Double(hotX) * by), hotY: roundHalfUp(Double(hotY) * by))
    }
}
