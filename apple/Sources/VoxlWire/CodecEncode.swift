import Foundation
import SwiftProtobuf

// ---------------------------------------------------------------------------
// Domain-to-protobuf encoding for `proto/voxl.proto`.

private func encodeProto<M: SwiftProtobuf.Message>(_ proto: M) -> Data {
    var options = BinaryEncodingOptions()
    options.useDeterministicOrdering = true
    do {
        return try proto.serializedBytes(options: options)
    } catch {
        preconditionFailure("VoxlWire encoding failed unexpectedly: \(error)")
    }
}

private func encodeKeyUsage(_ key: KeyUsage) -> Voxl_KeyUsage {
    guard let proto = Voxl_KeyUsage(rawValue: Int(key.hid)) else {
        preconditionFailure("KeyUsage \(key) missing from generated Voxl_KeyUsage")
    }
    return proto
}

private func encodeTold(_ value: Told) -> Voxl_Told {
    switch value {
    case .viewer: return .viewer
    case .nobody: return .nobody
    }
}

private func encodeAudioChannels(_ value: AudioChannels) -> Voxl_AudioChannels {
    switch value {
    case .mono: return .mono
    case .stereo: return .stereo
    }
}

private func encodeButton(_ value: Button) -> Voxl_Button {
    switch value {
    case .primary: return .primary
    case .secondary: return .secondary
    case .tertiary: return .tertiary
    case .back: return .back
    case .forward: return .forward
    }
}

private func encodeButtonState(_ value: ButtonState) -> Voxl_ButtonState {
    switch value {
    case .released: return .released
    case .pressed: return .pressed
    }
}

private func encodeScrollPhase(_ value: ScrollPhase) -> Voxl_ScrollPhase {
    switch value {
    case .began: return .began
    case .changed: return .changed
    case .ended: return .ended
    case .cancelled: return .cancelled
    }
}

private func encodeLock(_ value: Lock) -> Voxl_Lock {
    switch value {
    case .caps: return .caps
    case .num: return .num
    }
}

private func encodeKeyState(_ value: KeyState) -> Voxl_KeyState {
    switch value {
    case .released: return .released
    case .pressed: return .pressed
    case .repeated: return .repeated
    }
}

private func encodeCoding(_ value: Coding) -> Voxl_Coding {
    switch value {
    case .key: return .key
    case .delta: return .delta
    }
}

private func encodeLink(_ value: Link) -> Voxl_Link {
    var msg = Voxl_Link()
    msg.url = value.url
    return msg
}

private func encodeFailure(_ value: Failure) -> Voxl_Failure {
    var msg = Voxl_Failure()
    msg.detail = value.detail
    return msg
}

private func encodeOpen(_ value: Open) -> Voxl_Open {
    var msg = Voxl_Open()
    msg.capability = value.capability.data
    msg.codec = value.codec.rawValue
    msg.schema = value.schema.data
    return msg
}

private func encodeCursorImage(_ value: CursorImage) -> Voxl_CursorImage {
    var msg = Voxl_CursorImage()
    msg.width = value.width
    msg.height = value.height
    msg.hotX = value.hotX
    msg.hotY = value.hotY
    msg.bgra = value.bgra
    return msg
}

private func encodeCursor(_ value: Cursor) -> Voxl_Cursor {
    var msg = Voxl_Cursor()
    switch value {
    case .hidden:
        msg.is = .hidden(Voxl_CursorHidden())
    case .image(let image):
        msg.is = .image(encodeCursorImage(image))
    }
    return msg
}

private func encodeRepresentation(_ value: Representation) -> Voxl_Representation {
    var msg = Voxl_Representation()
    msg.mime = value.mime.rawValue
    switch value.payload {
    case .text(let s):
        msg.content = .text(s)
    case .bytes(let d):
        msg.content = .data(d)
    }
    return msg
}

private func encodeSelection(_ value: Selection) -> Voxl_Selection {
    var msg = Voxl_Selection()
    msg.representations = value.representations.map(encodeRepresentation)
    return msg
}

private func encodeEnded(_ value: Ended) -> Voxl_Ended {
    var msg = Voxl_Ended()
    switch value {
    case .displaced:
        msg.why = .displaced(Voxl_Displaced())
    case .refused(let failure):
        var refused = Voxl_Refused()
        refused.detail = failure.detail
        msg.why = .refused(refused)
    }
    return msg
}

private func encodeAudioPacket(_ value: AudioPacket) -> Voxl_AudioPacket {
    var msg = Voxl_AudioPacket()
    msg.ptsUs = value.ptsUs
    msg.samples = value.samples.count
    msg.channels = encodeAudioChannels(value.channels)
    msg.opus = value.opus
    return msg
}

private func encodeAudioWish(_ value: AudioWish) -> Voxl_AudioWish {
    var msg = Voxl_AudioWish()
    switch value {
    case .off: msg.is = .off(Voxl_AudioOff())
    case .on: msg.is = .on(Voxl_AudioOn())
    }
    return msg
}

private func encodeMicWish(_ value: MicWish) -> Voxl_MicWish {
    var msg = Voxl_MicWish()
    switch value {
    case .off: msg.is = .off(Voxl_AudioOff())
    case .on: msg.is = .on(Voxl_AudioOn())
    }
    return msg
}

private func encodeAudioStatus(_ value: AudioStatus) -> Voxl_AudioStatus {
    var msg = Voxl_AudioStatus()
    switch value {
    case .off:
        msg.is = .off(Voxl_AudioOff())
    case .active:
        msg.is = .active(Voxl_AudioOn())
    case .unavailable(let failure):
        msg.is = .unavailable(encodeFailure(failure))
    }
    return msg
}

private func encodePoint(_ value: Point) -> Voxl_Point {
    var msg = Voxl_Point()
    msg.x = value.x
    msg.y = value.y
    return msg
}

private func encodeButtonChange(_ value: ButtonChange) -> Voxl_ButtonChange {
    var msg = Voxl_ButtonChange()
    msg.button = encodeButton(value.button)
    msg.state = encodeButtonState(value.state)
    return msg
}

private func encodeContinuousScroll(_ value: ContinuousScroll) -> Voxl_ContinuousScroll {
    var msg = Voxl_ContinuousScroll()
    msg.dx = value.dx
    msg.dy = value.dy
    if let phase = value.phase {
        msg.phase = encodeScrollPhase(phase)
    }
    return msg
}

private func encodeDiscreteScroll(_ value: DiscreteScroll) -> Voxl_DiscreteScroll {
    var msg = Voxl_DiscreteScroll()
    msg.dx120 = value.dx120
    msg.dy120 = value.dy120
    return msg
}

private func encodeScroll(_ value: Scroll) -> Voxl_Scroll {
    var msg = Voxl_Scroll()
    switch value {
    case .continuous(let c):
        msg.kind = .continuous(encodeContinuousScroll(c))
    case .discrete(let d):
        msg.kind = .discrete(encodeDiscreteScroll(d))
    }
    return msg
}

private func encodePointerFrame(_ value: PointerFrame) -> Voxl_PointerFrame {
    var msg = Voxl_PointerFrame()
    if let at = value.at {
        msg.at = encodePoint(at)
    }
    msg.buttons = value.buttons.map(encodeButtonChange)
    if let scroll = value.scroll {
        msg.scroll = encodeScroll(scroll)
    }
    return msg
}

private func encodeKeyboardEnter(_ value: KeyboardEnter) -> Voxl_KeyboardEnter {
    var msg = Voxl_KeyboardEnter()
    msg.pressed = value.pressed.map(encodeKeyUsage)
    msg.locked = value.locked.map(encodeLock)
    return msg
}

private func encodeKey(_ value: Key) -> Voxl_Key {
    var msg = Voxl_Key()
    msg.usage = encodeKeyUsage(value.usage)
    msg.state = encodeKeyState(value.state)
    return msg
}

private func encodeTextCommit(_ value: TextCommit) -> Voxl_TextCommit {
    var msg = Voxl_TextCommit()
    msg.text = value.text
    return msg
}

private func encodeTextDelete(_ value: TextDelete) -> Voxl_TextDelete {
    var msg = Voxl_TextDelete()
    msg.before = value.before
    msg.after = value.after
    return msg
}

private func encodeDisplayWish(_ value: DisplayWish) -> Voxl_DisplayWish {
    var msg = Voxl_DisplayWish()
    msg.width = value.width
    msg.height = value.height
    msg.scale120 = value.scale120
    return msg
}

private func encodeHolds(_ value: Holds) -> Voxl_Holds {
    var msg = Voxl_Holds()
    switch value {
    case .nothing:
        msg.is = .nothing(Voxl_HoldsNothing())
    case .through(let version):
        msg.is = .through(version)
    }
    return msg
}

private func encodeWatch(_ value: Watch) -> Voxl_Watch {
    var msg = Voxl_Watch()
    msg.holds = encodeHolds(value.holds)
    return msg
}

private func encodeTook(_ value: Took) -> Voxl_Took {
    var msg = Voxl_Took()
    msg.version = value.version
    return msg
}

private func encodeRelayEnded(_ value: RelayEnded) -> Voxl_RelayEnded {
    var msg = Voxl_RelayEnded()
    switch value {
    case .noDoor:
        msg.why = .noDoor(Voxl_NoDoor())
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

private func toProtoOpening(_ value: Opening) -> Voxl_Opening {
    var msg = Voxl_Opening()
    switch value {
    case .join:
        msg.is = .join(Voxl_Join())
    case .stats:
        msg.is = .stats(Voxl_StatsQuery())
    case .screenshot:
        msg.is = .screenshot(Voxl_ScreenshotQuery())
    case .open(let link):
        msg.is = .open(encodeLink(link))
    }
    return msg
}

private func toProtoAnswer(_ value: Answer) -> Voxl_Answer {
    var msg = Voxl_Answer()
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

private func toProtoDown(_ value: Down) -> Voxl_Down {
    var msg = Voxl_Down()
    switch value {
    case .open(let o):
        msg.is = .open(encodeOpen(o))
    case .laneAttached:
        msg.is = .laneAttached(Voxl_LaneAttached())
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

private func toProtoUp(_ value: Up) -> Voxl_Up {
    var msg = Voxl_Up()
    switch value {
    case .pointer(let p):
        msg.is = .pointer(encodePointerFrame(p))
    case .keyboardEnter(let ke):
        msg.is = .keyboardEnter(encodeKeyboardEnter(ke))
    case .key(let k):
        msg.is = .key(encodeKey(k))
    case .leave:
        msg.is = .leave(Voxl_Leave())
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
        msg.is = .unwatch(Voxl_Unwatch())
    case .took(let t):
        msg.is = .took(encodeTook(t))
    case .audio(let a):
        msg.is = .audio(encodeAudioWish(a))
    case .mic(let m):
        msg.is = .mic(encodeMicWish(m))
    case .micPacket(let p):
        msg.is = .micPacket(encodeAudioPacket(p))
    }
    return msg
}

private func toProtoLaneOpening(_ value: LaneOpening) -> Voxl_LaneOpening {
    var msg = Voxl_LaneOpening()
    msg.capability = value.capability.data
    msg.holds = encodeHolds(value.holds)
    return msg
}

private func toProtoFrame(_ value: Frame) -> Voxl_Frame {
    var msg = Voxl_Frame()
    msg.version = value.version
    msg.coding = encodeCoding(value.coding)
    msg.pipeUs = value.pipeUs
    msg.av1 = value.av1
    return msg
}

private func toProtoFromPage(_ value: FromPage) -> Voxl_FromPage {
    var msg = Voxl_FromPage()
    switch value {
    case .up(let u):
        msg.is = .up(toProtoUp(u))
    case .openLane(let l):
        msg.is = .openLane(toProtoLaneOpening(l))
    }
    return msg
}

private func toProtoToPage(_ value: ToPage) -> Voxl_ToPage {
    var msg = Voxl_ToPage()
    switch value {
    case .down(let d):
        msg.is = .down(toProtoDown(d))
    case .frame(let f):
        msg.is = .frame(toProtoFrame(f))
    case .laneEnded:
        msg.is = .laneEnded(Voxl_LaneEnded())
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
