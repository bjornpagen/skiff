import Skiff

/// A quiet desktop need not produce another frame. Re-present the retained image once
/// when the layer loses a picture it had already made ready. Initial buffering is
/// different from losing an image. The next ready edge re-arms recovery.
enum DisplayRecovery: Equatable {
    case awaitingFirstImage
    case ready
    case lostWhileInactive
    case restoring

    mutating func shouldReplay(ready: Bool, visible: Bool, needsFlush: Bool = false) -> Bool {
        if ready && !needsFlush {
            self = .ready
            return false
        }
        guard self != .restoring, self != .awaitingFirstImage || needsFlush else { return false }
        self = visible ? .restoring : .lostWhileInactive
        return visible
    }
}

extension Sight {
    /// UIKit temporarily offers no usable layout during keyboard, split-view and
    /// orientation changes. Only leaving the window or scene ends an existing watch.
    func updatingViewport(
        inWindow: Bool, activity: SceneActivity, size: WindowSize, scale: Double
    ) -> Sight {
        let next = updated(inWindow: inWindow, activity: activity, size: size, scale: scale)
        if inWindow, activity == .foregroundActive, next == .hidden { return self }
        return next
    }
}
