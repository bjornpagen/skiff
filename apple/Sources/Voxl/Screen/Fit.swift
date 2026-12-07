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
    /// Nobody can see it: it is in no window, or its app is in the background. One that is
    /// hidden has no size.
    case hidden
    /// It is on screen, in a window of this size.
    case shown(WindowSize)

    /// What can be seen of a screen of `size`: it is shown while it is in a window, and its
    /// app is in the foreground.
    public init(inWindow: Bool, inForeground: Bool, size: WindowSize) {
        self = inWindow && inForeground ? .shown(size) : .hidden
    }

    /// The window, as a session is told it.
    public var window: WindowSize {
        switch self {
        case .hidden: WindowSize(width: 0, height: 0)
        case .shown(let window): window
        }
    }

    /// Whether the picture is wanted (`tellVideo`): somebody can see it, in a window with
    /// both sides above zero.
    public var wantsVideo: Bool {
        switch self {
        case .hidden: false
        case .shown(let window): window.width > 0 && window.height > 0
        }
    }

    /// What a session is told when what can be seen of its screen becomes `next`: the
    /// window, if it is a new one; whether the picture is wanted, if that changed; and,
    /// once the screen is hidden, that everything held is let go, as the page says when its
    /// document is hidden.
    public func inputs(becoming next: Sight) -> [Input] {
        var inputs: [Input] = []
        switch (self, next) {
        case (.hidden, .shown(let window)): inputs.append(.window(window))
        case (.shown(let old), .shown(let window)):
            if old != window { inputs.append(.window(window)) }
        case (.shown, .hidden): inputs.append(.say(.command(.releaseAll)))
        case (.hidden, .hidden): break
        }
        if wantsVideo != next.wantsVideo { inputs.append(.wantsVideo(next.wantsVideo)) }
        return inputs
    }
}
