//! Domain-to-protobuf encoding for `proto/voxl.proto`.

use super::{
    Answer, AudioChannels, AudioPacket, AudioStatus, AudioWish, Button, ButtonChange, ButtonState,
    Coding, ContinuousScroll, Cursor, CursorImage, DiscreteScroll, DisplayWish, Down, Ended,
    Failure, Frame, FromPage, Holds, Key, KeyState, KeyUsage, KeyboardEnter, LaneOpening, Link,
    Lock, MicWish, Open, Opening, Point, PointerFrame, ProtocolError, RelayEnded, Representation,
    RepresentationPayload, Scroll, ScrollPhase, Selection, TextCommit, TextDelete, ToPage, Told,
    Took, Up, Watch, WireMessage,
};
use crate::proto::voxl as pb;
use crate::proto::voxl::__buffa::oneof;
use buffa::{Enumeration as _, Message as _, MessageField};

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

fn encode_scroll_phase(v: ScrollPhase) -> pb::ScrollPhase {
    match v {
        ScrollPhase::Began => pb::ScrollPhase::SCROLL_PHASE_BEGAN,
        ScrollPhase::Changed => pb::ScrollPhase::SCROLL_PHASE_CHANGED,
        ScrollPhase::Ended => pb::ScrollPhase::SCROLL_PHASE_ENDED,
        ScrollPhase::Cancelled => pb::ScrollPhase::SCROLL_PHASE_CANCELLED,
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

fn encode_link(v: &Link) -> pb::Link {
    pb::Link {
        url: Some(v.as_str().to_owned()),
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

fn encode_audio_wish(v: AudioWish) -> pb::AudioWish {
    pb::AudioWish {
        is: Some(match v {
            AudioWish::Off => oneof::audio_wish::Is::from(pb::AudioOff::default()),
            AudioWish::On => oneof::audio_wish::Is::from(pb::AudioOn::default()),
        }),
        ..Default::default()
    }
}

fn encode_mic_wish(v: MicWish) -> pb::MicWish {
    pb::MicWish {
        is: Some(match v {
            MicWish::Off => oneof::mic_wish::Is::from(pb::AudioOff::default()),
            MicWish::On => oneof::mic_wish::Is::from(pb::AudioOn::default()),
        }),
        ..Default::default()
    }
}

fn encode_audio_status(v: &AudioStatus) -> pb::AudioStatus {
    pb::AudioStatus {
        is: Some(match v {
            AudioStatus::Off => oneof::audio_status::Is::from(pb::AudioOff::default()),
            AudioStatus::Active => oneof::audio_status::Is::from(pb::AudioOn::default()),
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

fn encode_continuous_scroll(v: ContinuousScroll) -> pb::ContinuousScroll {
    pb::ContinuousScroll {
        dx: Some(v.dx()),
        dy: Some(v.dy()),
        phase: v.phase().map(encode_scroll_phase),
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

fn encode_pointer_frame(v: &PointerFrame) -> pb::PointerFrame {
    pb::PointerFrame {
        at: match v.at() {
            Some(p) => MessageField::some(encode_point(p)),
            None => MessageField::default(),
        },
        buttons: v
            .buttons()
            .iter()
            .copied()
            .map(encode_button_change)
            .collect(),
        scroll: match v.scroll() {
            Some(s) => MessageField::some(encode_scroll(s)),
            None => MessageField::default(),
        },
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
        before: Some(v.before()),
        after: Some(v.after()),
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

fn encode_watch(v: Watch) -> pb::Watch {
    pb::Watch {
        holds: MessageField::some(encode_holds(v.holds)),
        ..Default::default()
    }
}

fn encode_took(v: Took) -> pb::Took {
    pb::Took {
        version: Some(v.version),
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
            Opening::Open(link) => oneof::opening::Is::from(encode_link(link)),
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
            Down::Link(l) => oneof::down::Is::from(encode_link(l)),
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
            Up::Pointer(p) => oneof::up::Is::from(encode_pointer_frame(p)),
            Up::KeyboardEnter(ke) => oneof::up::Is::from(encode_keyboard_enter(ke)),
            Up::Key(k) => oneof::up::Is::from(encode_key(*k)),
            Up::Leave => oneof::up::Is::from(pb::Leave::default()),
            Up::TextCommit(tc) => oneof::up::Is::from(encode_text_commit(tc)),
            Up::TextDelete(td) => oneof::up::Is::from(encode_text_delete(*td)),
            Up::Selection(s) => oneof::up::Is::from(encode_selection(s)),
            Up::Display(d) => oneof::up::Is::from(encode_display_wish(*d)),
            Up::Watch(w) => oneof::up::Is::from(encode_watch(*w)),
            Up::Unwatch => oneof::up::Is::from(pb::Unwatch::default()),
            Up::Took(t) => oneof::up::Is::from(encode_took(*t)),
            Up::Audio(a) => oneof::up::Is::from(encode_audio_wish(*a)),
            Up::Mic(m) => oneof::up::Is::from(encode_mic_wish(*m)),
            Up::MicPacket(p) => oneof::up::Is::from(encode_audio_packet(p)),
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

macro_rules! impl_wire_message {
    ($domain:ty, $proto:ty, $to_proto:ident) => {
        impl WireMessage for $domain {
            fn encode(&self) -> Vec<u8> {
                $to_proto(self).encode_to_vec()
            }

            fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
                let raw: $proto = super::codec_decode::decode_proto(bytes)?;
                Self::try_from(raw)
            }
        }
    };
}

impl_wire_message!(Opening, pb::Opening, to_proto_opening);
impl_wire_message!(Answer, pb::Answer, to_proto_answer);
impl_wire_message!(Down, pb::Down, to_proto_down);
impl_wire_message!(Up, pb::Up, to_proto_up);
impl_wire_message!(LaneOpening, pb::LaneOpening, to_proto_lane_opening);
impl_wire_message!(Frame, pb::Frame, to_proto_frame);
impl_wire_message!(FromPage, pb::FromPage, to_proto_from_page);
impl_wire_message!(ToPage, pb::ToPage, to_proto_to_page);
