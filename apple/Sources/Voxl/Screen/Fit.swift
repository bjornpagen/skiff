// Where the desktop's picture is drawn in the viewer's window, and whether anybody can see
// it, as the page has them (`layout` in web/src/client/video.ts, `tellVideo` and the
// page's `visibilitychange` in web/src/client/main.ts). Arithmetic is the page's, operation
// for operation.

/// The desktop's picture, fitted to the viewer's window (`layout` in
/// web/src/client/video.ts): the largest that fits, its height a whole number of the
/// display's pixels, in the middle of the window (the page's body centres its surface).
public struct Fit: Equatable, Sendable {
    /// Where the picture is drawn, in the window's own units (points).
    public let surface: Surface
    /// Points on screen per desktop pixel (`app.view.scale`).
    public let scale: Double

    /// The fit of `desk` in `window`, on a display of `pixelsPerPoint`. A window or a
    /// display that is no size has none.
    public init(_ desk: Desk, in window: WindowSize, pixelsPerPoint: Double) throws(NotASize) {
        let (deskWidth, deskHeight) = (Double(desk.width), Double(desk.height))
        let fit = min(window.width / deskWidth, window.height / deskHeight)
        let deviceHeight = max(1, (fit * deskHeight * pixelsPerPoint).rounded(.down))
        let scale = deviceHeight / pixelsPerPoint / deskHeight
        let (width, height) = (deskWidth * scale, deskHeight * scale)
        surface = try Surface(
            left: (window.width - width) / 2, top: (window.height - height) / 2, width: width,
            height: height)
        self.scale = scale
    }
}

/// What can be seen of the viewer's screen.
public enum Sight: Equatable, Sendable {
    /// Nobody can see it: it is in no window, its app is in the background, or its window
    /// is no size. One that is hidden has no window.
    case hidden
    /// It is on screen, in a window of this size, both sides above zero: its picture is
    /// wanted (`tellVideo`).
    case shown(WindowSize)

    /// What can be seen of a screen of `size`: it is shown while it is in a window, its
    /// app is in the foreground, and both its sides are above zero.
    public init(inWindow: Bool, inForeground: Bool, size: WindowSize) {
        self = inWindow && inForeground && size.width > 0 && size.height > 0 ? .shown(size) : .hidden
    }

    /// What a session is told when what can be seen of its screen becomes `next`: once
    /// it is shown, its window, that the picture is wanted, and that the stream is to
    /// start over (a system may have taken a hidden screen's decoder, and the picture it
    /// was left with is no longer known to be the desktop's); a new window, while it
    /// stays shown; and, once it is hidden, that everything held is let go, as the page
    /// says when its document is hidden, and that the picture is not wanted.
    public func inputs(becoming next: Sight) -> [Input] {
        switch (self, next) {
        case (.hidden, .shown(let window)): [.window(window), .wantsVideo(true), .startOver]
        case (.shown(let old), .shown(let window)): old == window ? [] : [.window(window)]
        case (.shown, .hidden): [.say(.command(.releaseAll)), .wantsVideo(false)]
        case (.hidden, .hidden): []
        }
    }
}
