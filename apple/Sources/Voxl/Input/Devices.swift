// The pointing devices a native viewer has, which the page reads as a browser's pointer
// events and a native viewer reads otherwise: a mouse or a trackpad, whose buttons arrive as
// a mask of those down, and fingers on the screen, which arrive as gestures the system
// recognised (a tap, a slide, two fingers moving). What each says to the daemon is the
// page's pointer's (`Pointer`), step for step.
//
// Fingers are direct touch at its least: the pointer is under the finger, a tap clicks, a
// slide drags with the left button, two fingers scroll, and two fingers tapping click the
// right button. The page's gestures (web/src/touch.ts) do more (a hold, a trackpad mode, a
// pinch that zooms the view, taps that land together), each by a time or a distance of its
// own; none of that is here, and what is a tap or a slide is the system's to say.

extension PointerButton {
    /// The desktop's button for a mouse's button by its number, as a mask of buttons has
    /// them (UIKit's `UIEvent.ButtonMask.button(_:)`: the primary is 1, the secondary 2).
    /// The numbers past 2 are USB's for a mouse's buttons as mice have them (the wheel's
    /// button, then back and forward), and no mouse has been tried.
    public static let byMouseNumber: [Int: PointerButton] = [
        1: .left, 2: .right, 3: .middle, 4: .back, 5: .forward,
    ]

    /// The buttons a mask says are down: the button numbered `n` is the mask's bit `n - 1`.
    /// A bit the desktop has no button for presses nothing.
    public static func down(inMask mask: Int) -> Set<PointerButton> {
        Set(byMouseNumber.filter { mask & (1 << ($0.key - 1)) != 0 }.values)
    }
}

/// A mouse or a trackpad: each of its events is where it is and which of its buttons are
/// down, and what it says to the daemon is what the step returns, in order.
public struct Mouse: Sendable {
    /// The buttons the desktop was told are down.
    private var down: Set<PointerButton> = []

    public init() {}

    /// The mouse is at `place` with `held` down: the desktop is told where, then each
    /// button that changed, those let go before those pressed, each in the buttons' order.
    public mutating func at(
        _ place: Place, holding held: Set<PointerButton>, _ pointer: inout Pointer,
        on surface: Surface, of desk: Desk
    ) -> [Command] {
        var says = pointer.move(to: place, on: surface, of: desk)
        for button in PointerButton.allCases where down.contains(button) && !held.contains(button) {
            says.append(.button(button, .up))
        }
        for button in PointerButton.allCases where held.contains(button) && !down.contains(button) {
            says.append(.button(button, .down))
        }
        down = held
        return says
    }

    /// The mouse's gesture was taken away (the system's): everything held is let go.
    public mutating func cancelled(_ pointer: Pointer) -> [Command] {
        down = []
        return pointer.cancel()
    }
}

extension Place {
    /// Where a finger that is here came down, having moved by `dx` and `dy` since.
    public func before(dx: Double, dy: Double) throws(NotASize) -> Place {
        try Place(x: x - dx, y: y - dy)
    }
}

extension Pointer {
    /// A tap at `place`: the desktop is told where, and `button` is clicked there.
    public mutating func tap(
        _ button: PointerButton, at place: Place, on surface: Surface, of desk: Desk
    ) -> [Command] {
        self.button(button, .down, at: place, on: surface, of: desk) + [.button(button, .up)]
    }

    /// A finger that came down at `start` slides, and is at `place`: the left button is
    /// pressed where it came down, and the pointer follows it. Its slide from then on is
    /// the pointer's moves (`move`), its lift the button's release there (`button`), and
    /// its gesture taken away a `cancel`.
    public mutating func slideBegan(
        from start: Place, to place: Place, on surface: Surface, of desk: Desk
    ) -> [Command] {
        button(.left, .down, at: start, on: surface, of: desk)
            + move(to: place, on: surface, of: desk)
    }

    /// Two fingers on the screen move what is on the desktop under `place` by `dx` and
    /// `dy`: the desktop is told the pointer is there, and scrolls the other way, so its
    /// content follows the fingers (`pan` in web/src/client/touch.ts). The scroll is sent
    /// as the page sends one at a frame's end, once it is half a pixel either way: the
    /// system reports a gesture once a frame of the display.
    public mutating func pan(
        dx: Double, dy: Double, at place: Place, on surface: Surface, of desk: Desk
    ) -> [Command] {
        wheel(dx: -dx, dy: -dy, .pixel, at: place, on: surface, of: desk) + frame()
    }

    /// Two fingers on a trackpad, or a mouse's wheel, move what is on the desktop by `dx`
    /// and `dy`, where the pointer is: the desktop scrolls the other way, as for `pan`,
    /// and is told of no place, since the mouse's moves told it where the pointer is.
    public mutating func scroll(
        dx: Double, dy: Double, on surface: Surface, of desk: Desk
    ) -> [Command] {
        gather(dx: -dx, dy: -dy, .pixel, on: surface, of: desk)
        return frame()
    }
}
