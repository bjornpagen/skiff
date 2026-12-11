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

private func encodeStreamWish(_ value: StreamWish) -> Skiff_StreamWish {
    switch value {
    case .off: return .off
    case .on: return .on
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

private func encodeScrollMovePhase(_ value: ScrollMovePhase) -> Skiff_ScrollMovePhase {
    switch value {
    case .began: return .began
    case .changed: return .changed
    }
}

private func encodeScrollStop(_ value: ScrollStop) -> Skiff_ScrollStop {
    switch value {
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

private func encodeTabletGesture(_ value: TabletGesture) -> Skiff_TabletGesture {
    switch value {
    case .doubleTap: return .doubleTap
    }
}

private func encodeDeliver(_ value: Deliver) -> Skiff_Deliver {
    var msg = Skiff_Deliver()
    switch value.payload {
    case .text(let text):
        msg.payload = .text(text)
    case .png(let png):
        msg.payload = .png(png)
    }
    msg.submit = value.submit
    if let target = value.target {
        msg.target = target
    }
    return msg
}

private func encodeTabletButtonChange(_ value: TabletButtonChange) -> Skiff_TabletButtonChange {
    var msg = Skiff_TabletButtonChange()
    msg.button = encodeTabletButton(value.button)
    msg.state = encodeButtonState(value.state)
    return msg
}

private func encodeHoverPose(_ value: HoverPose) -> Skiff_HoverPose {
    var msg = Skiff_HoverPose()
    msg.at = encodePoint(value.at)
    msg.distance = value.distance
    msg.tiltX256 = value.tiltX256
    msg.tiltY256 = value.tiltY256
    msg.rotation256 = value.rotation256
    msg.dtUs = value.dtUs
    return msg
}

private func encodeContactPose(_ value: ContactPose) -> Skiff_ContactPose {
    var msg = Skiff_ContactPose()
    msg.at = encodePoint(value.at)
    msg.pressure = value.pressure
    msg.tiltX256 = value.tiltX256
    msg.tiltY256 = value.tiltY256
    msg.rotation256 = value.rotation256
    msg.dtUs = value.dtUs
    return msg
}

private func encodeTabletPose(_ value: TabletPose) -> Skiff_TabletPose {
    var msg = Skiff_TabletPose()
    switch value {
    case .hover(let h):
        msg.state = .hover(encodeHoverPose(h))
    case .contact(let c):
        msg.state = .contact(encodeContactPose(c))
    }
    return msg
}

private func encodeTabletProximityIn(_ value: TabletProximityIn) -> Skiff_TabletProximityIn {
    var msg = Skiff_TabletProximityIn()
    msg.tool = encodeTabletTool(value.tool)
    msg.pose = encodeTabletPose(value.pose)
    return msg
}

private func encodeTabletPoses(_ value: TabletPoses) -> Skiff_TabletPoses {
    var msg = Skiff_TabletPoses()
    msg.poses = value.poses.map(encodeTabletPose)
    msg.buttons = value.buttons.map(encodeTabletButtonChange)
    return msg
}

private func encodeTabletButtons(_ value: TabletButtons) -> Skiff_TabletButtons {
    var msg = Skiff_TabletButtons()
    msg.buttons = value.buttons.map(encodeTabletButtonChange)
    return msg
}

private func encodeTabletUpdate(_ value: TabletUpdate) -> Skiff_TabletUpdate {
    var msg = Skiff_TabletUpdate()
    switch value {
    case .poses(let p):
        msg.is = .poses(encodeTabletPoses(p))
    case .buttons(let b):
        msg.is = .buttons(encodeTabletButtons(b))
    }
    return msg
}

private func encodeTabletFrame(_ value: TabletFrame) -> Skiff_TabletFrame {
    var msg = Skiff_TabletFrame()
    switch value {
    case .proximityIn(let p):
        msg.event = .proximityIn(encodeTabletProximityIn(p))
    case .update(let u):
        msg.event = .update(encodeTabletUpdate(u))
    case .proximityOut:
        msg.event = .proximityOut(Skiff_TabletProximityOut())
    case .gesture(let g):
        msg.event = .gesture(encodeTabletGesture(g))
    }
    return msg
}

private func encodeURL(_ value: SkiffURL) -> Skiff_Url {
    var msg = Skiff_Url()
    msg.raw = value.raw
    return msg
}

private func encodeSurfaceShow(_ value: SurfaceShow) -> Skiff_SurfaceShow {
    var msg = Skiff_SurfaceShow()
    msg.url = encodeURL(value.url)
    if let target = value.target {
        msg.target = target
    }
    if let origin = value.origin {
        msg.origin = origin
    }
    return msg
}

private func encodeSurfaceAction(_ value: SurfaceAction) -> Skiff_SurfaceAction {
    var msg = Skiff_SurfaceAction()
    switch value {
    case .show(let show):
        msg.is = .show(encodeSurfaceShow(show))
    case .dismiss:
        msg.is = .dismiss(Skiff_SurfaceDismiss())
    }
    return msg
}

private func encodeOpenTarget(_ value: OpenTarget) -> Skiff_OpenTarget {
    var msg = Skiff_OpenTarget()
    switch value {
    case .external(let url):
        msg.kind = .external(encodeURL(url))
    case .surface(let action):
        msg.kind = .surface(encodeSurfaceAction(action))
    }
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

private func encodeAudioStatus(_ value: AudioStatus) -> Skiff_AudioStatus {
    var msg = Skiff_AudioStatus()
    switch value {
    case .off:
        msg.is = .off(Skiff_AudioInactive())
    case .active:
        msg.is = .active(Skiff_AudioActive())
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

private func encodeScrollMove(_ value: ScrollMove) -> Skiff_ScrollMove {
    var msg = Skiff_ScrollMove()
    msg.dx = value.dx
    msg.dy = value.dy
    if let phase = value.phase {
        msg.phase = encodeScrollMovePhase(phase)
    }
    return msg
}

private func encodeContinuousScroll(_ value: ContinuousScroll) -> Skiff_ContinuousScroll {
    var msg = Skiff_ContinuousScroll()
    switch value {
    case .move(let m):
        msg.is = .move(encodeScrollMove(m))
    case .stop(let s):
        msg.is = .stop(encodeScrollStop(s))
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

private func encodePointerMove(_ value: PointerMove) -> Skiff_PointerMove {
    var msg = Skiff_PointerMove()
    msg.at = encodePoint(value.at)
    msg.buttons = value.buttons.map(encodeButtonChange)
    if let scroll = value.scroll {
        msg.scroll = encodeScroll(scroll)
    }
    return msg
}

private func encodePointerButtons(_ value: PointerButtons) -> Skiff_PointerButtons {
    var msg = Skiff_PointerButtons()
    msg.buttons = value.buttons.map(encodeButtonChange)
    if let scroll = value.scroll {
        msg.scroll = encodeScroll(scroll)
    }
    return msg
}

private func encodePointerEvent(_ value: PointerEvent) -> Skiff_PointerEvent {
    var msg = Skiff_PointerEvent()
    switch value {
    case .move(let m):
        msg.is = .move(encodePointerMove(m))
    case .buttons(let b):
        msg.is = .buttons(encodePointerButtons(b))
    case .scroll(let s):
        msg.is = .scroll(encodeScroll(s))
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
    switch value {
    case .before(let b):
        msg.is = .before(b)
    case .after(let a):
        msg.is = .after(a)
    case .both(let before, let after):
        var range = Skiff_TextDeleteRange()
        range.before = before
        range.after = after
        msg.is = .both(range)
    }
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

private func encodeWatchState(_ value: WatchState) -> Skiff_WatchState {
    var msg = Skiff_WatchState()
    switch value {
    case .off:
        msg.is = .off(Skiff_Unwatched())
    case .watching(let holds):
        msg.is = .watching(encodeHolds(holds))
    }
    return msg
}

private func encodeTook(_ version: UInt32) -> Skiff_Took {
    var msg = Skiff_Took()
    msg.version = version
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
    case .open(let target):
        msg.is = .open(encodeOpenTarget(target))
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
    case .openTarget(let target):
        msg.is = .openTarget(encodeOpenTarget(target))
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
        msg.is = .pointer(encodePointerEvent(p))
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
        msg.is = .watch(encodeWatchState(w))
    case .took(let v):
        msg.is = .took(encodeTook(v))
    case .audio(let a):
        msg.is = .audio(encodeStreamWish(a))
    case .mic(let m):
        msg.is = .mic(encodeStreamWish(m))
    case .micPacket(let p):
        msg.is = .micPacket(encodeAudioPacket(p))
    case .tablet(let tf):
        msg.is = .tablet(encodeTabletFrame(tf))
    case .deliver(let d):
        msg.is = .deliver(encodeDeliver(d))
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
