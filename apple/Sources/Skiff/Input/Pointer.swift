import SkiffWire

extension Button {
    /// Decodes a UIKit/HID button mask (`UIEvent.ButtonMask.rawValue`) into `Button`s:
    /// bit 0 = primary, bit 1 = secondary, bit 2 = tertiary, bit 3 = back, bit 4 = forward.
    public static func down(inMouseMask mask: Int) -> Set<Button> {
        var buttons: Set<Button> = []
        if mask & (1 << 0) != 0 { buttons.insert(.primary) }
        if mask & (1 << 1) != 0 { buttons.insert(.secondary) }
        if mask & (1 << 2) != 0 { buttons.insert(.tertiary) }
        if mask & (1 << 3) != 0 { buttons.insert(.back) }
        if mask & (1 << 4) != 0 { buttons.insert(.forward) }
        return buttons
    }
}

/// Unified pointer model for all 5 viewer input paths:
/// indirect mouse/trackpad buttons, hover, continuous & discrete scroll,
/// direct finger gestures, and Apple Pencil.
///
/// Maintains ONE `heldButtons` set so concurrent sources can never violate the daemon's
/// strict `InputState` button balance, and maps all coordinates into 1/256th picture pixels.
public struct Pointer: Sendable {
    public static let discretePointsPerDetent: Double = 20.0

    public private(set) var heldButtons: Set<Button> = []
    private var lastPoint: Point?
    private var scrollRemainderX: Double = 0
    private var scrollRemainderY: Double = 0
    private var pendingContinuousScrollBegan = false
    private var discreteRemainderX: Double = 0
    private var discreteRemainderY: Double = 0

    public init() {}

    /// Maps a point in window coordinates onto 1/256th picture-pixel coordinates, clamped
    /// inside `[0, desk * 256 - 1]`.
    public static func point(for place: Place, on surface: Surface, of desk: Desk) -> Point {
        let maxX = Double(min(Int(Point.max), desk.width * 256 - 1))
        let maxY = Double(min(Int(Point.max), desk.height * 256 - 1))
        let scaledX = ((place.x - surface.left) * Double(desk.width) / surface.width) * 256.0
        let scaledY = ((place.y - surface.top) * Double(desk.height) / surface.height) * 256.0
        let x = UInt32(max(0, min(maxX, roundHalfUp(scaledX))))
        let y = UInt32(max(0, min(maxY, roundHalfUp(scaledY))))
        do throws(ProtocolError) {
            return try Point(x: x, y: y)
        } catch {
            preconditionFailure("clamped Point(\(x), \(y)) cannot fail: \(error)")
        }
    }

    /// Moves the pointer to `place`, emitting a frame only when the 1/256th-pixel position changes.
    public mutating func move(to place: Place, on surface: Surface, of desk: Desk) -> [Up] {
        guard let at = movedPoint(for: place, on: surface, of: desk),
            let frame = try? PointerFrame(at: at)
        else { return [] }
        return [.pointer(frame)]
    }

    /// Updates indirect mouse/trackpad location and held button set atomically.
    public mutating func mouse(
        at place: Place,
        holding target: Set<Button>,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        let at = movedPoint(for: place, on: surface, of: desk)
        let changes = reconcileButtons(to: target)
        guard let frame = try? PointerFrame(at: at, buttons: changes) else { return [] }
        return [.pointer(frame)]
    }

    /// Performs a complete click (press frame followed by release frame) at `place`.
    public mutating func click(
        _ button: Button,
        at place: Place,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        press(button, at: place, on: surface, of: desk)
            + release(button, at: place, on: surface, of: desk)
    }

    /// Presses `button` at `place`. If `button` was already held by another input path,
    /// releases it cleanly first so the daemon never sees a double-press.
    public mutating func press(
        _ button: Button,
        at place: Place,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        var ups: [Up] = []
        if heldButtons.contains(button) {
            heldButtons.remove(button)
            if let releaseFrame = try? PointerFrame(
                buttons: [ButtonChange(button: button, state: .released)])
            {
                ups.append(.pointer(releaseFrame))
            }
        }
        let at = movedPoint(for: place, on: surface, of: desk)
        heldButtons.insert(button)
        if let pressFrame = try? PointerFrame(
            at: at, buttons: [ButtonChange(button: button, state: .pressed)])
        {
            ups.append(.pointer(pressFrame))
        }
        return ups
    }

    /// Releases `button` at `place`. Emits a release only if `button` is currently held.
    public mutating func release(
        _ button: Button,
        at place: Place,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        let at = movedPoint(for: place, on: surface, of: desk)
        var changes: [ButtonChange] = []
        if heldButtons.remove(button) != nil {
            changes.append(ButtonChange(button: button, state: .released))
        }
        guard let frame = try? PointerFrame(at: at, buttons: changes) else { return [] }
        return [.pointer(frame)]
    }

    /// Starts a direct-touch drag: presses `button` at the translation-corrected `start` anchor,
    /// then moves to `current` if it differs.
    public mutating func slideBegan(
        _ button: Button,
        from start: Place,
        to current: Place,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        press(button, at: start, on: surface, of: desk)
            + move(to: current, on: surface, of: desk)
    }

    /// Apple Pencil contact down -> primary button press via the unified held-button model.
    public mutating func pencilBegan(at place: Place, on surface: Surface, of desk: Desk) -> [Up] {
        press(.primary, at: place, on: surface, of: desk)
    }

    /// Apple Pencil drag -> motion via the unified model.
    public mutating func pencilMoved(to place: Place, on surface: Surface, of desk: Desk) -> [Up] {
        move(to: place, on: surface, of: desk)
    }

    /// Apple Pencil lift -> primary button release via the unified model.
    public mutating func pencilEnded(at place: Place, on surface: Surface, of desk: Desk) -> [Up] {
        release(.primary, at: place, on: surface, of: desk)
    }

    /// Emits a continuous pixel-surface scroll (`ContinuousScroll` in 1/256th picture pixels).
    ///
    /// `dx` and `dy` are in window points with positive scrolling content down and right
    /// (so callers negate pan/trackpad gesture translation when content follows fingers).
    public mutating func continuousScroll(
        dx: Double,
        dy: Double,
        phase: ScrollPhase?,
        at place: Place?,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        let at = place.flatMap { movedPoint(for: $0, on: surface, of: desk) }
        let isTerminal = phase == .ended || phase == .cancelled

        let scaledX: Double
        let scaledY: Double
        if dx.isFinite && dy.isFinite {
            let perPointX = (Double(desk.width) / surface.width) * 256.0
            let perPointY = (Double(desk.height) / surface.height) * 256.0
            scaledX = scrollRemainderX + dx * perPointX
            scaledY = scrollRemainderY + dy * perPointY
        } else {
            scaledX = 0
            scaledY = 0
        }

        let intX = Int32(
            max(Double(ContinuousScroll.min), min(Double(ContinuousScroll.max), scaledX.rounded(.towardZero))))
        let intY = Int32(
            max(Double(ContinuousScroll.min), min(Double(ContinuousScroll.max), scaledY.rounded(.towardZero))))

        if isTerminal {
            scrollRemainderX = 0
            scrollRemainderY = 0
        } else {
            scrollRemainderX = scaledX - Double(intX)
            scrollRemainderY = scaledY - Double(intY)
        }

        let effectivePhase: ScrollPhase?
        if phase == .began {
            if intX == 0 && intY == 0 {
                pendingContinuousScrollBegan = true
                guard let at, let frame = try? PointerFrame(at: at) else { return [] }
                return [.pointer(frame)]
            }
            pendingContinuousScrollBegan = false
            effectivePhase = .began
        } else if isTerminal {
            if pendingContinuousScrollBegan {
                pendingContinuousScrollBegan = false
                guard let at, let frame = try? PointerFrame(at: at) else { return [] }
                return [.pointer(frame)]
            }
            effectivePhase = phase
        } else if pendingContinuousScrollBegan {
            if intX == 0 && intY == 0 {
                guard let at, let frame = try? PointerFrame(at: at) else { return [] }
                return [.pointer(frame)]
            }
            pendingContinuousScrollBegan = false
            effectivePhase = .began
        } else {
            effectivePhase = phase
        }

        let scroll: Scroll? =
            (try? ContinuousScroll(dx: intX, dy: intY, phase: effectivePhase)).map(Scroll.continuous)
        guard let frame = try? PointerFrame(at: at, scroll: scroll) else { return [] }
        return [.pointer(frame)]
    }

    /// Emits a discrete wheel scroll (`DiscreteScroll` in 1/120th detent units).
    public mutating func discreteScroll(
        dx120: Int32,
        dy120: Int32,
        at place: Place?,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        let at = place.flatMap { movedPoint(for: $0, on: surface, of: desk) }
        let clampedX = max(DiscreteScroll.min, min(DiscreteScroll.max, dx120))
        let clampedY = max(DiscreteScroll.min, min(DiscreteScroll.max, dy120))
        let scroll: Scroll? =
            (try? DiscreteScroll(dx120: clampedX, dy120: clampedY)).map(Scroll.discrete)
        guard let frame = try? PointerFrame(at: at, scroll: scroll) else { return [] }
        return [.pointer(frame)]
    }

    /// Accumulates fractional point deltas from discrete mouse wheels into exact 1/120th detent
    /// units (`DiscreteScroll`), preventing tiny sub-point deltas from spiking to a full 120 detent.
    public mutating func discreteScrollPoints(
        dx: Double,
        dy: Double,
        ended: Bool = false,
        at place: Place?,
        on surface: Surface,
        of desk: Desk
    ) -> [Up] {
        let scaledX = dx.isFinite ? discreteRemainderX + (dx / Self.discretePointsPerDetent) * 120.0 : 0
        let scaledY = dy.isFinite ? discreteRemainderY + (dy / Self.discretePointsPerDetent) * 120.0 : 0
        let intX = Int32(
            max(Double(DiscreteScroll.min), min(Double(DiscreteScroll.max), scaledX.rounded(.towardZero))))
        let intY = Int32(
            max(Double(DiscreteScroll.min), min(Double(DiscreteScroll.max), scaledY.rounded(.towardZero))))
        if ended {
            discreteRemainderX = 0
            discreteRemainderY = 0
        } else {
            discreteRemainderX = scaledX - Double(intX)
            discreteRemainderY = scaledY - Double(intY)
        }
        guard intX != 0 || intY != 0 else { return [] }
        return discreteScroll(dx120: intX, dy120: intY, at: place, on: surface, of: desk)
    }

    /// Releases all currently held buttons without sending `Leave` (preserves held keyboard keys).
    public mutating func releaseAllButtons() -> [Up] {
        scrollRemainderX = 0
        scrollRemainderY = 0
        pendingContinuousScrollBegan = false
        discreteRemainderX = 0
        discreteRemainderY = 0
        let changes = reconcileButtons(to: [])
        guard let frame = try? PointerFrame(buttons: changes) else { return [] }
        return [.pointer(frame)]
    }

    /// Resets all pointer state on focus loss and emits `Up.leave`.
    public mutating func leave() -> [Up] {
        heldButtons.removeAll()
        lastPoint = nil
        scrollRemainderX = 0
        scrollRemainderY = 0
        pendingContinuousScrollBegan = false
        discreteRemainderX = 0
        discreteRemainderY = 0
        return [.leave]
    }

    // MARK: Private helpers

    private mutating func movedPoint(for place: Place, on surface: Surface, of desk: Desk) -> Point? {
        let next = Self.point(for: place, on: surface, of: desk)
        guard next != lastPoint else { return nil }
        lastPoint = next
        return next
    }

    private mutating func reconcileButtons(to target: Set<Button>) -> [ButtonChange] {
        var changes: [ButtonChange] = []
        for button in Button.allCases where heldButtons.contains(button) && !target.contains(button) {
            changes.append(ButtonChange(button: button, state: .released))
        }
        for button in Button.allCases where target.contains(button) && !heldButtons.contains(button) {
            changes.append(ButtonChange(button: button, state: .pressed))
        }
        heldButtons = target
        return changes
    }
}
