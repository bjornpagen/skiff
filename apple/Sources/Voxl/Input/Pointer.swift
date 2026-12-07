// The viewer's pointer, wheel and window, as the page has them (web/src/client/pointer.ts,
// web/src/client/resize.ts): where on the desktop the pointer is, which of the desktop's
// buttons a button is, a scroll in desktop pixels gathered over a frame, and the desktop's
// size the window asks for. Arithmetic is the page's, operation for operation, so each
// command is the text the page would send.

/// The nearest whole number, as JavaScript's `Math.round` has it: of two equally near, the
/// greater. The fraction of a number is exact, so the comparison is.
func roundHalfUp(_ x: Double) -> Double {
    let below = x.rounded(.down)
    return x - below >= 0.5 ? below + 1 : below
}

/// A number that is none: not finite, or not above zero where a size must be.
public struct NotASize: Error, Equatable, Sendable {}

/// The desktop as the pictures decoded show it: its size in pixels, the size of the
/// pictures. X's coordinates are 16-bit, so no side is over 32768.
public struct Desk: Equatable, Sendable {
    public let width: Int
    public let height: Int

    public static let most = 32768

    public init(width: Int, height: Int) throws(NotASize) {
        guard (1...Desk.most).contains(width), (1...Desk.most).contains(height) else {
            throw NotASize()
        }
        self.width = width
        self.height = height
    }
}

/// Where the desktop's picture is drawn in the viewer's window, in the window's own units
/// (points): its top left corner and its size, each finite, the size above zero.
public struct Surface: Equatable, Sendable {
    public let left: Double
    public let top: Double
    public let width: Double
    public let height: Double

    public init(left: Double, top: Double, width: Double, height: Double) throws(NotASize) {
        guard left.isFinite, top.isFinite, width.isFinite, height.isFinite, width > 0, height > 0
        else { throw NotASize() }
        self.left = left
        self.top = top
        self.width = width
        self.height = height
    }
}

/// A place in the viewer's window, in the window's own units: finite.
public struct Place: Equatable, Sendable {
    public let x: Double
    public let y: Double

    public init(x: Double, y: Double) throws(NotASize) {
        guard x.isFinite, y.isFinite else { throw NotASize() }
        self.x = x
        self.y = y
    }
}

extension PointerButton {
    /// The desktop's button for a pointer event's button as the page numbers them (a DOM
    /// `PointerEvent.button`: left, middle, right, back, forward), which a test holds to
    /// `BUTTONS` in web/src/client/pointer.ts; a button the desktop has no number for (a
    /// pen's eraser) is none.
    public static let byPageNumber: [Int: PointerButton] = [
        0: .left, 1: .middle, 2: .right, 3: .back, 4: .forward,
    ]
}

/// What a wheel's distance is counted in, and how many pixels one is (`deltaMode` in
/// web/src/client/pointer.ts: a line 40, a page 800).
public enum WheelUnit: Double, CaseIterable, Sendable {
    case pixel = 1
    case line = 40
    case page = 800
}

/// The viewer's pointer: each event is one step, and what it says to the daemon is what
/// the step returns, in order.
public struct Pointer: Sendable {
    /// Where the desktop was last told the pointer is.
    private var told: Told = .nowhere
    /// The scroll gathered since the last one sent, in desktop pixels.
    private var scroll: (dx: Double, dy: Double) = (0, 0)

    private enum Told: Equatable, Sendable {
        case nowhere
        case at(x: Int16, y: Int16)
    }

    public init() {}

    /// The desktop's pixel under `place` (`toDesk`): scaled by the surface, rounded, and
    /// held inside the desktop.
    static func desk(_ place: Place, on surface: Surface, of desk: Desk) -> (x: Int16, y: Int16) {
        let x = roundHalfUp(((place.x - surface.left) * Double(desk.width)) / surface.width)
        let y = roundHalfUp(((place.y - surface.top) * Double(desk.height)) / surface.height)
        // Inside the desktop, which fits X's coordinates.
        return (
            Int16(max(0, min(Double(desk.width - 1), x))),
            Int16(max(0, min(Double(desk.height - 1), y)))
        )
    }

    /// The pointer is at `place`: the desktop is told, if that is somewhere new.
    public mutating func move(to place: Place, on surface: Surface, of desk: Desk) -> [Command] {
        let (x, y) = Pointer.desk(place, on: surface, of: desk)
        guard told != .at(x: x, y: y) else { return [] }
        told = .at(x: x, y: y)
        return [.move(x: x, y: y)]
    }

    /// A button went down or came up at `place`: the desktop is told where, then which.
    public mutating func button(
        _ button: PointerButton, _ press: Press, at place: Place, on surface: Surface, of desk: Desk
    ) -> [Command] {
        move(to: place, on: surface, of: desk) + [.button(button, press)]
    }

    /// The pointer's gesture was taken away (the system's): everything held is let go.
    public func cancel() -> [Command] {
        [.releaseAll]
    }

    /// The wheel turned at `place`, by `dx` and `dy` of `unit`: the desktop is told where,
    /// and the scroll is gathered, in desktop pixels, for the frame's end (`frame`).
    public mutating func wheel(
        dx: Double, dy: Double, _ unit: WheelUnit, at place: Place, on surface: Surface,
        of desk: Desk
    ) -> [Command] {
        let moved = move(to: place, on: surface, of: desk)
        gather(dx: dx, dy: dy, unit, on: surface, of: desk)
        return moved
    }

    /// The wheel turned where the pointer is, by `dx` and `dy` of `unit`: the scroll is
    /// gathered, in desktop pixels, for the frame's end (`frame`).
    mutating func gather(
        dx: Double, dy: Double, _ unit: WheelUnit, on surface: Surface, of desk: Desk
    ) {
        let perPoint = unit.rawValue * (Double(desk.width) / surface.width)
        scroll.dx += dx * perPoint
        scroll.dy += dy * perPoint
    }

    /// A frame of the viewer's display ends: the scroll gathered is sent, once it is half
    /// a pixel either way. What the daemon reads no scroll of (a distance not finite, or
    /// past `Pixels.most`) is let go unsent.
    public mutating func frame() -> [Command] {
        // Not `magnitude < 0.5`: what is no number is not under it, and is let go.
        if abs(scroll.dx) < 0.5, abs(scroll.dy) < 0.5 { return [] }
        defer { scroll = (0, 0) }
        guard let dx = try? Pixels(scroll.dx), let dy = try? Pixels(scroll.dy) else { return [] }
        return [.scroll(dx: dx, dy: dy)]
    }
}

/// The viewer's window, in points. One that is hidden has no size.
public struct WindowSize: Equatable, Sendable {
    public var width: Double
    public var height: Double

    public init(width: Double, height: Double) {
        self.width = width
        self.height = height
    }
}

/// Dynamic resolution (web/src/client/resize.ts): the desktop a window wants, at the scale
/// the session's hello said, asked when it is a size and not the one asked last. The page
/// asks at its hello and, once a frame, when its window changed; how often a host asks is
/// the host's.
public struct DesktopSize: Sendable {
    private let scale: Double
    private var asked: Asked = .nothing

    private enum Asked: Equatable, Sendable {
        case nothing
        case size(width: UInt32, height: UInt32)
    }

    /// As the session's hello said the scale: desktop pixels per point.
    public init(scale: Double) {
        self.scale = scale
    }

    /// What the daemon is told for `window`: the size it wants, rounded, if both sides are
    /// above zero and it is not what was asked last. A side the daemon reads no size of
    /// (past a `u32`) asks nothing.
    public mutating func ask(for window: WindowSize) -> [Command] {
        let width = roundHalfUp(window.width * scale)
        let height = roundHalfUp(window.height * scale)
        guard width > 0, height > 0, let width = UInt32(exactly: width),
            let height = UInt32(exactly: height)
        else { return [] }
        guard asked != .size(width: width, height: height) else { return [] }
        asked = .size(width: width, height: height)
        return [.resize(width: width, height: height)]
    }
}
