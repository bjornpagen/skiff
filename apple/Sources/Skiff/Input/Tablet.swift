import Foundation
import SkiffWire

/// Pure high-rate (up to 240 Hz) stylus / Apple Pencil Pro / macOS graphics tablet state machine.
///
/// Guarantees every emitted `Up.tablet(TabletFrame)` sequence obeys the daemon's strict
/// proximity, tip-contact, barrel-button balance, and 64-sample batch invariants:
/// - `Motion` is never emitted while `.away` (enters proximity first with `dtUs == 0`).
/// - Tip contact transitions `.down` / `.up` are strictly balanced and never double-fired.
/// - Barrel buttons (`.stylus` for Apple Pencil Pro Squeeze, `.stylus`/`.stylus2` for Wacom)
///   are strictly balanced.
/// - Hover exit while `tipDown == true` never breaks an active contact stroke.
/// - Touch lift keeps proximity active so lifting into hover never flickers.
/// - Double-Tap cleanly toggles `.pen` <-> `.eraser` (emitting `.proximityOut` + `.proximityIn`
///   when already in proximity, and updating `preferredTool` for the next proximity enter).
public struct Tablet: Sendable {
    public enum Proximity: Equatable, Sendable {
        case away
        case active(
            tool: TabletTool,
            tipDown: Bool,
            heldButtons: Set<TabletButton>,
            lastSample: TabletSample)
    }

    public enum SqueezePhase: Equatable, Hashable, Sendable {
        case began
        case changed
        case ended
        case cancelled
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
    ///
    /// - Parameters:
    ///   - altitudeAngle: Angle `α ∈ [0, π/2]` from glass (`0` flat, `π/2` perpendicular).
    ///   - azimuthX: X component of `azimuthUnitVector` (tip -> cap, `+X` right).
    ///   - azimuthY: Y component of `azimuthUnitVector` (tip -> cap, `+Y` down).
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
            max(Double(TabletSample.minTilt256), min(Double(TabletSample.maxTilt256), q)))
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
    public static func quantizeUnit(_ value: Double) -> UInt16 {
        guard value.isFinite else { return 0 }
        let clamped = max(0.0, min(1.0, value))
        return UInt16((clamped * 65_535.0).rounded())
    }

    /// Quantizes UIKit `force / maximumPossibleForce` into `0...65535`.
    public static func quantizePressure(force: Double, maximumPossibleForce: Double) -> UInt16 {
        guard force.isFinite, maximumPossibleForce.isFinite, maximumPossibleForce > 0 else {
            return 0
        }
        return quantizeUnit(force / maximumPossibleForce)
    }

    /// Quantizes elapsed time in seconds between consecutive coalesced samples into `0...100_000` µs.
    public static func quantizeDeltaUs(seconds: Double) -> UInt32 {
        guard seconds.isFinite, seconds > 0 else { return 0 }
        let us = (seconds * 1_000_000.0).rounded()
        return UInt32(min(Double(TabletSample.maxDtUs), max(0.0, us)))
    }

    /// Builds a validated `TabletSample` from UIKit Apple Pencil Pro pose inputs.
    public static func sampleFromPencil(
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
    ) -> TabletSample {
        let point = Pointer.point(for: place, on: surface, of: desk)
        let pressure: UInt16 =
            tipDown ? quantizePressure(force: force, maximumPossibleForce: maximumPossibleForce) : 0
        let distance: UInt16 = tipDown ? 0 : quantizeUnit(zOffset)
        let (tiltX, tiltY) = quantizeSphericalTilt(
            altitudeAngle: altitudeAngle,
            azimuthX: azimuthX,
            azimuthY: azimuthY)
        let rotation = quantizeRotation(radians: rollAngle)
        let clampedDt = min(dtUs, TabletSample.maxDtUs)
        do throws(ProtocolError) {
            return try TabletSample(
                at: point,
                pressure: pressure,
                distance: distance,
                tiltX256: tiltX,
                tiltY256: tiltY,
                rotation256: rotation,
                dtUs: clampedDt)
        } catch {
            preconditionFailure("clamped TabletSample cannot fail: \(error)")
        }
    }

    /// Builds a validated `TabletSample` from AppKit `NSEvent` tablet inputs (`tilt` in `[-1, 1]`
    /// with AppKit `+Y` up converted to Wayland `+Y` down; `rotationDegrees` clockwise).
    public static func sampleFromAppKit(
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
    ) -> TabletSample {
        let point = Pointer.point(for: place, on: surface, of: desk)
        let qPressure: UInt16 = tipDown ? quantizeUnit(pressure) : 0
        let qDistance: UInt16 = tipDown ? 0 : quantizeUnit(distance)
        let tiltX = quantizeTiltDegrees((tiltXNorm.isFinite ? tiltXNorm : 0) * 90.0)
        // AppKit NSEvent.tilt.y is +1 tilted toward top of tablet; Wayland/proto +Y is down.
        let tiltY = quantizeTiltDegrees(-(tiltYNorm.isFinite ? tiltYNorm : 0) * 90.0)
        let rotation = quantizeRotation(degrees: rotationDegrees)
        let clampedDt = min(dtUs, TabletSample.maxDtUs)
        do throws(ProtocolError) {
            return try TabletSample(
                at: point,
                pressure: qPressure,
                distance: qDistance,
                tiltX256: tiltX,
                tiltY256: tiltY,
                rotation256: rotation,
                dtUs: clampedDt)
        } catch {
            preconditionFailure("clamped AppKit TabletSample cannot fail: \(error)")
        }
    }

    // MARK: State machine transitions

    /// Handles a stylus hover update (`zOffset`, tilt, barrel roll).
    public mutating func hover(sample: TabletSample) -> [Up] {
        let hovered = normalizedHover(sample)
        switch proximity {
        case .away:
            proximity = .active(
                tool: preferredTool,
                tipDown: false,
                heldButtons: [],
                lastSample: hovered)
            return [.tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: hovered)))]
        case .active(let tool, let tipDown, let buttons, _):
            // While tip is in contact with glass, touch events own the pose stream.
            guard !tipDown else { return [] }
            proximity = .active(
                tool: tool,
                tipDown: false,
                heldButtons: buttons,
                lastSample: hovered)
            guard let motion = try? TabletMotion(samples: [hovered]) else { return [] }
            return [.tablet(.motion(motion))]
        }
    }

    /// Handles hover recognizer ending. Never breaks an active contact stroke (`tipDown == true`).
    public mutating func hoverEnded() -> [Up] {
        guard case .active(_, let tipDown, let buttons, _) = proximity else { return [] }
        guard !tipDown else { return [] }
        var ups: [Up] = []
        if !buttons.isEmpty {
            let releases = buttons.sorted().map {
                TabletButtonChange(button: $0, state: .released)
            }
            if let motion = try? TabletMotion(buttons: releases) {
                ups.append(.tablet(.motion(motion)))
            }
        }
        proximity = .away
        ups.append(.tablet(.proximityOut))
        return ups
    }

    /// Handles stylus contact begin with one or more 240 Hz coalesced samples.
    public mutating func touchBegan(samples rawSamples: [TabletSample]) -> [Up] {
        guard !rawSamples.isEmpty else { return [] }
        let samples = rawSamples.map(normalizedContact)
        let first = withZeroDt(samples[0])
        let trailing = Array(samples.dropFirst())
        var ups: [Up] = []

        switch proximity {
        case .away:
            proximity = .active(
                tool: preferredTool,
                tipDown: true,
                heldButtons: [],
                lastSample: samples.last!)
            ups.append(
                .tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: first))))
            if let downMotion = try? TabletMotion(tip: .down) {
                ups.append(.tablet(.motion(downMotion)))
            }
        case .active(let tool, let tipDown, let buttons, _):
            if tipDown {
                return touchMoved(samples: samples)
            }
            proximity = .active(
                tool: tool,
                tipDown: true,
                heldButtons: buttons,
                lastSample: samples.last!)
            if let downMotion = try? TabletMotion(samples: [first], tip: .down) {
                ups.append(.tablet(.motion(downMotion)))
            }
        }

        if !trailing.isEmpty {
            appendSampleChunks(trailing, into: &ups)
        }
        return ups
    }

    /// Handles stylus drag with 240 Hz coalesced samples, splitting batches larger than 64 cleanly.
    public mutating func touchMoved(samples rawSamples: [TabletSample]) -> [Up] {
        guard !rawSamples.isEmpty else { return [] }
        let samples = rawSamples.map(normalizedContact)
        guard case .active(let tool, let tipDown, let buttons, _) = proximity, tipDown else {
            return touchBegan(samples: samples)
        }
        proximity = .active(
            tool: tool,
            tipDown: true,
            heldButtons: buttons,
            lastSample: samples.last!)
        var ups: [Up] = []
        appendSampleChunks(samples, into: &ups)
        return ups
    }

    /// Handles refined force/tilt/roll delivery (`touchesEstimatedPropertiesUpdated`) during contact.
    public mutating func touchEstimatedUpdate(sample rawSample: TabletSample) -> [Up] {
        guard case .active(let tool, let tipDown, let buttons, _) = proximity, tipDown else {
            return []
        }
        let sample = withZeroDt(normalizedContact(rawSample))
        proximity = .active(
            tool: tool,
            tipDown: true,
            heldButtons: buttons,
            lastSample: sample)
        guard let motion = try? TabletMotion(samples: [sample]) else { return [] }
        return [.tablet(.motion(motion))]
    }

    /// Handles stylus contact lift: emits final coalesced samples + `.tip(.up)` while staying in
    /// proximity seamlessly so lifting into hover never flickers.
    public mutating func touchEnded(samples rawSamples: [TabletSample]) -> [Up] {
        guard case .active(let tool, let tipDown, let buttons, let lastSample) = proximity,
            tipDown
        else { return [] }

        let samples = rawSamples.map(normalizedContact)
        let finalSample = samples.last ?? lastSample
        proximity = .active(
            tool: tool,
            tipDown: false,
            heldButtons: buttons,
            lastSample: finalSample)

        var ups: [Up] = []
        if samples.isEmpty {
            if let upMotion = try? TabletMotion(tip: .up) {
                ups.append(.tablet(.motion(upMotion)))
            }
            return ups
        }

        let chunks = chunkSamples(samples)
        for (index, chunk) in chunks.enumerated() {
            let isLast = index == chunks.count - 1
            if let motion = try? TabletMotion(samples: chunk, tip: isLast ? .up : nil) {
                ups.append(.tablet(.motion(motion)))
            }
        }
        return ups
    }

    /// Handles stylus touch cancellation: lifts tip and releases held barrel buttons cleanly.
    public mutating func touchCancelled() -> [Up] {
        guard case .active(let tool, let tipDown, let buttons, let lastSample) = proximity else {
            return []
        }
        guard tipDown || !buttons.isEmpty else { return [] }
        proximity = .active(
            tool: tool,
            tipDown: false,
            heldButtons: [],
            lastSample: lastSample)
        let releases = buttons.sorted().map { TabletButtonChange(button: $0, state: .released) }
        guard let motion = try? TabletMotion(tip: tipDown ? .up : nil, buttons: releases) else {
            return []
        }
        return [.tablet(.motion(motion))]
    }

    /// Handles Apple Pencil Pro Squeeze (`UIPencilInteraction.Squeeze`) mapped to `.stylus`.
    public mutating func squeeze(
        phase: SqueezePhase,
        hoverSample: TabletSample? = nil
    ) -> [Up] {
        var ups: [Up] = []
        switch phase {
        case .began:
            if case .away = proximity {
                guard let raw = hoverSample else { return [] }
                let pose = normalizedHover(raw)
                proximity = .active(
                    tool: preferredTool,
                    tipDown: false,
                    heldButtons: [],
                    lastSample: pose)
                ups.append(
                    .tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: pose))))
            }
            guard case .active(let tool, let tipDown, var buttons, var lastSample) = proximity
            else { return ups }
            var sampleBatch: [TabletSample] = []
            if !tipDown, let raw = hoverSample {
                let hovered = normalizedHover(raw)
                if hovered != lastSample {
                    sampleBatch = [hovered]
                    lastSample = hovered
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
                lastSample: lastSample)
            if let motion = try? TabletMotion(samples: sampleBatch, buttons: buttonChanges) {
                ups.append(.tablet(.motion(motion)))
            }
            return ups

        case .changed:
            guard case .active(let tool, let tipDown, let buttons, _) = proximity,
                !tipDown,
                let raw = hoverSample
            else { return [] }
            let hovered = normalizedHover(raw)
            proximity = .active(
                tool: tool,
                tipDown: false,
                heldButtons: buttons,
                lastSample: hovered)
            guard let motion = try? TabletMotion(samples: [hovered]) else { return [] }
            return [.tablet(.motion(motion))]

        case .ended, .cancelled:
            guard case .active(let tool, let tipDown, var buttons, var lastSample) = proximity
            else { return [] }
            var sampleBatch: [TabletSample] = []
            if !tipDown, let raw = hoverSample {
                let hovered = normalizedHover(raw)
                if hovered != lastSample {
                    sampleBatch = [hovered]
                    lastSample = hovered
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
                lastSample: lastSample)
            if let motion = try? TabletMotion(samples: sampleBatch, buttons: buttonChanges) {
                ups.append(.tablet(.motion(motion)))
            }
            return ups
        }
    }

    /// Handles Apple Pencil Double-Tap: toggles `.pen` <-> `.eraser` cleanly, cycling
    /// `.proximityOut` + `.proximityIn(newTool, pose)` if already in proximity.
    public mutating func doubleTap(
        hoverSample: TabletSample? = nil
    ) -> (ups: [Up], newTool: TabletTool) {
        let nextTool: TabletTool = (activeTool == .pen) ? .eraser : .pen
        preferredTool = nextTool

        guard case .active(_, let tipDown, let buttons, let lastSample) = proximity else {
            return ([], nextTool)
        }

        var ups: [Up] = []
        if tipDown || !buttons.isEmpty {
            let releases = buttons.sorted().map {
                TabletButtonChange(button: $0, state: .released)
            }
            if let cleanup = try? TabletMotion(tip: tipDown ? .up : nil, buttons: releases) {
                ups.append(.tablet(.motion(cleanup)))
            }
        }
        ups.append(.tablet(.proximityOut))

        let pose =
            (!tipDown ? hoverSample.map(normalizedHover) : nil)
            ?? normalizedHover(lastSample)
        proximity = .active(
            tool: nextTool,
            tipDown: false,
            heldButtons: [],
            lastSample: pose)
        ups.append(.tablet(.proximityIn(TabletProximityIn(tool: nextTool, pose: pose))))
        return (ups, nextTool)
    }

    // MARK: macOS AppKit / Wacom tablet support

    /// Updates `preferredTool` (and switches tool cleanly if already in proximity).
    public mutating func setTool(_ tool: TabletTool, pose: TabletSample? = nil) -> [Up] {
        preferredTool = tool
        guard case .active(let current, let tipDown, let buttons, let lastSample) = proximity else {
            if let pose {
                let initial = normalizedHover(pose)
                proximity = .active(
                    tool: tool,
                    tipDown: false,
                    heldButtons: [],
                    lastSample: initial)
                return [.tablet(.proximityIn(TabletProximityIn(tool: tool, pose: initial)))]
            }
            return []
        }
        guard current != tool else { return [] }
        var ups: [Up] = []
        if tipDown || !buttons.isEmpty {
            let releases = buttons.sorted().map {
                TabletButtonChange(button: $0, state: .released)
            }
            if let cleanup = try? TabletMotion(tip: tipDown ? .up : nil, buttons: releases) {
                ups.append(.tablet(.motion(cleanup)))
            }
        }
        ups.append(.tablet(.proximityOut))
        let nextPose = pose.map(normalizedHover) ?? normalizedHover(lastSample)
        proximity = .active(
            tool: tool,
            tipDown: false,
            heldButtons: [],
            lastSample: nextPose)
        ups.append(.tablet(.proximityIn(TabletProximityIn(tool: tool, pose: nextPose))))
        return ups
    }

    /// Applies an instantaneous tablet point snapshot (used by AppKit `NSEvent` tablet events),
    /// ensuring proximity enter, tip transition, and barrel button reconciliation in one pass.
    public mutating func updateSnapshot(
        sample rawSample: TabletSample,
        tipDown targetTipDown: Bool,
        buttons targetButtons: Set<TabletButton>
    ) -> [Up] {
        let sample = withZeroDt(
            targetTipDown ? normalizedContact(rawSample) : normalizedHover(rawSample))
        var ups: [Up] = []

        if case .away = proximity {
            proximity = .active(
                tool: preferredTool,
                tipDown: false,
                heldButtons: [],
                lastSample: sample)
            ups.append(
                .tablet(.proximityIn(TabletProximityIn(tool: preferredTool, pose: sample))))
            let buttonChanges = targetButtons.sorted().map {
                TabletButtonChange(button: $0, state: .pressed)
            }
            if targetTipDown || !buttonChanges.isEmpty {
                proximity = .active(
                    tool: preferredTool,
                    tipDown: targetTipDown,
                    heldButtons: targetButtons,
                    lastSample: sample)
                if let motion = try? TabletMotion(
                    tip: targetTipDown ? .down : nil,
                    buttons: buttonChanges)
                {
                    ups.append(.tablet(.motion(motion)))
                }
            }
            return ups
        }

        guard case .active(let tool, let wasTipDown, let heldButtons, _) = proximity else {
            return ups
        }
        let tipChange: TabletTip? =
            wasTipDown == targetTipDown ? nil : (targetTipDown ? .down : .up)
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
            lastSample: sample)
        if let motion = try? TabletMotion(
            samples: [sample], tip: tipChange, buttons: buttonChanges)
        {
            ups.append(.tablet(.motion(motion)))
        }
        return ups
    }

    /// Leaves digitizer proximity, releasing tip and any held barrel buttons cleanly.
    public mutating func leave() -> [Up] {
        guard case .active(_, let tipDown, let buttons, _) = proximity else { return [] }
        proximity = .away
        var ups: [Up] = []
        if tipDown || !buttons.isEmpty {
            let releases = buttons.sorted().map {
                TabletButtonChange(button: $0, state: .released)
            }
            if let cleanup = try? TabletMotion(tip: tipDown ? .up : nil, buttons: releases) {
                ups.append(.tablet(.motion(cleanup)))
            }
        }
        ups.append(.tablet(.proximityOut))
        return ups
    }

    /// Resets proximity state locally without emitting wire frames (e.g. on session teardown).
    public mutating func reset() {
        proximity = .away
    }

    // MARK: Private helpers

    private func normalizedHover(_ s: TabletSample) -> TabletSample {
        do throws(ProtocolError) {
            return try TabletSample(
                at: s.at,
                pressure: 0,
                distance: s.distance,
                tiltX256: s.tiltX256,
                tiltY256: s.tiltY256,
                rotation256: s.rotation256,
                dtUs: 0)
        } catch {
            preconditionFailure("normalizedHover cannot fail: \(error)")
        }
    }

    private func normalizedContact(_ s: TabletSample) -> TabletSample {
        do throws(ProtocolError) {
            return try TabletSample(
                at: s.at,
                pressure: s.pressure,
                distance: 0,
                tiltX256: s.tiltX256,
                tiltY256: s.tiltY256,
                rotation256: s.rotation256,
                dtUs: s.dtUs)
        } catch {
            preconditionFailure("normalizedContact cannot fail: \(error)")
        }
    }

    private func withZeroDt(_ s: TabletSample) -> TabletSample {
        guard s.dtUs != 0 else { return s }
        do throws(ProtocolError) {
            return try TabletSample(
                at: s.at,
                pressure: s.pressure,
                distance: s.distance,
                tiltX256: s.tiltX256,
                tiltY256: s.tiltY256,
                rotation256: s.rotation256,
                dtUs: 0)
        } catch {
            preconditionFailure("withZeroDt cannot fail: \(error)")
        }
    }

    private func chunkSamples(_ samples: [TabletSample]) -> [[TabletSample]] {
        var chunks: [[TabletSample]] = []
        var offset = 0
        while offset < samples.count {
            let end = min(offset + TabletMotion.maxSamples, samples.count)
            var chunk = Array(samples[offset..<end])
            if !chunk.isEmpty {
                chunk[0] = withZeroDt(chunk[0])
            }
            chunks.append(chunk)
            offset = end
        }
        return chunks
    }

    private func appendSampleChunks(_ samples: [TabletSample], into ups: inout [Up]) {
        for chunk in chunkSamples(samples) {
            if let motion = try? TabletMotion(samples: chunk) {
                ups.append(.tablet(.motion(motion)))
            }
        }
    }
}
