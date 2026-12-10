import SkiffWire

/// Rounds to the nearest integer, breaking half ties upward (matching JS `Math.round`).
public func roundHalfUp(_ x: Double) -> Double {
    let below = x.rounded(.down)
    return x - below >= 0.5 ? below + 1 : below
}

/// A dimension or coordinate that is not finite or not positive where required.
public struct NotASize: Error, Equatable, Sendable {
    public init() {}
}

/// The remote desktop's decoded picture dimensions in physical pixels (`1...DisplayWish.maxSide`).
public struct Desk: Equatable, Hashable, Sendable {
    public static let maxSide = Int(DisplayWish.maxSide)

    public let width: Int
    public let height: Int

    public init(width: Int, height: Int) throws(NotASize) {
        guard (1...Desk.maxSide).contains(width), (1...Desk.maxSide).contains(height) else {
            throw NotASize()
        }
        self.width = width
        self.height = height
    }
}

/// Where the desktop's picture is drawn in the viewer's window, in points.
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

/// A finite coordinate in the viewer's window, in points.
public struct Place: Equatable, Sendable {
    public let x: Double
    public let y: Double

    public init(x: Double, y: Double) throws(NotASize) {
        guard x.isFinite, y.isFinite else { throw NotASize() }
        self.x = x
        self.y = y
    }

    /// The initial touch-down location given a current point and gesture translation.
    public func before(dx: Double, dy: Double) throws(NotASize) -> Place {
        try Place(x: x - dx, y: y - dy)
    }
}

/// The viewer's window bounds in points.
public struct WindowSize: Equatable, Sendable {
    public var width: Double
    public var height: Double

    public init(width: Double, height: Double) {
        self.width = width
        self.height = height
    }
}
