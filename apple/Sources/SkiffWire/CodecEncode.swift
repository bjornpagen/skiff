import Foundation
import SwiftProtobuf

// ---------------------------------------------------------------------------
// Domain-to-protobuf encoding for `proto/skiff.proto`.

private func encodeProto<M: SwiftProtobuf.Message>(_ proto: M) -> Data {
    var options = BinaryEncodingOptions()
    options.useDeterministicOrdering = true
    do {
        return try proto.serializedBytes(options: options)
    } catch {
        preconditionFailure("SkiffWire encoding failed unexpectedly: \(error)")
    }
}

private func encodeKeyUsage(_ key: KeyUsage) -> Skiff_KeyUsage {
    guard let proto = Skiff_KeyUsage(rawValue: Int(key.hid)) else {
        preconditionFailure("KeyUsage \(key) missing from generated Skiff_KeyUsage")
    }
    return proto
}

private func encodeTold(_ value: Told) -> Skiff_Told {
    switch value {
    case .viewer: return .viewer
    case .nobody: return .nobody
    }
}

private func encodeAudioChannels(_ value: AudioChannels) -> Skiff_AudioChannels {
    switch value {
    case .mono: return .mono
    case .stereo: return .stereo
    }
}

private func encodeButton(_ value: Button) -> Skiff_Button {
    switch value {
    case .primary: return .primary
    case .secondary: return .secondary
    case .tertiary: return .tertiary
    case .back: return .back
    case .forward: return .forward
    }
}

private func encodeButtonState(_ value: ButtonState) -> Skiff_ButtonState {
    switch value {
    case .released: return .released
    case .pressed: return .pressed
    }
}

private func encodeScrollPhase(_ value: ScrollPhase) -> Skiff_ScrollPhase {
    switch value {
    case .began: return .began
    case .changed: return .changed
    case .ended: return .ended
    case .cancelled: return .cancelled
    }
}

private func encodeLock(_ value: Lock) -> Skiff_Lock {
    switch value {
    case .caps: return .caps
    case .num: return .num
    }
}

private func encodeKeyState(_ value: KeyState) -> Skiff_KeyState {
    switch value {
    case .released: return .released
    case .pressed: return .pressed
    case .repeated: return .repeated
    }
}

private func encodeCoding(_ value: Coding) -> Skiff_Coding {
    switch value {
    case .key: return .key
    case .delta: return .delta
    }
}

private func encodeTabletTool(_ value: TabletTool) -> Skiff_TabletTool {
    switch value {
    case .pen: return .pen
    case .eraser: return .eraser
    }
}

private func encodeTabletButton(_ value: TabletButton) -> Skiff_TabletButton {
    switch value {
    case .stylus: return .stylus
    case .stylus2: return .stylus2
    case .stylus3: return .stylus3
    }
}

private func encodeTabletTip(_ value: TabletTip) -> Skiff_TabletTip {
    switch value {
    case .up: return .up
    case .down: return .down
    }
}

private func encodeTabletButtonChange(_ value: TabletButtonChange) -> Skiff_TabletButtonChange {
    var msg = Skiff_TabletButtonChange()
    msg.button = encodeTabletButton(value.button)
    msg.state = encodeButtonState(value.state)
    return msg
}

private func encodeTabletSample(_ value: TabletSample) -> Skiff_TabletSample {
    var msg = Skiff_TabletSample()
    msg.at = encodePoint(value.at)
    msg.pressure = UInt32(value.pressure)
    msg.distance = UInt32(value.distance)
    msg.tiltX256 = value.tiltX256
    msg.tiltY256 = value.tiltY256
    msg.rotation256 = value.rotation256
    msg.dtUs = value.dtUs
    return msg
}

private func encodeTabletProximityIn(_ value: TabletProximityIn) -> Skiff_TabletProximityIn {
    var msg = Skiff_TabletProximityIn()
    msg.tool = encodeTabletTool(value.tool)
    msg.pose = encodeTabletSample(value.pose)
    return msg
}

private func encodeTabletMotion(_ value: TabletMotion) -> Skiff_TabletMotion {
    var msg = Skiff_TabletMotion()
    msg.samples = value.samples.map(encodeTabletSample)
    if let tip = value.tip {
        msg.tip = encodeTabletTip(tip)
    }
    msg.buttons = value.buttons.map(encodeTabletButtonChange)
    return msg
}

private func encodeTabletFrame(_ value: TabletFrame) -> Skiff_TabletFrame {
    var msg = Skiff_TabletFrame()
    switch value {
    case .proximityIn(let p):
        msg.event = .proximityIn(encodeTabletProximityIn(p))
    case .motion(let m):
        msg.event = .motion(encodeTabletMotion(m))
    case .proximityOut:
        msg.event = .proximityOut(Skiff_TabletProximityOut())
    }
    return msg
}

private func encodeLink(_ value: Link) -> Skiff_Link {
    var msg = Skiff_Link()
    msg.url = value.url
    return msg
}

private func encodeFailure(_ value: Failure) -> Skiff_Failure {
    var msg = Skiff_Failure()
    msg.detail = value.detail
    return msg
}

private func encodeOpen(_ value: Open) -> Skiff_Open {
    var msg = Skiff_Open()
    msg.capability = value.capability.data
    msg.codec = value.codec.rawValue
    msg.schema = value.schema.data
    return msg
}

private func encodeCursorImage(_ value: CursorImage) -> Skiff_CursorImage {
    var msg = Skiff_CursorImage()
    msg.width = value.width
    msg.height = value.height
    msg.hotX = value.hotX
    msg.hotY = value.hotY
    msg.bgra = value.bgra
    return msg
}

private func encodeCursor(_ value: Cursor) -> Skiff_Cursor {
    var msg = Skiff_Cursor()
    switch value {
    case .hidden:
        msg.is = .hidden(Skiff_CursorHidden())
    case .image(let image):
        msg.is = .image(encodeCursorImage(image))
    }
    return msg
}

private func encodeRepresentation(_ value: Representation) -> Skiff_Representation {
    var msg = Skiff_Representation()
    msg.mime = value.mime.rawValue
    switch value.payload {
    case .text(let s):
        msg.content = .text(s)
    case .bytes(let d):
        msg.content = .data(d)
    }
    return msg
}

private func encodeSelection(_ value: Selection) -> Skiff_Selection {
    var msg = Skiff_Selection()
    msg.representations = value.representations.map(encodeRepresentation)
    return msg
}

private func encodeEnded(_ value: Ended) -> Skiff_Ended {
    var msg = Skiff_Ended()
    switch value {
    case .displaced:
        msg.why = .displaced(Skiff_Displaced())
    case .refused(let failure):
        var refused = Skiff_Refused()
        refused.detail = failure.detail
        msg.why = .refused(refused)
    }
    return msg
}

private func encodeAudioPacket(_ value: AudioPacket) -> Skiff_AudioPacket {
    var msg = Skiff_AudioPacket()
    msg.ptsUs = value.ptsUs
    msg.samples = value.samples.count
    msg.channels = encodeAudioChannels(value.channels)
    msg.opus = value.opus
    return msg
}

private func encodeAudioWish(_ value: AudioWish) -> Skiff_AudioWish {
    var msg = Skiff_AudioWish()
    switch value {
    case .off: msg.is = .off(Skiff_AudioOff())
    case .on: msg.is = .on(Skiff_AudioOn())
    }
    return msg
}

private func encodeMicWish(_ value: MicWish) -> Skiff_MicWish {
    var msg = Skiff_MicWish()
    switch value {
    case .off: msg.is = .off(Skiff_AudioOff())
    case .on: msg.is = .on(Skiff_AudioOn())
    }
    return msg
}

private func encodeAudioStatus(_ value: AudioStatus) -> Skiff_AudioStatus {
    var msg = Skiff_AudioStatus()
    switch value {
    case .off:
        msg.is = .off(Skiff_AudioOff())
    case .active:
        msg.is = .active(Skiff_AudioOn())
    case .unavailable(let failure):
        msg.is = .unavailable(encodeFailure(failure))
    }
    return msg
}

private func encodePoint(_ value: Point) -> Skiff_Point {
    var msg = Skiff_Point()
    msg.x = value.x
    msg.y = value.y
    return msg
}

private func encodeButtonChange(_ value: ButtonChange) -> Skiff_ButtonChange {
    var msg = Skiff_ButtonChange()
    msg.button = encodeButton(value.button)
    msg.state = encodeButtonState(value.state)
    return msg
}

private func encodeContinuousScroll(_ value: ContinuousScroll) -> Skiff_ContinuousScroll {
    var msg = Skiff_ContinuousScroll()
    msg.dx = value.dx
    msg.dy = value.dy
    if let phase = value.phase {
        msg.phase = encodeScrollPhase(phase)
    }
    return msg
}

private func encodeDiscreteScroll(_ value: DiscreteScroll) -> Skiff_DiscreteScroll {
    var msg = Skiff_DiscreteScroll()
    msg.dx120 = value.dx120
    msg.dy120 = value.dy120
    return msg
}

private func encodeScroll(_ value: Scroll) -> Skiff_Scroll {
    var msg = Skiff_Scroll()
    switch value {
    case .continuous(let c):
        msg.kind = .continuous(encodeContinuousScroll(c))
    case .discrete(let d):
        msg.kind = .discrete(encodeDiscreteScroll(d))
    }
    return msg
}

private func encodePointerFrame(_ value: PointerFrame) -> Skiff_PointerFrame {
    var msg = Skiff_PointerFrame()
    if let at = value.at {
        msg.at = encodePoint(at)
    }
    msg.buttons = value.buttons.map(encodeButtonChange)
    if let scroll = value.scroll {
        msg.scroll = encodeScroll(scroll)
    }
    return msg
}

private func encodeKeyboardEnter(_ value: KeyboardEnter) -> Skiff_KeyboardEnter {
    var msg = Skiff_KeyboardEnter()
    msg.pressed = value.pressed.map(encodeKeyUsage)
    msg.locked = value.locked.map(encodeLock)
    return msg
}

private func encodeKey(_ value: Key) -> Skiff_Key {
    var msg = Skiff_Key()
    msg.usage = encodeKeyUsage(value.usage)
    msg.state = encodeKeyState(value.state)
    return msg
}

private func encodeTextCommit(_ value: TextCommit) -> Skiff_TextCommit {
    var msg = Skiff_TextCommit()
    msg.text = value.text
    return msg
}

private func encodeTextDelete(_ value: TextDelete) -> Skiff_TextDelete {
    var msg = Skiff_TextDelete()
    msg.before = value.before
    msg.after = value.after
    return msg
}

private func encodeDisplayWish(_ value: DisplayWish) -> Skiff_DisplayWish {
    var msg = Skiff_DisplayWish()
    msg.width = value.width
    msg.height = value.height
    msg.scale120 = value.scale120
    return msg
}

private func encodeHolds(_ value: Holds) -> Skiff_Holds {
    var msg = Skiff_Holds()
    switch value {
    case .nothing:
        msg.is = .nothing(Skiff_HoldsNothing())
    case .through(let version):
        msg.is = .through(version)
    }
    return msg
}

private func encodeWatch(_ value: Watch) -> Skiff_Watch {
    var msg = Skiff_Watch()
    msg.holds = encodeHolds(value.holds)
    return msg
}

private func encodeTook(_ value: Took) -> Skiff_Took {
    var msg = Skiff_Took()
    msg.version = value.version
    return msg
}

private func encodeRelayEnded(_ value: RelayEnded) -> Skiff_RelayEnded {
    var msg = Skiff_RelayEnded()
    switch value {
    case .noDoor:
        msg.why = .noDoor(Skiff_NoDoor())
    case .ssh(let f):
        msg.why = .ssh(encodeFailure(f))
    case .controlEnded(let f):
        msg.why = .controlEnded(encodeFailure(f))
    case .laneRefused(let f):
        msg.why = .laneRefused(encodeFailure(f))
    case .malformed(let f):
        msg.why = .malformed(encodeFailure(f))
    }
    return msg
}

private func toProtoOpening(_ value: Opening) -> Skiff_Opening {
    var msg = Skiff_Opening()
    switch value {
    case .join:
        msg.is = .join(Skiff_Join())
    case .stats:
        msg.is = .stats(Skiff_StatsQuery())
    case .screenshot:
        msg.is = .screenshot(Skiff_ScreenshotQuery())
    case .open(let link):
        msg.is = .open(encodeLink(link))
    }
    return msg
}

private func toProtoAnswer(_ value: Answer) -> Skiff_Answer {
    var msg = Skiff_Answer()
    switch value {
    case .statsJson(let s):
        msg.is = .statsJson(s.rawValue)
    case .png(let p):
        msg.is = .png(p.data)
    case .told(let t):
        msg.is = .told(encodeTold(t))
    case .failed(let f):
        msg.is = .failed(encodeFailure(f))
    }
    return msg
}

private func toProtoDown(_ value: Down) -> Skiff_Down {
    var msg = Skiff_Down()
    switch value {
    case .open(let o):
        msg.is = .open(encodeOpen(o))
    case .laneAttached:
        msg.is = .laneAttached(Skiff_LaneAttached())
    case .cursor(let c):
        msg.is = .cursor(encodeCursor(c))
    case .selection(let s):
        msg.is = .selection(encodeSelection(s))
    case .link(let l):
        msg.is = .link(encodeLink(l))
    case .ended(let e):
        msg.is = .ended(encodeEnded(e))
    case .audio(let a):
        msg.is = .audio(encodeAudioPacket(a))
    case .audioStatus(let s):
        msg.is = .audioStatus(encodeAudioStatus(s))
    case .micStatus(let s):
        msg.is = .micStatus(encodeAudioStatus(s))
    }
    return msg
}

private func toProtoUp(_ value: Up) -> Skiff_Up {
    var msg = Skiff_Up()
    switch value {
    case .pointer(let p):
        msg.is = .pointer(encodePointerFrame(p))
    case .keyboardEnter(let ke):
        msg.is = .keyboardEnter(encodeKeyboardEnter(ke))
    case .key(let k):
        msg.is = .key(encodeKey(k))
    case .leave:
        msg.is = .leave(Skiff_Leave())
    case .textCommit(let tc):
        msg.is = .textCommit(encodeTextCommit(tc))
    case .textDelete(let td):
        msg.is = .textDelete(encodeTextDelete(td))
    case .selection(let s):
        msg.is = .selection(encodeSelection(s))
    case .display(let d):
        msg.is = .display(encodeDisplayWish(d))
    case .watch(let w):
        msg.is = .watch(encodeWatch(w))
    case .unwatch:
        msg.is = .unwatch(Skiff_Unwatch())
    case .took(let t):
        msg.is = .took(encodeTook(t))
    case .audio(let a):
        msg.is = .audio(encodeAudioWish(a))
    case .mic(let m):
        msg.is = .mic(encodeMicWish(m))
    case .micPacket(let p):
        msg.is = .micPacket(encodeAudioPacket(p))
    case .tablet(let tf):
        msg.is = .tablet(encodeTabletFrame(tf))
    }
    return msg
}

private func toProtoLaneOpening(_ value: LaneOpening) -> Skiff_LaneOpening {
    var msg = Skiff_LaneOpening()
    msg.capability = value.capability.data
    msg.holds = encodeHolds(value.holds)
    return msg
}

private func toProtoFrame(_ value: Frame) -> Skiff_Frame {
    var msg = Skiff_Frame()
    msg.version = value.version
    msg.coding = encodeCoding(value.coding)
    msg.pipeUs = value.pipeUs
    msg.av1 = value.av1
    return msg
}

private func toProtoFromPage(_ value: FromPage) -> Skiff_FromPage {
    var msg = Skiff_FromPage()
    switch value {
    case .up(let u):
        msg.is = .up(toProtoUp(u))
    case .openLane(let l):
        msg.is = .openLane(toProtoLaneOpening(l))
    }
    return msg
}

private func toProtoToPage(_ value: ToPage) -> Skiff_ToPage {
    var msg = Skiff_ToPage()
    switch value {
    case .down(let d):
        msg.is = .down(toProtoDown(d))
    case .frame(let f):
        msg.is = .frame(toProtoFrame(f))
    case .laneEnded:
        msg.is = .laneEnded(Skiff_LaneEnded())
    case .ended(let e):
        msg.is = .ended(encodeRelayEnded(e))
    }
    return msg
}

// ---------------------------------------------------------------------------
// WireMessage encode conformances.

public extension Opening {
    func encode() -> Data { encodeProto(toProtoOpening(self)) }
}

public extension Answer {
    func encode() -> Data { encodeProto(toProtoAnswer(self)) }
}

public extension Down {
    func encode() -> Data { encodeProto(toProtoDown(self)) }
}

public extension Up {
    func encode() -> Data { encodeProto(toProtoUp(self)) }
}

public extension LaneOpening {
    func encode() -> Data { encodeProto(toProtoLaneOpening(self)) }
}

public extension Frame {
    func encode() -> Data { encodeProto(toProtoFrame(self)) }
}

public extension FromPage {
    func encode() -> Data { encodeProto(toProtoFromPage(self)) }
}

public extension ToPage {
    func encode() -> Data { encodeProto(toProtoToPage(self)) }
}
