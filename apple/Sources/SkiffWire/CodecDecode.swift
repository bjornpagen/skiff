import Foundation
import SwiftProtobuf

// ---------------------------------------------------------------------------
// Strict protobuf-to-domain decoding enforcing zero unknown fields (including
// closed-enum unknowns) recursively, wire-type mismatches, and every
// `protovalidate` + boundary invariant.

internal func decodeFixtureProto<M: SwiftProtobuf.Message>(_ type: M.Type, from data: Data) throws -> M {
    var options = BinaryDecodingOptions()
    options.discardUnknownFields = false
    return try M(serializedBytes: data, options: options)
}

internal func hasUnknownFields<M: SwiftProtobuf.Message>(_ message: M) -> Bool {
    !message.unknownFields.data.isEmpty
}

private func decodeProto<M: SwiftProtobuf.Message>(_ type: M.Type, from data: Data) throws(ProtocolError) -> M {
    if data.count > maxMessage {
        throw .overMaxMessage(length: UInt64(data.count))
    }
    var options = BinaryDecodingOptions()
    options.discardUnknownFields = false
    do {
        return try M(serializedBytes: data, options: options)
    } catch {
        throw .wireDecode(String(describing: error))
    }
}

/// Inspects `UnknownStorage` to distinguish genuine unknown fields / unknown closed-enum
/// values (`ProtocolError.unknownField`) from known fields carrying a mismatched wire type
/// (`ProtocolError.wireDecode`), which SwiftProtobuf preserves inside `unknownFields`.
private func checkUnknownFields(
    _ storage: SwiftProtobuf.UnknownStorage,
    knownFields: ClosedRange<Int>? = nil,
    enumFields: Set<Int> = [],
    packedEnumFields: Set<Int> = []
) throws(ProtocolError) {
    let data = storage.data
    guard !data.isEmpty else { return }

    // Read the first field tag varint stored in unknownFields.data.
    let firstTag: UInt64? = data.withUnsafeBytes { raw in
        var value: UInt64 = 0
        var shift: UInt64 = 0
        for i in 0..<min(raw.count, 10) {
            let b = raw[i]
            value |= UInt64(b & 0x7F) << shift
            if b < 0x80 {
                return value
            }
            shift += 7
        }
        return nil
    }

    guard let tag = firstTag else {
        throw .wireDecode("malformed unknown field tag")
    }
    let fieldNumber = Int(tag >> 3)
    let wireType = UInt8(tag & 7)

    if let known = knownFields, known.contains(fieldNumber) {
        let isValidEnumWireType =
            (enumFields.contains(fieldNumber) && wireType == 0)
            || (packedEnumFields.contains(fieldNumber) && wireType == 2)
        if isValidEnumWireType {
            throw .unknownField
        }
        throw .wireDecode("wire type mismatch on field \(fieldNumber) (wire type \(wireType))")
    }

    throw .unknownField
}

private func decodeKeyUsage(_ value: Skiff_KeyUsage) throws(ProtocolError) -> KeyUsage {
    guard value.rawValue >= 0, let key = KeyUsage.fromHID(UInt32(value.rawValue)) else {
        throw .unknownField
    }
    return key
}

private func decodeTold(_ value: Skiff_Told) -> Told {
    switch value {
    case .viewer: return .viewer
    case .nobody: return .nobody
    }
}

private func decodeAudioChannels(_ value: Skiff_AudioChannels) -> AudioChannels {
    switch value {
    case .mono: return .mono
    case .stereo: return .stereo
    }
}

private func decodeButton(_ value: Skiff_Button) -> Button {
    switch value {
    case .primary: return .primary
    case .secondary: return .secondary
    case .tertiary: return .tertiary
    case .back: return .back
    case .forward: return .forward
    }
}

private func decodeButtonState(_ value: Skiff_ButtonState) -> ButtonState {
    switch value {
    case .released: return .released
    case .pressed: return .pressed
    }
}

private func decodeScrollPhase(_ value: Skiff_ScrollPhase) -> ScrollPhase {
    switch value {
    case .began: return .began
    case .changed: return .changed
    case .ended: return .ended
    case .cancelled: return .cancelled
    }
}

private func decodeLock(_ value: Skiff_Lock) -> Lock {
    switch value {
    case .caps: return .caps
    case .num: return .num
    }
}

private func decodeKeyState(_ value: Skiff_KeyState) -> KeyState {
    switch value {
    case .released: return .released
    case .pressed: return .pressed
    case .repeated: return .repeated
    }
}

private func decodeCoding(_ value: Skiff_Coding) -> Coding {
    switch value {
    case .key: return .key
    case .delta: return .delta
    }
}

private func decodeTabletTool(_ value: Skiff_TabletTool) -> TabletTool {
    switch value {
    case .pen: return .pen
    case .eraser: return .eraser
    }
}

private func decodeTabletButton(_ value: Skiff_TabletButton) -> TabletButton {
    switch value {
    case .stylus: return .stylus
    case .stylus2: return .stylus2
    case .stylus3: return .stylus3
    }
}

private func decodeTabletTip(_ value: Skiff_TabletTip) -> TabletTip {
    switch value {
    case .up: return .up
    case .down: return .down
    }
}

private func decodeTabletButtonChange(_ m: Skiff_TabletButtonChange) throws(ProtocolError)
    -> TabletButtonChange
{
    try checkUnknownFields(m.unknownFields, knownFields: 1...2, enumFields: [1, 2])
    guard m.hasButton else { throw .missingRequired("tablet_button_change.button") }
    guard m.hasState else { throw .missingRequired("tablet_button_change.state") }
    return TabletButtonChange(
        button: decodeTabletButton(m.button),
        state: decodeButtonState(m.state)
    )
}

private func decodeTabletSample(_ m: Skiff_TabletSample) throws(ProtocolError) -> TabletSample {
    try checkUnknownFields(m.unknownFields, knownFields: 1...7)
    guard m.hasAt else { throw .missingRequired("tablet_sample.at") }
    guard m.hasPressure else { throw .missingRequired("tablet_sample.pressure") }
    guard m.hasDistance else { throw .missingRequired("tablet_sample.distance") }
    guard m.hasTiltX256 else { throw .missingRequired("tablet_sample.tilt_x_256") }
    guard m.hasTiltY256 else { throw .missingRequired("tablet_sample.tilt_y_256") }
    guard m.hasRotation256 else { throw .missingRequired("tablet_sample.rotation_256") }
    guard m.hasDtUs else { throw .missingRequired("tablet_sample.dt_us") }
    guard let pressure = UInt16(exactly: m.pressure) else {
        throw .outOfRange("tablet_sample.pressure")
    }
    guard let distance = UInt16(exactly: m.distance) else {
        throw .outOfRange("tablet_sample.distance")
    }
    return try TabletSample(
        at: try decodePoint(m.at),
        pressure: pressure,
        distance: distance,
        tiltX256: m.tiltX256,
        tiltY256: m.tiltY256,
        rotation256: m.rotation256,
        dtUs: m.dtUs
    )
}

private func decodeTabletProximityIn(_ m: Skiff_TabletProximityIn) throws(ProtocolError)
    -> TabletProximityIn
{
    try checkUnknownFields(m.unknownFields, knownFields: 1...2, enumFields: [1])
    guard m.hasTool else { throw .missingRequired("tablet_proximity_in.tool") }
    guard m.hasPose else { throw .missingRequired("tablet_proximity_in.pose") }
    return TabletProximityIn(
        tool: decodeTabletTool(m.tool),
        pose: try decodeTabletSample(m.pose)
    )
}

private func decodeTabletMotion(_ m: Skiff_TabletMotion) throws(ProtocolError) -> TabletMotion {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3, enumFields: [2])
    guard m.samples.count <= TabletMotion.maxSamples else {
        throw .invalidLength("tablet_motion.samples")
    }
    guard m.buttons.count <= TabletMotion.maxButtons else {
        throw .invalidLength("tablet_motion.buttons")
    }
    var samples: [TabletSample] = []
    samples.reserveCapacity(m.samples.count)
    for raw in m.samples {
        samples.append(try decodeTabletSample(raw))
    }
    let tip: TabletTip? = m.hasTip ? decodeTabletTip(m.tip) : nil
    var buttons: [TabletButtonChange] = []
    buttons.reserveCapacity(m.buttons.count)
    for raw in m.buttons {
        buttons.append(try decodeTabletButtonChange(raw))
    }
    return try TabletMotion(samples: samples, tip: tip, buttons: buttons)
}

private func decodeTabletFrame(_ m: Skiff_TabletFrame) throws(ProtocolError) -> TabletFrame {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3)
    guard let event = m.event else { throw .missingOneof("tablet_frame.event") }
    switch event {
    case .proximityIn(let p):
        return .proximityIn(try decodeTabletProximityIn(p))
    case .motion(let mot):
        return .motion(try decodeTabletMotion(mot))
    case .proximityOut(let o):
        try checkUnknownFields(o.unknownFields)
        return .proximityOut
    }
}

private func decodeLink(_ m: Skiff_Link) throws(ProtocolError) -> Link {
    try checkUnknownFields(m.unknownFields, knownFields: 1...1)
    guard m.hasURL else { throw .missingRequired("link.url") }
    return try Link(m.url)
}

private func decodeFailure(_ m: Skiff_Failure) throws(ProtocolError) -> Failure {
    try checkUnknownFields(m.unknownFields, knownFields: 1...1)
    guard m.hasDetail else { throw .missingRequired("failure.detail") }
    return try Failure(m.detail)
}

private func decodeOpen(_ m: Skiff_Open) throws(ProtocolError) -> Open {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3)
    guard m.hasCapability else { throw .missingRequired("open.capability") }
    guard m.hasCodec else { throw .missingRequired("open.codec") }
    guard m.hasSchema else { throw .missingRequired("open.schema") }
    return Open(
        capability: try Capability(data: m.capability),
        codec: try Codec(m.codec),
        schema: try SchemaDigest(data: m.schema)
    )
}

private func decodeCursorImage(_ m: Skiff_CursorImage) throws(ProtocolError) -> CursorImage {
    try checkUnknownFields(m.unknownFields, knownFields: 1...5)
    guard m.hasWidth else { throw .missingRequired("cursor_image.width") }
    guard m.hasHeight else { throw .missingRequired("cursor_image.height") }
    guard m.hasHotX else { throw .missingRequired("cursor_image.hot_x") }
    guard m.hasHotY else { throw .missingRequired("cursor_image.hot_y") }
    guard m.hasBgra else { throw .missingRequired("cursor_image.bgra") }
    return try CursorImage(
        width: m.width,
        height: m.height,
        hotX: m.hotX,
        hotY: m.hotY,
        bgra: m.bgra
    )
}

private func decodeCursor(_ m: Skiff_Cursor) throws(ProtocolError) -> Cursor {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard let isCase = m.is else { throw .missingOneof("cursor.is") }
    switch isCase {
    case .hidden(let h):
        try checkUnknownFields(h.unknownFields)
        return .hidden
    case .image(let img):
        return .image(try decodeCursorImage(img))
    }
}

private func decodeRepresentation(_ m: Skiff_Representation) throws(ProtocolError) -> Representation {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3)
    guard m.hasMime else { throw .missingRequired("representation.mime") }
    let mime = try MimeType(m.mime)
    guard let content = m.content else { throw .missingOneof("representation.content") }
    let payload: RepresentationPayload
    switch content {
    case .text(let s): payload = .text(s)
    case .data(let d): payload = .bytes(d)
    }
    return try Representation(mime: mime, payload: payload)
}

private func decodeSelection(_ m: Skiff_Selection) throws(ProtocolError) -> Selection {
    try checkUnknownFields(m.unknownFields, knownFields: 1...1)
    guard (Selection.minItems...Selection.maxItems).contains(m.representations.count) else {
        throw .invalidLength("selection.representations")
    }
    var reps: [Representation] = []
    reps.reserveCapacity(m.representations.count)
    for raw in m.representations {
        reps.append(try decodeRepresentation(raw))
    }
    return try Selection(representations: reps)
}

private func decodeEnded(_ m: Skiff_Ended) throws(ProtocolError) -> Ended {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard let why = m.why else { throw .missingOneof("ended.why") }
    switch why {
    case .displaced(let d):
        try checkUnknownFields(d.unknownFields)
        return .displaced
    case .refused(let r):
        try checkUnknownFields(r.unknownFields, knownFields: 1...1)
        guard r.hasDetail else { throw .missingRequired("refused.detail") }
        return .refused(try Failure(r.detail))
    }
}

private func decodeAudioPacket(_ m: Skiff_AudioPacket) throws(ProtocolError) -> AudioPacket {
    try checkUnknownFields(m.unknownFields, knownFields: 1...4, enumFields: [3])
    guard m.hasPtsUs else { throw .missingRequired("audio_packet.pts_us") }
    guard m.hasSamples else { throw .missingRequired("audio_packet.samples") }
    guard m.hasChannels else { throw .missingRequired("audio_packet.channels") }
    guard m.hasOpus else { throw .missingRequired("audio_packet.opus") }
    let samples = try AudioSamples(samples: m.samples)
    return try AudioPacket(
        ptsUs: m.ptsUs,
        samples: samples,
        channels: decodeAudioChannels(m.channels),
        opus: m.opus
    )
}

private func decodeAudioWish(_ m: Skiff_AudioWish) throws(ProtocolError) -> AudioWish {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard let isCase = m.is else { throw .missingOneof("audio_wish.is") }
    switch isCase {
    case .off(let o):
        try checkUnknownFields(o.unknownFields)
        return .off
    case .on(let o):
        try checkUnknownFields(o.unknownFields)
        return .on
    }
}

private func decodeMicWish(_ m: Skiff_MicWish) throws(ProtocolError) -> MicWish {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard let isCase = m.is else { throw .missingOneof("mic_wish.is") }
    switch isCase {
    case .off(let o):
        try checkUnknownFields(o.unknownFields)
        return .off
    case .on(let o):
        try checkUnknownFields(o.unknownFields)
        return .on
    }
}

private func decodeAudioStatus(_ m: Skiff_AudioStatus) throws(ProtocolError) -> AudioStatus {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3)
    guard let isCase = m.is else { throw .missingOneof("audio_status.is") }
    switch isCase {
    case .off(let o):
        try checkUnknownFields(o.unknownFields)
        return .off
    case .active(let o):
        try checkUnknownFields(o.unknownFields)
        return .active
    case .unavailable(let f):
        return .unavailable(try decodeFailure(f))
    }
}

private func decodePoint(_ m: Skiff_Point) throws(ProtocolError) -> Point {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard m.hasX else { throw .missingRequired("point.x") }
    guard m.hasY else { throw .missingRequired("point.y") }
    return try Point(x: m.x, y: m.y)
}

private func decodeButtonChange(_ m: Skiff_ButtonChange) throws(ProtocolError) -> ButtonChange {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2, enumFields: [1, 2])
    guard m.hasButton else { throw .missingRequired("button_change.button") }
    guard m.hasState else { throw .missingRequired("button_change.state") }
    return ButtonChange(
        button: decodeButton(m.button),
        state: decodeButtonState(m.state)
    )
}

private func decodeContinuousScroll(_ m: Skiff_ContinuousScroll) throws(ProtocolError) -> ContinuousScroll {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3, enumFields: [3])
    guard m.hasDx else { throw .missingRequired("continuous_scroll.dx") }
    guard m.hasDy else { throw .missingRequired("continuous_scroll.dy") }
    let phase: ScrollPhase? = m.hasPhase ? decodeScrollPhase(m.phase) : nil
    return try ContinuousScroll(dx: m.dx, dy: m.dy, phase: phase)
}

private func decodeDiscreteScroll(_ m: Skiff_DiscreteScroll) throws(ProtocolError) -> DiscreteScroll {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard m.hasDx120 else { throw .missingRequired("discrete_scroll.dx_120") }
    guard m.hasDy120 else { throw .missingRequired("discrete_scroll.dy_120") }
    return try DiscreteScroll(dx120: m.dx120, dy120: m.dy120)
}

private func decodeScroll(_ m: Skiff_Scroll) throws(ProtocolError) -> Scroll {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard let kind = m.kind else { throw .missingOneof("scroll.kind") }
    switch kind {
    case .continuous(let c):
        return .continuous(try decodeContinuousScroll(c))
    case .discrete(let d):
        return .discrete(try decodeDiscreteScroll(d))
    }
}

private func decodePointerFrame(_ m: Skiff_PointerFrame) throws(ProtocolError) -> PointerFrame {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3)
    guard m.buttons.count <= PointerFrame.maxButtons else {
        throw .invalidLength("pointer_frame.buttons")
    }
    let at: Point? = m.hasAt ? try decodePoint(m.at) : nil
    var buttons: [ButtonChange] = []
    buttons.reserveCapacity(m.buttons.count)
    for raw in m.buttons {
        buttons.append(try decodeButtonChange(raw))
    }
    let scroll: Scroll? = m.hasScroll ? try decodeScroll(m.scroll) : nil
    return try PointerFrame(at: at, buttons: buttons, scroll: scroll)
}

private func decodeKeyboardEnter(_ m: Skiff_KeyboardEnter) throws(ProtocolError) -> KeyboardEnter {
    try checkUnknownFields(
        m.unknownFields,
        knownFields: 1...2,
        enumFields: [1, 2],
        packedEnumFields: [1, 2]
    )
    var pressed: [KeyUsage] = []
    pressed.reserveCapacity(m.pressed.count)
    for raw in m.pressed {
        pressed.append(try decodeKeyUsage(raw))
    }
    let locked = m.locked.map(decodeLock)
    return try KeyboardEnter(pressed: pressed, locked: locked)
}

private func decodeKey(_ m: Skiff_Key) throws(ProtocolError) -> Key {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2, enumFields: [1, 2])
    guard m.hasUsage else { throw .missingRequired("key.usage") }
    guard m.hasState else { throw .missingRequired("key.state") }
    return Key(
        usage: try decodeKeyUsage(m.usage),
        state: decodeKeyState(m.state)
    )
}

private func decodeTextCommit(_ m: Skiff_TextCommit) throws(ProtocolError) -> TextCommit {
    try checkUnknownFields(m.unknownFields, knownFields: 1...1)
    guard m.hasText else { throw .missingRequired("text_commit.text") }
    return try TextCommit(m.text)
}

private func decodeTextDelete(_ m: Skiff_TextDelete) throws(ProtocolError) -> TextDelete {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard m.hasBefore else { throw .missingRequired("text_delete.before") }
    guard m.hasAfter else { throw .missingRequired("text_delete.after") }
    return try TextDelete(before: m.before, after: m.after)
}

private func decodeDisplayWish(_ m: Skiff_DisplayWish) throws(ProtocolError) -> DisplayWish {
    try checkUnknownFields(m.unknownFields, knownFields: 1...3)
    guard m.hasWidth else { throw .missingRequired("display_wish.width") }
    guard m.hasHeight else { throw .missingRequired("display_wish.height") }
    guard m.hasScale120 else { throw .missingRequired("display_wish.scale_120") }
    return try DisplayWish(width: m.width, height: m.height, scale120: m.scale120)
}

private func decodeHolds(_ m: Skiff_Holds) throws(ProtocolError) -> Holds {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard let isCase = m.is else { throw .missingOneof("holds.is") }
    switch isCase {
    case .nothing(let n):
        try checkUnknownFields(n.unknownFields)
        return .nothing
    case .through(let version):
        return .through(version)
    }
}

private func decodeWatch(_ m: Skiff_Watch) throws(ProtocolError) -> Watch {
    try checkUnknownFields(m.unknownFields, knownFields: 1...1)
    guard m.hasHolds else { throw .missingRequired("watch.holds") }
    return Watch(holds: try decodeHolds(m.holds))
}

private func decodeTook(_ m: Skiff_Took) throws(ProtocolError) -> Took {
    try checkUnknownFields(m.unknownFields, knownFields: 1...1)
    guard m.hasVersion else { throw .missingRequired("took.version") }
    return Took(version: m.version)
}

private func decodeRelayEnded(_ m: Skiff_RelayEnded) throws(ProtocolError) -> RelayEnded {
    try checkUnknownFields(m.unknownFields, knownFields: 1...5)
    guard let why = m.why else { throw .missingOneof("relay_ended.why") }
    switch why {
    case .noDoor(let n):
        try checkUnknownFields(n.unknownFields)
        return .noDoor
    case .ssh(let f):
        return .ssh(try decodeFailure(f))
    case .controlEnded(let f):
        return .controlEnded(try decodeFailure(f))
    case .laneRefused(let f):
        return .laneRefused(try decodeFailure(f))
    case .malformed(let f):
        return .malformed(try decodeFailure(f))
    }
}

private func decodeOpeningMessage(_ m: Skiff_Opening) throws(ProtocolError) -> Opening {
    try checkUnknownFields(m.unknownFields, knownFields: 1...4)
    guard let isCase = m.is else { throw .missingOneof("opening.is") }
    switch isCase {
    case .join(let j):
        try checkUnknownFields(j.unknownFields)
        return .join
    case .stats(let s):
        try checkUnknownFields(s.unknownFields)
        return .stats
    case .screenshot(let s):
        try checkUnknownFields(s.unknownFields)
        return .screenshot
    case .open(let l):
        return .open(try decodeLink(l))
    }
}

private func decodeAnswerMessage(_ m: Skiff_Answer) throws(ProtocolError) -> Answer {
    try checkUnknownFields(m.unknownFields, knownFields: 1...4, enumFields: [3])
    guard let isCase = m.is else { throw .missingOneof("answer.is") }
    switch isCase {
    case .statsJson(let s):
        return .statsJson(try StatsJson(s))
    case .png(let d):
        return .png(try Png(d))
    case .told(let t):
        return .told(decodeTold(t))
    case .failed(let f):
        return .failed(try decodeFailure(f))
    }
}

private func decodeDownMessage(_ m: Skiff_Down) throws(ProtocolError) -> Down {
    try checkUnknownFields(m.unknownFields, knownFields: 1...9)
    guard let isCase = m.is else { throw .missingOneof("down.is") }
    switch isCase {
    case .open(let o):
        return .open(try decodeOpen(o))
    case .laneAttached(let a):
        try checkUnknownFields(a.unknownFields)
        return .laneAttached
    case .cursor(let c):
        return .cursor(try decodeCursor(c))
    case .selection(let s):
        return .selection(try decodeSelection(s))
    case .link(let l):
        return .link(try decodeLink(l))
    case .ended(let e):
        return .ended(try decodeEnded(e))
    case .audio(let a):
        return .audio(try decodeAudioPacket(a))
    case .audioStatus(let s):
        return .audioStatus(try decodeAudioStatus(s))
    case .micStatus(let s):
        return .micStatus(try decodeAudioStatus(s))
    }
}

private func decodeUpMessage(_ m: Skiff_Up) throws(ProtocolError) -> Up {
    try checkUnknownFields(m.unknownFields, knownFields: 1...15)
    guard let isCase = m.is else { throw .missingOneof("up.is") }
    switch isCase {
    case .pointer(let p):
        return .pointer(try decodePointerFrame(p))
    case .keyboardEnter(let ke):
        return .keyboardEnter(try decodeKeyboardEnter(ke))
    case .key(let k):
        return .key(try decodeKey(k))
    case .leave(let l):
        try checkUnknownFields(l.unknownFields)
        return .leave
    case .textCommit(let tc):
        return .textCommit(try decodeTextCommit(tc))
    case .textDelete(let td):
        return .textDelete(try decodeTextDelete(td))
    case .selection(let s):
        return .selection(try decodeSelection(s))
    case .display(let d):
        return .display(try decodeDisplayWish(d))
    case .watch(let w):
        return .watch(try decodeWatch(w))
    case .unwatch(let u):
        try checkUnknownFields(u.unknownFields)
        return .unwatch
    case .took(let t):
        return .took(try decodeTook(t))
    case .audio(let a):
        return .audio(try decodeAudioWish(a))
    case .mic(let mw):
        return .mic(try decodeMicWish(mw))
    case .micPacket(let p):
        return .micPacket(try decodeAudioPacket(p))
    case .tablet(let tf):
        return .tablet(try decodeTabletFrame(tf))
    }
}

private func decodeLaneOpeningMessage(_ m: Skiff_LaneOpening) throws(ProtocolError) -> LaneOpening {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard m.hasCapability else { throw .missingRequired("lane_opening.capability") }
    guard m.hasHolds else { throw .missingRequired("lane_opening.holds") }
    return LaneOpening(
        capability: try Capability(data: m.capability),
        holds: try decodeHolds(m.holds)
    )
}

private func decodeFrameMessage(_ m: Skiff_Frame) throws(ProtocolError) -> Frame {
    try checkUnknownFields(m.unknownFields, knownFields: 1...4, enumFields: [2])
    guard m.hasVersion else { throw .missingRequired("frame.version") }
    guard m.hasCoding else { throw .missingRequired("frame.coding") }
    guard m.hasPipeUs else { throw .missingRequired("frame.pipe_us") }
    guard m.hasAv1 else { throw .missingRequired("frame.av1") }
    return try Frame(
        version: m.version,
        coding: decodeCoding(m.coding),
        pipeUs: m.pipeUs,
        av1: m.av1
    )
}

private func decodeFromPageMessage(_ m: Skiff_FromPage) throws(ProtocolError) -> FromPage {
    try checkUnknownFields(m.unknownFields, knownFields: 1...2)
    guard let isCase = m.is else { throw .missingOneof("from_page.is") }
    switch isCase {
    case .up(let u):
        return .up(try decodeUpMessage(u))
    case .openLane(let l):
        return .openLane(try decodeLaneOpeningMessage(l))
    }
}

private func decodeToPageMessage(_ m: Skiff_ToPage) throws(ProtocolError) -> ToPage {
    try checkUnknownFields(m.unknownFields, knownFields: 1...4)
    guard let isCase = m.is else { throw .missingOneof("to_page.is") }
    switch isCase {
    case .down(let d):
        return .down(try decodeDownMessage(d))
    case .frame(let f):
        return .frame(try decodeFrameMessage(f))
    case .laneEnded(let le):
        try checkUnknownFields(le.unknownFields)
        return .laneEnded
    case .ended(let e):
        return .ended(try decodeRelayEnded(e))
    }
}

// ---------------------------------------------------------------------------
// WireMessage decode conformances.

extension Opening: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> Opening {
        try decodeOpeningMessage(try decodeProto(Skiff_Opening.self, from: data))
    }
}

extension Answer: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> Answer {
        try decodeAnswerMessage(try decodeProto(Skiff_Answer.self, from: data))
    }
}

extension Down: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> Down {
        try decodeDownMessage(try decodeProto(Skiff_Down.self, from: data))
    }
}

extension Up: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> Up {
        try decodeUpMessage(try decodeProto(Skiff_Up.self, from: data))
    }
}

extension LaneOpening: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> LaneOpening {
        try decodeLaneOpeningMessage(try decodeProto(Skiff_LaneOpening.self, from: data))
    }
}

extension Frame: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> Frame {
        try decodeFrameMessage(try decodeProto(Skiff_Frame.self, from: data))
    }
}

extension FromPage: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> FromPage {
        try decodeFromPageMessage(try decodeProto(Skiff_FromPage.self, from: data))
    }
}

extension ToPage: WireMessage {
    public static func decode(_ data: Data) throws(ProtocolError) -> ToPage {
        try decodeToPageMessage(try decodeProto(Skiff_ToPage.self, from: data))
    }
}
