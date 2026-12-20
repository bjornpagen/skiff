//! Domain-to-protobuf encoding for `proto/skiff.proto`.

use super::{
    Answer, AudioChannels, AudioPacket, AudioStatus, Button, ButtonChange, ButtonState, Capability,
    Coding, ContactPose, ContinuousScroll, Cursor, CursorImage, Deliver, DeliverPayload,
    DiscreteScroll, DisplayWish, Down, Ended, Failure, Frame, FromPage, Holds, HoverPose, Key,
    KeyState, KeyUsage, KeyboardEnter, LaneOpening, Lock, MessageDecodeError, Open, OpenTarget,
    Opening, Point, PointerButtons, PointerEvent, PointerMove, ProtocolError, RelayEnded,
    Representation, RepresentationPayload, Scroll, ScrollMove, ScrollMovePhase, ScrollStop,
    Selection, StreamWish, SurfaceAction, SurfaceShow, TabletButton, TabletButtonChange,
    TabletButtons, TabletFrame, TabletGesture, TabletPose, TabletPoses, TabletProximityIn,
    TabletTool, TabletUpdate, TextCommit, TextDelete, ToPage, Told, Up, Url, WatchState,
    WireMessage,
};
use crate::proto::skiff as pb;
use crate::proto::skiff::__buffa::oneof;
use buffa::{Enumeration as _, Message as _, MessageField};
use std::num::NonZeroU64;

fn encode_key_usage(k: KeyUsage) -> pb::KeyUsage {
    // Every KeyUsage discriminant equals its proto enum number (verified by src/keys.rs tests).
    pb::KeyUsage::from_i32(k.hid() as i32).expect("every KeyUsage HID exists in pb::KeyUsage")
}

fn encode_told(v: Told) -> pb::Told {
    match v {
        Told::Viewer => pb::Told::TOLD_VIEWER,
        Told::Nobody => pb::Told::TOLD_NOBODY,
    }
}

fn encode_audio_channels(v: AudioChannels) -> pb::AudioChannels {
    match v {
        AudioChannels::Mono => pb::AudioChannels::AUDIO_CHANNELS_MONO,
        AudioChannels::Stereo => pb::AudioChannels::AUDIO_CHANNELS_STEREO,
    }
}

fn encode_stream_wish(v: StreamWish) -> pb::StreamWish {
    match v {
        StreamWish::Off => pb::StreamWish::STREAM_WISH_OFF,
        StreamWish::On => pb::StreamWish::STREAM_WISH_ON,
    }
}

fn encode_button(v: Button) -> pb::Button {
    match v {
        Button::Primary => pb::Button::BUTTON_PRIMARY,
        Button::Secondary => pb::Button::BUTTON_SECONDARY,
        Button::Tertiary => pb::Button::BUTTON_TERTIARY,
        Button::Back => pb::Button::BUTTON_BACK,
        Button::Forward => pb::Button::BUTTON_FORWARD,
    }
}

fn encode_button_state(v: ButtonState) -> pb::ButtonState {
    match v {
        ButtonState::Released => pb::ButtonState::BUTTON_STATE_RELEASED,
        ButtonState::Pressed => pb::ButtonState::BUTTON_STATE_PRESSED,
    }
}

fn encode_scroll_move_phase(v: ScrollMovePhase) -> pb::ScrollMovePhase {
    match v {
        ScrollMovePhase::Began => pb::ScrollMovePhase::SCROLL_MOVE_PHASE_BEGAN,
        ScrollMovePhase::Changed => pb::ScrollMovePhase::SCROLL_MOVE_PHASE_CHANGED,
    }
}

fn encode_scroll_stop(v: ScrollStop) -> pb::ScrollStop {
    match v {
        ScrollStop::Ended => pb::ScrollStop::SCROLL_STOP_ENDED,
        ScrollStop::Cancelled => pb::ScrollStop::SCROLL_STOP_CANCELLED,
    }
}

fn encode_lock(v: Lock) -> pb::Lock {
    match v {
        Lock::Caps => pb::Lock::LOCK_CAPS,
        Lock::Num => pb::Lock::LOCK_NUM,
    }
}

fn encode_key_state(v: KeyState) -> pb::KeyState {
    match v {
        KeyState::Released => pb::KeyState::KEY_STATE_RELEASED,
        KeyState::Pressed => pb::KeyState::KEY_STATE_PRESSED,
        KeyState::Repeated => pb::KeyState::KEY_STATE_REPEATED,
    }
}

fn encode_coding(v: Coding) -> pb::Coding {
    match v {
        Coding::Key => pb::Coding::CODING_KEY,
        Coding::Delta => pb::Coding::CODING_DELTA,
    }
}

fn encode_tablet_tool(v: TabletTool) -> pb::TabletTool {
    match v {
        TabletTool::Pen => pb::TabletTool::TABLET_TOOL_PEN,
        TabletTool::Eraser => pb::TabletTool::TABLET_TOOL_ERASER,
    }
}

fn encode_tablet_button(v: TabletButton) -> pb::TabletButton {
    match v {
        TabletButton::Stylus => pb::TabletButton::TABLET_BUTTON_STYLUS,
        TabletButton::Stylus2 => pb::TabletButton::TABLET_BUTTON_STYLUS2,
        TabletButton::Stylus3 => pb::TabletButton::TABLET_BUTTON_STYLUS3,
    }
}

fn encode_tablet_gesture(v: TabletGesture) -> pb::TabletGesture {
    match v {
        TabletGesture::DoubleTap => pb::TabletGesture::TABLET_GESTURE_DOUBLE_TAP,
    }
}

fn encode_tablet_button_change(v: TabletButtonChange) -> pb::TabletButtonChange {
    pb::TabletButtonChange {
        button: Some(encode_tablet_button(v.button)),
        state: Some(encode_button_state(v.state)),
        ..Default::default()
    }
}

fn encode_hover_pose(v: HoverPose) -> pb::HoverPose {
    pb::HoverPose {
        at: MessageField::some(encode_point(v.at())),
        distance: Some(u32::from(v.distance())),
        tilt_x_256: Some(i32::from(v.tilt_x_256())),
        tilt_y_256: Some(i32::from(v.tilt_y_256())),
        rotation_256: Some(v.rotation_256()),
        dt_us: Some(v.dt_us()),
        ..Default::default()
    }
}

fn encode_contact_pose(v: ContactPose) -> pb::ContactPose {
    pb::ContactPose {
        at: MessageField::some(encode_point(v.at())),
        pressure: Some(u32::from(v.pressure())),
        tilt_x_256: Some(i32::from(v.tilt_x_256())),
        tilt_y_256: Some(i32::from(v.tilt_y_256())),
        rotation_256: Some(v.rotation_256()),
        dt_us: Some(v.dt_us()),
        ..Default::default()
    }
}

fn encode_tablet_pose(v: TabletPose) -> pb::TabletPose {
    pb::TabletPose {
        state: Some(match v {
            TabletPose::Hover(h) => oneof::tablet_pose::State::from(encode_hover_pose(h)),
            TabletPose::Contact(c) => oneof::tablet_pose::State::from(encode_contact_pose(c)),
        }),
        ..Default::default()
    }
}

fn encode_tablet_proximity_in(v: TabletProximityIn) -> pb::TabletProximityIn {
    pb::TabletProximityIn {
        tool: Some(encode_tablet_tool(v.tool)),
        pose: MessageField::some(encode_tablet_pose(v.pose)),
        ..Default::default()
    }
}

fn encode_tablet_poses(v: &TabletPoses) -> pb::TabletPoses {
    pb::TabletPoses {
        poses: v.poses().iter().copied().map(encode_tablet_pose).collect(),
        buttons: v
            .buttons()
            .iter()
            .copied()
            .map(encode_tablet_button_change)
            .collect(),
        ..Default::default()
    }
}

fn encode_tablet_buttons(v: &TabletButtons) -> pb::TabletButtons {
    pb::TabletButtons {
        buttons: v
            .buttons()
            .iter()
            .copied()
            .map(encode_tablet_button_change)
            .collect(),
        ..Default::default()
    }
}

fn encode_tablet_update(v: &TabletUpdate) -> pb::TabletUpdate {
    pb::TabletUpdate {
        is: Some(match v {
            TabletUpdate::Poses(p) => oneof::tablet_update::Is::from(encode_tablet_poses(p)),
            TabletUpdate::Buttons(b) => oneof::tablet_update::Is::from(encode_tablet_buttons(b)),
        }),
        ..Default::default()
    }
}

fn encode_tablet_frame(v: &TabletFrame) -> pb::TabletFrame {
    pb::TabletFrame {
        event: Some(match v {
            TabletFrame::ProximityIn(p) => {
                oneof::tablet_frame::Event::from(encode_tablet_proximity_in(*p))
            }
            TabletFrame::Update(u) => oneof::tablet_frame::Event::from(encode_tablet_update(u)),
            TabletFrame::ProximityOut => {
                oneof::tablet_frame::Event::from(pb::TabletProximityOut::default())
            }
            TabletFrame::Gesture(g) => {
                oneof::tablet_frame::Event::Gesture(encode_tablet_gesture(*g))
            }
        }),
        ..Default::default()
    }
}

fn encode_url(v: &Url) -> pb::Url {
    pb::Url {
        raw: Some(v.as_str().to_owned()),
        ..Default::default()
    }
}

fn encode_surface_show(v: &SurfaceShow) -> pb::SurfaceShow {
    pb::SurfaceShow {
        url: MessageField::some(encode_url(v.url())),
        target: v.target().map(NonZeroU64::get),
        origin: v.origin().map(str::to_owned),
        ..Default::default()
    }
}

fn encode_surface_action(v: &SurfaceAction) -> pb::SurfaceAction {
    pb::SurfaceAction {
        is: Some(match v {
            SurfaceAction::Show(s) => oneof::surface_action::Is::from(encode_surface_show(s)),
            SurfaceAction::Dismiss => {
                oneof::surface_action::Is::from(pb::SurfaceDismiss::default())
            }
        }),
        ..Default::default()
    }
}

fn encode_open_target(v: &OpenTarget) -> pb::OpenTarget {
    pb::OpenTarget {
        kind: Some(match v {
            OpenTarget::External(u) => oneof::open_target::Kind::from(encode_url(u)),
            OpenTarget::Surface(s) => oneof::open_target::Kind::from(encode_surface_action(s)),
        }),
        ..Default::default()
    }
}

fn encode_failure(v: &Failure) -> pb::Failure {
    pb::Failure {
        detail: Some(v.detail().to_owned()),
        ..Default::default()
    }
}

fn encode_open(v: &Open) -> pb::Open {
    pb::Open {
        capability: Some(v.capability.as_bytes().to_vec()),
        codec: Some(v.codec.as_str().to_owned()),
        schema: Some(v.schema.as_bytes().to_vec()),
        ..Default::default()
    }
}

fn encode_cursor_image(v: &CursorImage) -> pb::CursorImage {
    pb::CursorImage {
        width: Some(v.width()),
        height: Some(v.height()),
        hot_x: Some(v.hot_x()),
        hot_y: Some(v.hot_y()),
        bgra: Some(v.bgra().to_vec()),
        ..Default::default()
    }
}

fn encode_cursor(v: &Cursor) -> pb::Cursor {
    pb::Cursor {
        is: Some(match v {
            Cursor::Hidden => oneof::cursor::Is::from(pb::CursorHidden::default()),
            Cursor::Image(img) => oneof::cursor::Is::from(encode_cursor_image(img)),
        }),
        ..Default::default()
    }
}

fn encode_representation(v: &Representation) -> pb::Representation {
    pb::Representation {
        mime: Some(v.mime().as_str().to_owned()),
        content: Some(match v.payload() {
            RepresentationPayload::Text(s) => oneof::representation::Content::Text(s.clone()),
            RepresentationPayload::Bytes(b) => oneof::representation::Content::Data(b.clone()),
        }),
        ..Default::default()
    }
}

fn encode_selection(v: &Selection) -> pb::Selection {
    pb::Selection {
        representations: v
            .representations()
            .iter()
            .map(encode_representation)
            .collect(),
        ..Default::default()
    }
}

fn encode_ended(v: &Ended) -> pb::Ended {
    pb::Ended {
        why: Some(match v {
            Ended::Displaced => oneof::ended::Why::from(pb::Displaced::default()),
            Ended::Refused(f) => oneof::ended::Why::from(pb::Refused {
                detail: Some(f.detail().to_owned()),
                ..Default::default()
            }),
        }),
        ..Default::default()
    }
}

fn encode_audio_packet(v: &AudioPacket) -> pb::AudioPacket {
    pb::AudioPacket {
        pts_us: Some(v.pts_us()),
        samples: Some(v.samples().as_u32()),
        channels: Some(encode_audio_channels(v.channels())),
        opus: Some(v.opus().to_vec()),
        ..Default::default()
    }
}

fn encode_audio_status(v: &AudioStatus) -> pb::AudioStatus {
    pb::AudioStatus {
        is: Some(match v {
            AudioStatus::Off => oneof::audio_status::Is::from(pb::AudioInactive::default()),
            AudioStatus::Active => oneof::audio_status::Is::from(pb::AudioActive::default()),
            AudioStatus::Unavailable(f) => oneof::audio_status::Is::from(encode_failure(f)),
        }),
        ..Default::default()
    }
}

fn encode_point(v: Point) -> pb::Point {
    pb::Point {
        x: Some(v.x()),
        y: Some(v.y()),
        ..Default::default()
    }
}

fn encode_button_change(v: ButtonChange) -> pb::ButtonChange {
    pb::ButtonChange {
        button: Some(encode_button(v.button)),
        state: Some(encode_button_state(v.state)),
        ..Default::default()
    }
}

fn encode_scroll_move(v: ScrollMove) -> pb::ScrollMove {
    pb::ScrollMove {
        dx: Some(v.dx()),
        dy: Some(v.dy()),
        phase: v.phase().map(encode_scroll_move_phase),
        ..Default::default()
    }
}

fn encode_continuous_scroll(v: ContinuousScroll) -> pb::ContinuousScroll {
    pb::ContinuousScroll {
        is: Some(match v {
            ContinuousScroll::Move(m) => oneof::continuous_scroll::Is::from(encode_scroll_move(m)),
            ContinuousScroll::Stop(s) => oneof::continuous_scroll::Is::Stop(encode_scroll_stop(s)),
        }),
        ..Default::default()
    }
}

fn encode_discrete_scroll(v: DiscreteScroll) -> pb::DiscreteScroll {
    pb::DiscreteScroll {
        dx_120: Some(v.dx_120()),
        dy_120: Some(v.dy_120()),
        ..Default::default()
    }
}

fn encode_scroll(v: Scroll) -> pb::Scroll {
    pb::Scroll {
        kind: Some(match v {
            Scroll::Continuous(c) => oneof::scroll::Kind::from(encode_continuous_scroll(c)),
            Scroll::Discrete(d) => oneof::scroll::Kind::from(encode_discrete_scroll(d)),
        }),
        ..Default::default()
    }
}

fn encode_pointer_move(v: &PointerMove) -> pb::PointerMove {
    pb::PointerMove {
        at: MessageField::some(encode_point(v.at())),
        buttons: v
            .buttons()
            .iter()
            .copied()
            .map(encode_button_change)
            .collect(),
        scroll: match v.scroll() {
            Some(s) => MessageField::some(encode_scroll(*s)),
            None => MessageField::default(),
        },
        ..Default::default()
    }
}

fn encode_pointer_buttons(v: &PointerButtons) -> pb::PointerButtons {
    pb::PointerButtons {
        buttons: v
            .buttons()
            .iter()
            .copied()
            .map(encode_button_change)
            .collect(),
        scroll: match v.scroll() {
            Some(s) => MessageField::some(encode_scroll(*s)),
            None => MessageField::default(),
        },
        ..Default::default()
    }
}

fn encode_pointer_event(v: &PointerEvent) -> pb::PointerEvent {
    pb::PointerEvent {
        is: Some(match v {
            PointerEvent::Move(m) => oneof::pointer_event::Is::from(encode_pointer_move(m)),
            PointerEvent::Buttons(b) => oneof::pointer_event::Is::from(encode_pointer_buttons(b)),
            PointerEvent::Scroll(s) => oneof::pointer_event::Is::from(encode_scroll(*s)),
        }),
        ..Default::default()
    }
}

fn encode_keyboard_enter(v: &KeyboardEnter) -> pb::KeyboardEnter {
    pb::KeyboardEnter {
        pressed: v.pressed().iter().copied().map(encode_key_usage).collect(),
        locked: v.locked().iter().copied().map(encode_lock).collect(),
        ..Default::default()
    }
}

fn encode_key(v: Key) -> pb::Key {
    pb::Key {
        usage: Some(encode_key_usage(v.usage)),
        state: Some(encode_key_state(v.state)),
        ..Default::default()
    }
}

fn encode_text_commit(v: &TextCommit) -> pb::TextCommit {
    pb::TextCommit {
        text: Some(v.as_str().to_owned()),
        ..Default::default()
    }
}

fn encode_text_delete(v: TextDelete) -> pb::TextDelete {
    pb::TextDelete {
        is: Some(match v {
            TextDelete::Before(b) => oneof::text_delete::Is::Before(b),
            TextDelete::After(a) => oneof::text_delete::Is::After(a),
            TextDelete::Both { before, after } => {
                oneof::text_delete::Is::from(pb::TextDeleteRange {
                    before: Some(before),
                    after: Some(after),
                    ..Default::default()
                })
            }
        }),
        ..Default::default()
    }
}

fn encode_deliver(v: &Deliver) -> pb::Deliver {
    pb::Deliver {
        payload: Some(match v.payload() {
            DeliverPayload::Text(s) => oneof::deliver::Payload::Text(s.clone()),
            DeliverPayload::Png(b) => oneof::deliver::Payload::Png(b.clone()),
        }),
        submit: Some(v.submit()),
        target: v.target().map(NonZeroU64::get),
        ..Default::default()
    }
}

fn encode_display_wish(v: DisplayWish) -> pb::DisplayWish {
    pb::DisplayWish {
        width: Some(v.width()),
        height: Some(v.height()),
        scale_120: Some(v.scale_120()),
        ..Default::default()
    }
}

fn encode_holds(v: Holds) -> pb::Holds {
    pb::Holds {
        is: Some(match v {
            Holds::Nothing => oneof::holds::Is::from(pb::HoldsNothing::default()),
            Holds::Through(ver) => oneof::holds::Is::Through(ver),
        }),
        ..Default::default()
    }
}

fn encode_watch_state(v: WatchState) -> pb::WatchState {
    pb::WatchState {
        is: Some(match v {
            WatchState::Off => oneof::watch_state::Is::from(pb::Unwatched::default()),
            WatchState::Watching(h) => oneof::watch_state::Is::from(encode_holds(h)),
        }),
        ..Default::default()
    }
}

fn encode_took(version: u32) -> pb::Took {
    pb::Took {
        version: Some(version),
        ..Default::default()
    }
}

fn encode_relay_ended(v: &RelayEnded) -> pb::RelayEnded {
    pb::RelayEnded {
        why: Some(match v {
            RelayEnded::NoDoor => oneof::relay_ended::Why::from(pb::NoDoor::default()),
            RelayEnded::Ssh(f) => oneof::relay_ended::Why::Ssh(Box::new(encode_failure(f))),
            RelayEnded::ControlEnded(f) => {
                oneof::relay_ended::Why::ControlEnded(Box::new(encode_failure(f)))
            }
            RelayEnded::LaneRefused(f) => {
                oneof::relay_ended::Why::LaneRefused(Box::new(encode_failure(f)))
            }
            RelayEnded::Malformed(f) => {
                oneof::relay_ended::Why::Malformed(Box::new(encode_failure(f)))
            }
        }),
        ..Default::default()
    }
}

pub(crate) fn to_proto_opening(v: &Opening) -> pb::Opening {
    pb::Opening {
        is: Some(match v {
            Opening::Join => oneof::opening::Is::from(pb::Join::default()),
            Opening::Stats => oneof::opening::Is::from(pb::StatsQuery::default()),
            Opening::Screenshot => oneof::opening::Is::from(pb::ScreenshotQuery::default()),
            Opening::Open(target) => oneof::opening::Is::from(encode_open_target(target)),
        }),
        ..Default::default()
    }
}

pub(crate) fn to_proto_answer(v: &Answer) -> pb::Answer {
    pb::Answer {
        is: Some(match v {
            Answer::StatsJson(s) => oneof::answer::Is::StatsJson(s.as_str().to_owned()),
            Answer::Png(p) => oneof::answer::Is::Png(p.as_bytes().to_vec()),
            Answer::Told(t) => oneof::answer::Is::Told(encode_told(*t)),
            Answer::Failed(f) => oneof::answer::Is::from(encode_failure(f)),
        }),
        ..Default::default()
    }
}

pub(crate) fn to_proto_down(v: &Down) -> pb::Down {
    pb::Down {
        is: Some(match v {
            Down::Open(o) => oneof::down::Is::from(encode_open(o)),
            Down::LaneAttached => oneof::down::Is::from(pb::LaneAttached::default()),
            Down::Cursor(c) => oneof::down::Is::from(encode_cursor(c)),
            Down::Selection(s) => oneof::down::Is::from(encode_selection(s)),
            Down::OpenTarget(t) => oneof::down::Is::from(encode_open_target(t)),
            Down::Ended(e) => oneof::down::Is::from(encode_ended(e)),
            Down::Audio(a) => oneof::down::Is::from(encode_audio_packet(a)),
            Down::AudioStatus(s) => oneof::down::Is::AudioStatus(Box::new(encode_audio_status(s))),
            Down::MicStatus(s) => oneof::down::Is::MicStatus(Box::new(encode_audio_status(s))),
        }),
        ..Default::default()
    }
}

pub(crate) fn to_proto_up(v: &Up) -> pb::Up {
    pb::Up {
        is: Some(match v {
            Up::Pointer(p) => oneof::up::Is::from(encode_pointer_event(p)),
            Up::KeyboardEnter(ke) => oneof::up::Is::from(encode_keyboard_enter(ke)),
            Up::Key(k) => oneof::up::Is::from(encode_key(*k)),
            Up::Leave => oneof::up::Is::from(pb::Leave::default()),
            Up::TextCommit(tc) => oneof::up::Is::from(encode_text_commit(tc)),
            Up::TextDelete(td) => oneof::up::Is::from(encode_text_delete(*td)),
            Up::Selection(s) => oneof::up::Is::from(encode_selection(s)),
            Up::Display(d) => oneof::up::Is::from(encode_display_wish(*d)),
            Up::Watch(w) => oneof::up::Is::from(encode_watch_state(*w)),
            Up::Took(ver) => oneof::up::Is::from(encode_took(*ver)),
            Up::Audio(w) => oneof::up::Is::Audio(encode_stream_wish(*w)),
            Up::Mic(w) => oneof::up::Is::Mic(encode_stream_wish(*w)),
            Up::MicPacket(p) => oneof::up::Is::from(encode_audio_packet(p)),
            Up::Tablet(t) => oneof::up::Is::from(encode_tablet_frame(t)),
            Up::Deliver(d) => oneof::up::Is::from(encode_deliver(d)),
        }),
        ..Default::default()
    }
}

pub(crate) fn to_proto_lane_opening(v: &LaneOpening) -> pb::LaneOpening {
    pb::LaneOpening {
        capability: Some(v.capability.as_bytes().to_vec()),
        holds: MessageField::some(encode_holds(v.holds)),
        ..Default::default()
    }
}

pub(crate) fn to_proto_frame(v: &Frame) -> pb::Frame {
    pb::Frame {
        version: Some(v.version()),
        coding: Some(encode_coding(v.coding())),
        pipe_us: Some(v.pipe_us()),
        av1: Some(v.av1().to_vec()),
        ..Default::default()
    }
}

pub(crate) fn to_proto_from_page(v: &FromPage) -> pb::FromPage {
    pb::FromPage {
        is: Some(match v {
            FromPage::Up(u) => oneof::from_page::Is::from(to_proto_up(u)),
            FromPage::OpenLane(l) => oneof::from_page::Is::from(to_proto_lane_opening(l)),
        }),
        ..Default::default()
    }
}

pub(crate) fn to_proto_to_page(v: &ToPage) -> pb::ToPage {
    pb::ToPage {
        is: Some(match v {
            ToPage::Down(d) => oneof::to_page::Is::from(to_proto_down(d)),
            ToPage::Frame(f) => oneof::to_page::Is::from(to_proto_frame(f)),
            ToPage::LaneEnded => oneof::to_page::Is::from(pb::LaneEnded::default()),
            ToPage::Ended(e) => oneof::to_page::Is::from(encode_relay_ended(e)),
        }),
        ..Default::default()
    }
}

fn scrub_pb_open(m: &mut pb::Open) {
    if let Some(cap) = m.capability.as_mut() {
        Capability::scrub(cap);
    }
}

fn scrub_pb_lane_opening(m: &mut pb::LaneOpening) {
    if let Some(cap) = m.capability.as_mut() {
        Capability::scrub(cap);
    }
}

fn scrub_pb_down(m: &mut pb::Down) {
    if let Some(oneof::down::Is::Open(o)) = m.is.as_mut() {
        scrub_pb_open(o);
    }
}

fn scrub_pb_from_page(m: &mut pb::FromPage) {
    if let Some(oneof::from_page::Is::OpenLane(l)) = m.is.as_mut() {
        scrub_pb_lane_opening(l);
    }
}

fn scrub_pb_to_page(m: &mut pb::ToPage) {
    if let Some(oneof::to_page::Is::Down(d)) = m.is.as_mut() {
        scrub_pb_down(d);
    }
}

macro_rules! impl_wire_message {
    ($domain:ty, $proto:ty, $to_proto:ident) => {
        impl WireMessage for $domain {
            fn encode(&self) -> Vec<u8> {
                $to_proto(self).encode_to_vec()
            }

            fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
                Self::decode_typed(bytes).map_err(ProtocolError::from)
            }

            fn decode_typed(bytes: &[u8]) -> Result<Self, MessageDecodeError> {
                let raw: $proto = super::codec_decode::decode_proto(bytes)?;
                Self::try_from(raw).map_err(MessageDecodeError::Protocol)
            }
        }
    };
}

macro_rules! impl_wire_message_scrubbed {
    ($domain:ty, $proto:ty, $to_proto:ident, $scrub:ident, $carries_cap:expr) => {
        impl WireMessage for $domain {
            fn encode(&self) -> Vec<u8> {
                let mut raw = $to_proto(self);
                let out = raw.encode_to_vec();
                $scrub(&mut raw);
                out
            }

            fn encode_into(&self, out: &mut Vec<u8>) {
                let mut bytes = self.encode();
                out.extend_from_slice(&bytes);
                if $carries_cap(self) {
                    Capability::scrub(&mut bytes);
                }
            }

            fn encode_framed(&self) -> Result<Vec<u8>, ProtocolError> {
                let mut bytes = self.encode();
                let res = super::frame_bytes(&bytes);
                if $carries_cap(self) {
                    Capability::scrub(&mut bytes);
                }
                res
            }

            fn encode_framed_into(&self, out: &mut Vec<u8>) -> Result<(), ProtocolError> {
                let mut bytes = self.encode();
                let res = super::write_framed_bytes(&bytes, out);
                if $carries_cap(self) {
                    Capability::scrub(&mut bytes);
                }
                res
            }

            fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
                Self::decode_typed(bytes).map_err(ProtocolError::from)
            }

            fn decode_typed(bytes: &[u8]) -> Result<Self, MessageDecodeError> {
                let raw: $proto = super::codec_decode::decode_proto(bytes)?;
                Self::try_from(raw).map_err(MessageDecodeError::Protocol)
            }
        }
    };
}

impl_wire_message!(Opening, pb::Opening, to_proto_opening);
impl_wire_message!(Answer, pb::Answer, to_proto_answer);
impl_wire_message_scrubbed!(
    Down,
    pb::Down,
    to_proto_down,
    scrub_pb_down,
    |d: &Down| matches!(d, Down::Open(_))
);
impl_wire_message!(Up, pb::Up, to_proto_up);
impl_wire_message_scrubbed!(
    LaneOpening,
    pb::LaneOpening,
    to_proto_lane_opening,
    scrub_pb_lane_opening,
    |_: &LaneOpening| true
);
impl_wire_message!(Frame, pb::Frame, to_proto_frame);
impl_wire_message_scrubbed!(
    FromPage,
    pb::FromPage,
    to_proto_from_page,
    scrub_pb_from_page,
    |fp: &FromPage| matches!(fp, FromPage::OpenLane(_))
);
impl_wire_message_scrubbed!(
    ToPage,
    pb::ToPage,
    to_proto_to_page,
    scrub_pb_to_page,
    |tp: &ToPage| matches!(tp, ToPage::Down(Down::Open(_)))
);
