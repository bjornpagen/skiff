// The pointing devices a native viewer has, which the page reads as a browser's pointer
// events and a native viewer reads otherwise: a mouse or a trackpad, whose buttons arrive as
// a mask of those down, and fingers on the screen, which arrive as gestures the system
// recognised (a tap, a slide, two fingers moving). What each says to the daemon is the
// page's pointer's (`Pointer`), step for step.
//
// Fingers are direct touch at its least: the pointer is under the finger, and what each
// gesture does is one table (`FingerGesture`): a tap clicks, a hold (the system's long
// press) and two fingers tapping click the right button, a slide drags with the left button,
// and two fingers scroll. The page's gestures (web/src/touch.ts) do more (a trackpad mode, a
// pinch that zooms the view, taps that land together), each by a time or a distance of its
// own; none of that is here, and what is a tap, a hold or a slide is the system's to say,
// by its own times and distances.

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

/// A gesture of fingers on the screen, as the system recognises it, with what it does: the
/// one place that says what fingers mean to the desktop. A gesture that clicks is one the
/// system recognises where the fingers came down; one that drags or pans, one in which they
/// move.
public enum FingerGesture: Equatable, Sendable {
    /// Fingers recognised where they came down: `clicks` is clicked there.
    case press(fingers: Int, Press, clicks: PointerButton)
    /// Fingers that move before they are recognised as anything else.
    case slide(fingers: Int, Slide)

    /// How the system recognises fingers that stay where they came down.
    public enum Press: Sendable {
        /// They lift: a tap.
        case tap
        /// They are held, for as long as the system's long press: it is recognised while
        /// they are still down.
        case hold
    }

    /// What fingers that move do.
    public enum Slide: Equatable, Sendable {
        /// The button is pressed where the finger came down, the pointer follows it, and
        /// the button is let go where it lifts (`Pointer.slideBegan`).
        case drag(PointerButton)
        /// The desktop's content follows the fingers (`Pointer.pan`).
        case pan
    }

    /// Every gesture of fingers the screen hears, and what it does. A hold clicks what two
    /// fingers tapping click: the button a desktop opens its context menu with, under one
    /// finger. A finger that moves before its hold is recognised is a slide, and a hold
    /// recognised is no slide: the system recognises one gesture of a touch.
    public static let all: [FingerGesture] = [
        .press(fingers: 1, .tap, clicks: .left),
        .press(fingers: 1, .hold, clicks: .right),
        .slide(fingers: 1, .drag(.left)),
        .press(fingers: 2, .tap, clicks: .right),
        .slide(fingers: 2, .pan),
    ]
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

    /// A finger that came down at `start` slides, and is at `place`: `button` is pressed
    /// where it came down, and the pointer follows it. Its slide from then on is the
    /// pointer's moves (`move`), its lift the button's release there (`button`), and its
    /// gesture taken away a `cancel`.
    public mutating func slideBegan(
        _ button: PointerButton, from start: Place, to place: Place, on surface: Surface,
        of desk: Desk
    ) -> [Command] {
        self.button(button, .down, at: start, on: surface, of: desk)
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
