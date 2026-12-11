import Foundation
import SkiffWire

/// Pure high-rate (up to 240 Hz) stylus / Apple Pencil Pro / macOS graphics tablet state machine.
///
/// Guarantees every emitted `Up.tablet(TabletFrame)` sequence obeys the daemon's strict
/// proximity, hover/contact pose, barrel-button balance, and 64-pose batch invariants:
/// - `Update` is never emitted while `.away` (enters proximity first with `dtUs == 0`).
/// - Tip contact is represented structurally by `TabletPose.contact` vs `TabletPose.hover`.
/// - Barrel buttons (`.stylus` for Apple Pencil Pro Squeeze, `.stylus`/`.stylus2` for Wacom)
///   are strictly balanced.
/// - Hover exit while `tipDown == true` never breaks an active contact stroke.
/// - Touch lift emits a `.hover` pose and stays in proximity so lifting into hover never flickers.
/// - Double-Tap forwards raw `Up.tablet(.gesture(.doubleTap))` to the remote desktop without
///   swallowing or mutating local tool state.
public struct Tablet: Sendable {
    public enum Proximity: Equatable, Sendable {
        case away
        case active(
            tool: TabletTool,
            tipDown: Bool,
            heldButtons: Set<TabletButton>,
            lastPose: TabletPose)
    }

    public private(set) var proximity: Proximity = .away
    public private(set) var preferredTool: TabletTool = .pen

    public init() {}

    public var isInProximity: Bool {
        if case .active = proximity { true } else { false }
    }

    public var isTipDown: Bool {
        if case .active(_, let tipDown, _, _) = proximity { tipDown } else { false }
    }

    public var activeTool: TabletTool {
        if case .active(let tool, _, _, _) = proximity { tool } else { preferredTool }
    }

    // MARK: Hardware-to-wire quantization helpers

    /// Converts UIKit spherical stylus angles into Wayland/evdev planar tilt in `1/256°`,
    /// clamped to `[-23040, 23040]` (`[-90°, +90°]`).
    public static func quantizeSphericalTilt(
        altitudeAngle: Double,
        azimuthX: Double,
        azimuthY: Double
    ) -> (tiltX256: Int32, tiltY256: Int32) {
        guard altitudeAngle.isFinite, azimuthX.isFinite, azimuthY.isFinite else {
            return (0, 0)
        }
        let alpha = max(0.0, min(Double.pi / 2.0, altitudeAngle))
        let cosA = cos(alpha)
        let sinA = sin(alpha)
        let tiltXDeg = atan2(cosA * azimuthX, sinA) * (180.0 / Double.pi)
        let tiltYDeg = atan2(cosA * azimuthY, sinA) * (180.0 / Double.pi)
        return (quantizeTiltDegrees(tiltXDeg), quantizeTiltDegrees(tiltYDeg))
    }

    /// Converts planar tilt angle in degrees (`-90...+90`) to `1/256°` clamped to `[-23040, 23040]`.
    public static func quantizeTiltDegrees(_ degrees: Double) -> Int32 {
        guard degrees.isFinite else { return 0 }
        let clamped = max(-90.0, min(90.0, degrees))
        let q = (clamped * 256.0).rounded()
        return Int32(
            max(Double(HoverPose.minTilt256), min(Double(HoverPose.maxTilt256), q)))
    }

    /// Normalizes barrel roll in radians into `[0, 2π)` -> `1/256°` in `[0, 92159]`.
    public static func quantizeRotation(radians: Double) -> UInt32 {
        guard radians.isFinite else { return 0 }
        return quantizeRotation(degrees: radians * (180.0 / Double.pi))
    }

    /// Normalizes barrel roll in degrees into `[0, 360)` -> `1/256°` in `[0, 92159]`.
    public static func quantizeRotation(degrees: Double) -> UInt32 {
        guard degrees.isFinite else { return 0 }
        var norm = degrees.truncatingRemainder(dividingBy: 360.0)
        if norm < 0 { norm += 360.0 }
        let q = Int((norm * 256.0).rounded())
        let wrapped = ((q % 92_160) + 92_160) % 92_160
        return UInt32(wrapped)
    }

    /// Quantizes a normalized `[0, 1]` scalar (`zOffset`, AppKit `pressure`) into `0...65535`.
    public static func quantizeUnit(_ value: Double) -> UInt32 {
        guard value.isFinite else { return 0 }
        let clamped = max(0.0, min(1.0, value))
        return UInt32((clamped * 65_535.0).rounded())
    }

    /// Quantizes UIKit `force / maximumPossibleForce` into `0...65535`.
    public static func quantizePressure(force: Double, maximumPossibleForce: Double) -> UInt32 {
        guard force.isFinite, maximumPossibleForce.isFinite, maximumPossibleForce > 0 else {
            return 0
        }
        return quantizeUnit(force / maximumPossibleForce)
    }

    /// Quantizes elapsed time in seconds between consecutive coalesced poses into `0...100_000` µs.
    public static func quantizeDeltaUs(seconds: Double) -> UInt32 {
        guard seconds.isFinite, seconds > 0 else { return 0 }
        let us = (seconds * 1_000_000.0).rounded()
        return UInt32(min(Double(HoverPose.maxDtUs), max(0.0, us)))
    }

    /// Builds a validated `TabletPose` from UIKit Apple Pencil Pro pose inputs:
    /// `.contact(ContactPose)` when `tipDown`, `.hover(HoverPose)` when `!tipDown`.
    public static func poseFromPencil(
        at place: Place,
        force: Double,
        maximumPossibleForce: Double,
        zOffset: Double,
        altitudeAngle: Double,
        azimuthX: Double,
        azimuthY: Double,
        rollAngle: Double,
        dtUs: UInt32 = 0,
        tipDown: Bool,
        on surface: Surface,
        of desk: Desk
    ) -> TabletPose? {
        let point = Pointer.point(for: place, on: surface, of: desk)
        let (tiltX, tiltY) = quantizeSphericalTilt(
            altitudeAngle: altitudeAngle,
            azimuthX: azimuthX,
            azimuthY: azimuthY)
        let rotation = quantizeRotation(radians: rollAngle)
        let clampedDt = min(dtUs, HoverPose.maxDtUs)
        if tipDown {
            let pressure = quantizePressure(
                force: force, maximumPossibleForce: maximumPossibleForce)
            return (try? ContactPose(
                at: point,
                pressure: pressure,
                tiltX256: tiltX,
                tiltY256: tiltY,
                rotation256: rotation,
                dtUs: clampedDt
            )).map(TabletPose.contact)
        } else {
            let distance = quantizeUnit(zOffset)
            return (try? HoverPose(
                at: point,
                distance: distance,
                tiltX256: tiltX,
                tiltY256: tiltY,
                rotation256: rotation,
                dtUs: clampedDt
            )).map(TabletPose.hover)
        }
    }

    /// Builds a validated `TabletPose` from AppKit `NSEvent` tablet inputs (`tilt` in `[-1, 1]`
    /// with AppKit `+Y` up converted to Wayland `+Y` down; `rotationDegrees` clockwise).
    public static func poseFromAppKit(
        at place: Place,
        pressure: Double,
        distance: Double = 0,
        tiltXNorm: Double,
        tiltYNorm: Double,
        rotationDegrees: Double,
        dtUs: UInt32 = 0,
        tipDown: Bool,
        on surface: Surface,
        of desk: Desk
    ) -> TabletPose? {
        let point = Pointer.point(for: place, on: surface, of: desk)
        let tiltX = quantizeTiltDegrees((tiltXNorm.isFinite ? tiltXNorm : 0) * 90.0)
        // AppKit NSEvent.tilt.y is +1 tilted toward top of tablet; Wayland/proto +Y is down.
        let tiltY = quantizeTiltDegrees(-(tiltYNorm.isFinite ? tiltYNorm : 0) * 90.0)
        let rotation = quantizeRotation(degrees: rotationDegrees)
        let clampedDt = min(dtUs, HoverPose.maxDtUs)
        if tipDown {
            return (try? ContactPose(
                at: point,
                pressure: quantizeUnit(pressure),
                tiltX256: tiltX,
                tiltY256: tiltY,
                rotation256: rotation,
                dtUs: clampedDt
            )).map(TabletPose.contact)
        } else {
            return (try? HoverPose(
                at: point,
                distance: quantizeUnit(distance),
                tiltX256: tiltX,
                tiltY256: tiltY,
                rotation256: rotation,
                dtUs: clampedDt
            )).map(TabletPose.hover)
        }
    }

    // MARK: State machine transitions

    /// Handles stylus hover entry (`zOffset`, tilt, barrel roll).
    public mutating func hoverEntered(pose rawPose: TabletPose) -> [Up] {
        let hovered = asHover(rawPose, dtUs: 0)
        switch proximity {
        case .away:
            proximity = .active(
                tool: preferredTool,
                tipDown: false,
                heldButtons: [],
                lastPose: hovered)
            return [.tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: hovered)))]
        case .active(let tool, let tipDown, let buttons, _):
            // While tip is in contact with glass, touch events own the pose stream.
            guard !tipDown else { return [] }
            proximity = .active(
                tool: tool,
                tipDown: false,
                heldButtons: buttons,
                lastPose: hovered)
            return [.tablet(.update(.poses(Self.makePoses([hovered]))))]
        }
    }

    /// Handles one or more stylus hover poses while hovering above the digitizer.
    public mutating func hoverMoved(poses rawPoses: [TabletPose]) -> [Up] {
        guard !rawPoses.isEmpty else { return [] }
        let poses = rawPoses.map { asHover($0, dtUs: $0.dtUs) }
        switch proximity {
        case .away:
            let first = withZeroDt(poses[0])
            let trailing = Array(poses.dropFirst())
            proximity = .active(
                tool: preferredTool,
                tipDown: false,
                heldButtons: [],
                lastPose: poses.last!)
            var ups: [Up] = [
                .tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: first)))
            ]
            if !trailing.isEmpty {
                appendPoseChunks(trailing, into: &ups)
            }
            return ups
        case .active(let tool, let tipDown, let buttons, _):
            guard !tipDown else { return [] }
            proximity = .active(
                tool: tool,
                tipDown: false,
                heldButtons: buttons,
                lastPose: poses.last!)
            var ups: [Up] = []
            appendPoseChunks(poses, into: &ups)
            return ups
        }
    }

    /// Handles hover recognizer ending. Never breaks an active contact stroke (`tipDown == true`).
    public mutating func hoverExited() -> [Up] {
        guard case .active(_, let tipDown, let buttons, _) = proximity else { return [] }
        guard !tipDown else { return [] }
        var ups: [Up] = []
        if !buttons.isEmpty {
            let releases = buttons.sorted().map {
                TabletButtonChange(button: $0, state: .released)
            }
            ups.append(.tablet(.update(.buttons(Self.makeButtons(releases)))))
        }
        proximity = .away
        ups.append(.tablet(.proximityOut))
        return ups
    }

    /// Handles stylus contact begin with one or more 240 Hz coalesced poses.
    public mutating func touchBegan(poses rawPoses: [TabletPose]) -> [Up] {
        guard !rawPoses.isEmpty else { return [] }
        let poses = rawPoses.map { asContact($0, dtUs: $0.dtUs) }
        var ups: [Up] = []

        switch proximity {
        case .away:
            let first = withZeroDt(poses[0])
            let trailing = Array(poses.dropFirst())
            proximity = .active(
                tool: preferredTool,
                tipDown: true,
                heldButtons: [],
                lastPose: poses.last!)
            ups.append(
                .tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: first))))
            if !trailing.isEmpty {
                appendPoseChunks(trailing, into: &ups)
            }
        case .active(let tool, let tipDown, let buttons, _):
            if tipDown {
                return touchMoved(poses: poses)
            }
            proximity = .active(
                tool: tool,
                tipDown: true,
                heldButtons: buttons,
                lastPose: poses.last!)
            appendPoseChunks(poses, into: &ups)
        }
        return ups
    }

    /// Handles stylus drag with 240 Hz coalesced poses, splitting batches larger than 64 cleanly.
    public mutating func touchMoved(poses rawPoses: [TabletPose]) -> [Up] {
        guard !rawPoses.isEmpty else { return [] }
        let poses = rawPoses.map { asContact($0, dtUs: $0.dtUs) }
        guard case .active(let tool, let tipDown, let buttons, _) = proximity, tipDown else {
            return touchBegan(poses: poses)
        }
        proximity = .active(
            tool: tool,
            tipDown: true,
            heldButtons: buttons,
            lastPose: poses.last!)
        var ups: [Up] = []
        appendPoseChunks(poses, into: &ups)
        return ups
    }

    /// Handles refined force/tilt/roll delivery (`touchesEstimatedPropertiesUpdated`) during contact.
    public mutating func touchEstimatedUpdate(pose rawPose: TabletPose) -> [Up] {
        guard case .active(let tool, let tipDown, let buttons, _) = proximity, tipDown else {
            return []
        }
        let pose = asContact(rawPose, dtUs: 0)
        proximity = .active(
            tool: tool,
            tipDown: true,
            heldButtons: buttons,
            lastPose: pose)
        return [.tablet(.update(.poses(Self.makePoses([pose]))))]
    }

    /// Handles stylus contact lift: emits any final coalesced contact poses followed by a `.hover`
    /// lift pose while staying in proximity seamlessly so lifting into hover never flickers.
    public mutating func touchEnded(poses rawPoses: [TabletPose]) -> [Up] {
        guard case .active(let tool, let tipDown, let buttons, let lastPose) = proximity,
            tipDown
        else { return [] }

        let sequence: [TabletPose]
        if rawPoses.isEmpty {
            sequence = [asHover(lastPose, dtUs: 0)]
        } else if let last = rawPoses.last, !last.isContact {
            sequence =
                rawPoses.dropLast().map { asContact($0, dtUs: $0.dtUs) }
                + [asHover(last, dtUs: last.dtUs)]
        } else {
            let contacts = rawPoses.map { asContact($0, dtUs: $0.dtUs) }
            sequence = contacts + [asHover(contacts.last!, dtUs: 0)]
        }

        proximity = .active(
            tool: tool,
            tipDown: false,
            heldButtons: buttons,
            lastPose: sequence.last!)
        var ups: [Up] = []
        appendPoseChunks(sequence, into: &ups)
        return ups
    }

    /// Handles stylus touch cancellation: lifts tip to `.hover` and releases held barrel buttons.
    public mutating func touchCancelled() -> [Up] {
        guard case .active(let tool, let tipDown, let buttons, let lastPose) = proximity else {
            return []
        }
        guard tipDown || !buttons.isEmpty else { return [] }
        let releases = buttons.sorted().map { TabletButtonChange(button: $0, state: .released) }
        if tipDown {
            let lifted = asHover(lastPose, dtUs: 0)
            proximity = .active(
                tool: tool,
                tipDown: false,
                heldButtons: [],
                lastPose: lifted)
            return [.tablet(.update(.poses(Self.makePoses([lifted], buttons: releases))))]
        } else {
            proximity = .active(
                tool: tool,
                tipDown: false,
                heldButtons: [],
                lastPose: lastPose)
            return [.tablet(.update(.buttons(Self.makeButtons(releases))))]
        }
    }

    /// Handles Apple Pencil Pro Squeeze press mapped to `.stylus`.
    public mutating func squeezeBegan(hoverPose: TabletPose? = nil) -> [Up] {
        var ups: [Up] = []
        if case .away = proximity {
            guard let raw = hoverPose else { return [] }
            let pose = asHover(raw, dtUs: 0)
            proximity = .active(
                tool: preferredTool,
                tipDown: false,
                heldButtons: [],
                lastPose: pose)
            ups.append(
                .tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: pose))))
        }
        guard case .active(let tool, let tipDown, var buttons, var lastPose) = proximity
        else { return ups }
        var poseBatch: [TabletPose] = []
        if !tipDown, let raw = hoverPose {
            let hovered = asHover(raw, dtUs: 0)
            if hovered != lastPose {
                poseBatch = [hovered]
                lastPose = hovered
            }
        }
        var buttonChanges: [TabletButtonChange] = []
        if buttons.insert(.stylus).inserted {
            buttonChanges.append(TabletButtonChange(button: .stylus, state: .pressed))
        }
        proximity = .active(
            tool: tool,
            tipDown: tipDown,
            heldButtons: buttons,
            lastPose: lastPose)
        if !poseBatch.isEmpty {
            ups.append(.tablet(.update(.poses(Self.makePoses(poseBatch, buttons: buttonChanges)))))
        } else if !buttonChanges.isEmpty {
            ups.append(.tablet(.update(.buttons(Self.makeButtons(buttonChanges)))))
        }
        return ups
    }

    /// Handles Apple Pencil Pro Squeeze release/cancel mapped to `.stylus`.
    public mutating func squeezeEnded(hoverPose: TabletPose? = nil) -> [Up] {
        guard case .active(let tool, let tipDown, var buttons, var lastPose) = proximity
        else { return [] }
        var poseBatch: [TabletPose] = []
        if !tipDown, let raw = hoverPose {
            let hovered = asHover(raw, dtUs: 0)
            if hovered != lastPose {
                poseBatch = [hovered]
                lastPose = hovered
            }
        }
        var buttonChanges: [TabletButtonChange] = []
        if buttons.remove(.stylus) != nil {
            buttonChanges.append(TabletButtonChange(button: .stylus, state: .released))
        }
        proximity = .active(
            tool: tool,
            tipDown: tipDown,
            heldButtons: buttons,
            lastPose: lastPose)
        if !poseBatch.isEmpty {
            return [.tablet(.update(.poses(Self.makePoses(poseBatch, buttons: buttonChanges))))]
        } else if !buttonChanges.isEmpty {
            return [.tablet(.update(.buttons(Self.makeButtons(buttonChanges))))]
        }
        return []
    }

    /// Forwards raw Apple Pencil Double-Tap gesture directly to the daemon (valid in or out of proximity).
    public func doubleTap() -> [Up] {
        [.tablet(.gesture(.doubleTap))]
    }

    // MARK: macOS AppKit / Wacom tablet support

    /// Updates `preferredTool` (and switches tool cleanly if already in proximity).
    public mutating func setTool(_ tool: TabletTool, pose: TabletPose? = nil) -> [Up] {
        preferredTool = tool
        guard case .active(let current, let tipDown, let buttons, let lastPose) = proximity else {
            if let pose {
                let initial = withZeroDt(pose)
                proximity = .active(
                    tool: tool,
                    tipDown: initial.isContact,
                    heldButtons: [],
                    lastPose: initial)
                return [.tablet(.proximityIn(TabletProximityIn(tool: tool, pose: initial)))]
            }
            return []
        }
        guard current != tool else { return [] }
        var ups: [Up] = []
        let releases = buttons.sorted().map { TabletButtonChange(button: $0, state: .released) }
        if tipDown {
            let lifted = asHover(lastPose, dtUs: 0)
            ups.append(.tablet(.update(.poses(Self.makePoses([lifted], buttons: releases)))))
        } else if !releases.isEmpty {
            ups.append(.tablet(.update(.buttons(Self.makeButtons(releases)))))
        }
        ups.append(.tablet(.proximityOut))
        let nextPose = pose.map(withZeroDt) ?? asHover(lastPose, dtUs: 0)
        proximity = .active(
            tool: tool,
            tipDown: nextPose.isContact,
            heldButtons: [],
            lastPose: nextPose)
        ups.append(.tablet(.proximityIn(TabletProximityIn(tool: tool, pose: nextPose))))
        return ups
    }

    /// Applies an instantaneous tablet point snapshot (used by AppKit `NSEvent` tablet events),
    /// ensuring proximity enter, hover/contact transition, and barrel button reconciliation.
    public mutating func updateSnapshot(
        pose rawPose: TabletPose,
        buttons targetButtons: Set<TabletButton>
    ) -> [Up] {
        let pose = withZeroDt(rawPose)
        let targetTipDown = pose.isContact
        var ups: [Up] = []

        if case .away = proximity {
            proximity = .active(
                tool: preferredTool,
                tipDown: targetTipDown,
                heldButtons: targetButtons,
                lastPose: pose)
            ups.append(
                .tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: pose))))
            let buttonChanges = targetButtons.sorted().map {
                TabletButtonChange(button: $0, state: .pressed)
            }
            if !buttonChanges.isEmpty {
                ups.append(.tablet(.update(.buttons(Self.makeButtons(buttonChanges)))))
            }
            return ups
        }

        guard case .active(let tool, _, let heldButtons, _) = proximity else {
            return ups
        }
        var buttonChanges: [TabletButtonChange] = []
        for b in TabletButton.allCases where heldButtons.contains(b) && !targetButtons.contains(b) {
            buttonChanges.append(TabletButtonChange(button: b, state: .released))
        }
        for b in TabletButton.allCases where targetButtons.contains(b) && !heldButtons.contains(b) {
            buttonChanges.append(TabletButtonChange(button: b, state: .pressed))
        }
        proximity = .active(
            tool: tool,
            tipDown: targetTipDown,
            heldButtons: targetButtons,
            lastPose: pose)
        ups.append(.tablet(.update(.poses(Self.makePoses([pose], buttons: buttonChanges)))))
        return ups
    }

    /// Leaves digitizer proximity, lifting tip and releasing any held barrel buttons cleanly.
    public mutating func leave() -> [Up] {
        guard case .active(_, let tipDown, let buttons, let lastPose) = proximity else { return [] }
        proximity = .away
        var ups: [Up] = []
        let releases = buttons.sorted().map { TabletButtonChange(button: $0, state: .released) }
        if tipDown {
            let lifted = asHover(lastPose, dtUs: 0)
            ups.append(.tablet(.update(.poses(Self.makePoses([lifted], buttons: releases)))))
        } else if !releases.isEmpty {
            ups.append(.tablet(.update(.buttons(Self.makeButtons(releases)))))
        }
        ups.append(.tablet(.proximityOut))
        return ups
    }

    /// Resets proximity state locally without emitting wire frames (e.g. on session teardown).
    public mutating func reset() {
        proximity = .away
    }

    // MARK: Private helpers

    private func asHover(_ pose: TabletPose, dtUs: UInt32) -> TabletPose {
        let clampedDt = min(dtUs, HoverPose.maxDtUs)
        do throws(ProtocolError) {
            switch pose {
            case .hover(let h):
                return .hover(
                    try HoverPose(
                        at: h.at,
                        distance: h.distance,
                        tiltX256: h.tiltX256,
                        tiltY256: h.tiltY256,
                        rotation256: h.rotation256,
                        dtUs: clampedDt))
            case .contact(let c):
                return .hover(
                    try HoverPose(
                        at: c.at,
                        distance: 0,
                        tiltX256: c.tiltX256,
                        tiltY256: c.tiltY256,
                        rotation256: c.rotation256,
                        dtUs: clampedDt))
            }
        } catch {
            preconditionFailure("asHover cannot fail: \(error)")
        }
    }

    private func asContact(_ pose: TabletPose, dtUs: UInt32) -> TabletPose {
        let clampedDt = min(dtUs, ContactPose.maxDtUs)
        do throws(ProtocolError) {
            switch pose {
            case .contact(let c):
                return .contact(
                    try ContactPose(
                        at: c.at,
                        pressure: c.pressure,
                        tiltX256: c.tiltX256,
                        tiltY256: c.tiltY256,
                        rotation256: c.rotation256,
                        dtUs: clampedDt))
            case .hover(let h):
                return .contact(
                    try ContactPose(
                        at: h.at,
                        pressure: 0,
                        tiltX256: h.tiltX256,
                        tiltY256: h.tiltY256,
                        rotation256: h.rotation256,
                        dtUs: clampedDt))
            }
        } catch {
            preconditionFailure("asContact cannot fail: \(error)")
        }
    }

    private func withZeroDt(_ pose: TabletPose) -> TabletPose {
        guard pose.dtUs != 0 else { return pose }
        switch pose {
        case .hover: return asHover(pose, dtUs: 0)
        case .contact: return asContact(pose, dtUs: 0)
        }
    }

    private func chunkPoses(_ poses: [TabletPose]) -> [[TabletPose]] {
        var chunks: [[TabletPose]] = []
        var offset = 0
        while offset < poses.count {
            let end = min(offset + TabletPoses.maxPoses, poses.count)
            var chunk = Array(poses[offset..<end])
            if !chunk.isEmpty {
                chunk[0] = withZeroDt(chunk[0])
            }
            chunks.append(chunk)
            offset = end
        }
        return chunks
    }

    private func appendPoseChunks(_ poses: [TabletPose], into ups: inout [Up]) {
        for chunk in chunkPoses(poses) {
            ups.append(.tablet(.update(.poses(Self.makePoses(chunk)))))
        }
    }

    private static func makePoses(
        _ poses: [TabletPose],
        buttons: [TabletButtonChange] = []
    ) -> TabletPoses {
        do throws(ProtocolError) {
            return try TabletPoses(poses: poses, buttons: buttons)
        } catch {
            preconditionFailure("validated TabletPoses cannot fail: \(error)")
        }
    }

    private static func makeButtons(_ buttons: [TabletButtonChange]) -> TabletButtons {
        do throws(ProtocolError) {
            return try TabletButtons(buttons: buttons)
        } catch {
            preconditionFailure("validated TabletButtons cannot fail: \(error)")
        }
    }
}
