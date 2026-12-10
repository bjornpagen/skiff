import SkiffWire

/// Direct-touch finger gestures recognized by UIKit and translated into `Pointer` actions.
public enum FingerGesture: Equatable, Hashable, Sendable {
    case press(fingers: Int, Press, clicks: Button)
    case slide(fingers: Int, Slide)

    public enum Press: Equatable, Hashable, Sendable {
        case tap
        case hold
    }

    public enum Slide: Equatable, Hashable, Sendable {
        case drag(Button)
        case pan
    }

    /// Complete closed roster of direct-touch gestures on the screen.
    public static let all: [FingerGesture] = [
        .press(fingers: 1, .tap, clicks: .primary),
        .press(fingers: 1, .hold, clicks: .secondary),
        .slide(fingers: 1, .drag(.primary)),
        .press(fingers: 2, .tap, clicks: .secondary),
        .slide(fingers: 2, .pan),
        .press(fingers: 3, .tap, clicks: .tertiary),
    ]
}
