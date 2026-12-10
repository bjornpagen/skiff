//! Strict protobuf-to-domain decoding (`TryFrom`) enforcing zero unknown fields (including
//! closed-enum unknowns) recursively and every `protovalidate` + boundary invariant.

use super::{
    Answer, AudioChannels, AudioPacket, AudioSamples, AudioStatus, AudioWish, Button, ButtonChange,
    ButtonState, Capability, Codec, Coding, ContinuousScroll, Cursor, CursorImage, DiscreteScroll,
    DisplayWish, Down, Ended, Failure, Frame, FromPage, Holds, Key, KeyState, KeyUsage,
    KeyboardEnter, LaneOpening, Link, Lock, MicWish, MimeType, Open, Opening, Png, Point,
    PointerFrame, ProtocolError, RelayEnded, Representation, RepresentationPayload, SchemaDigest,
    Scroll, ScrollPhase, Selection, StatsJson, TabletButton, TabletButtonChange, TabletFrame,
    TabletMotion, TabletProximityIn, TabletSample, TabletTip, TabletTool, TextCommit, TextDelete,
    ToPage, Told, Took, Up, Watch, MAX_MESSAGE,
};
use crate::proto::skiff as pb;
use crate::proto::skiff::__buffa::oneof;
use buffa::{DecodeError, DecodeOptions, Enumeration as _, ExtensionSet, Message};

pub(crate) fn decode_proto<M: Message>(bytes: &[u8]) -> Result<M, ProtocolError> {
    if bytes.len() > MAX_MESSAGE {
        return Err(ProtocolError::OverMaxMessage {
            len: bytes.len() as u64,
        });
    }
    let opts = DecodeOptions::new()
        .with_max_message_size(MAX_MESSAGE)
        .with_unknown_field_limit(0);
    opts.decode_from_slice(bytes).map_err(|e| match e {
        DecodeError::UnknownFieldLimitExceeded => ProtocolError::UnknownField,
        DecodeError::UnexpectedEof
        | DecodeError::VarintTooLong
        | DecodeError::InvalidWireType(_)
        | DecodeError::InvalidFieldNumber
        | DecodeError::MessageTooLarge
        | DecodeError::WireTypeMismatch { .. }
        | DecodeError::InvalidUtf8
        | DecodeError::RecursionLimitExceeded
        | DecodeError::InvalidEndGroup(_)
        | DecodeError::InvalidMessageSet(_)
        | DecodeError::ElementMemoryLimitExceeded
        | DecodeError::Custom(_) => ProtocolError::WireDecode(e.to_string()),
        #[allow(clippy::wildcard_enum_match_arm)]
        _ => ProtocolError::WireDecode(e.to_string()),
    })
}

fn check_unknown<M: ExtensionSet>(msg: &M) -> Result<(), ProtocolError> {
    if msg.unknown_fields().is_empty() {
        Ok(())
    } else {
        Err(ProtocolError::UnknownField)
    }
}

fn decode_key_usage(k: pb::KeyUsage) -> Result<KeyUsage, ProtocolError> {
    u32::try_from(k.to_i32())
        .ok()
        .and_then(KeyUsage::from_hid)
        .ok_or(ProtocolError::UnknownField)
}

fn decode_told(v: pb::Told) -> Told {
    match v {
        pb::Told::TOLD_VIEWER => Told::Viewer,
        pb::Told::TOLD_NOBODY => Told::Nobody,
    }
}

fn decode_audio_channels(v: pb::AudioChannels) -> AudioChannels {
    match v {
        pb::AudioChannels::AUDIO_CHANNELS_MONO => AudioChannels::Mono,
        pb::AudioChannels::AUDIO_CHANNELS_STEREO => AudioChannels::Stereo,
    }
}

fn decode_button(v: pb::Button) -> Button {
    match v {
        pb::Button::BUTTON_PRIMARY => Button::Primary,
        pb::Button::BUTTON_SECONDARY => Button::Secondary,
        pb::Button::BUTTON_TERTIARY => Button::Tertiary,
        pb::Button::BUTTON_BACK => Button::Back,
        pb::Button::BUTTON_FORWARD => Button::Forward,
    }
}

fn decode_button_state(v: pb::ButtonState) -> ButtonState {
    match v {
        pb::ButtonState::BUTTON_STATE_RELEASED => ButtonState::Released,
        pb::ButtonState::BUTTON_STATE_PRESSED => ButtonState::Pressed,
    }
}

fn decode_scroll_phase(v: pb::ScrollPhase) -> ScrollPhase {
    match v {
        pb::ScrollPhase::SCROLL_PHASE_BEGAN => ScrollPhase::Began,
        pb::ScrollPhase::SCROLL_PHASE_CHANGED => ScrollPhase::Changed,
        pb::ScrollPhase::SCROLL_PHASE_ENDED => ScrollPhase::Ended,
        pb::ScrollPhase::SCROLL_PHASE_CANCELLED => ScrollPhase::Cancelled,
    }
}

fn decode_lock(v: pb::Lock) -> Lock {
    match v {
        pb::Lock::LOCK_CAPS => Lock::Caps,
        pb::Lock::LOCK_NUM => Lock::Num,
    }
}

fn decode_key_state(v: pb::KeyState) -> KeyState {
    match v {
        pb::KeyState::KEY_STATE_RELEASED => KeyState::Released,
        pb::KeyState::KEY_STATE_PRESSED => KeyState::Pressed,
        pb::KeyState::KEY_STATE_REPEATED => KeyState::Repeated,
    }
}

fn decode_coding(v: pb::Coding) -> Coding {
    match v {
        pb::Coding::CODING_KEY => Coding::Key,
        pb::Coding::CODING_DELTA => Coding::Delta,
    }
}

fn decode_tablet_tool(v: pb::TabletTool) -> TabletTool {
    match v {
        pb::TabletTool::TABLET_TOOL_PEN => TabletTool::Pen,
        pb::TabletTool::TABLET_TOOL_ERASER => TabletTool::Eraser,
    }
}

fn decode_tablet_button(v: pb::TabletButton) -> TabletButton {
    match v {
        pb::TabletButton::TABLET_BUTTON_STYLUS => TabletButton::Stylus,
        pb::TabletButton::TABLET_BUTTON_STYLUS2 => TabletButton::Stylus2,
        pb::TabletButton::TABLET_BUTTON_STYLUS3 => TabletButton::Stylus3,
    }
}

fn decode_tablet_tip(v: pb::TabletTip) -> TabletTip {
    match v {
        pb::TabletTip::TABLET_TIP_UP => TabletTip::Up,
        pb::TabletTip::TABLET_TIP_DOWN => TabletTip::Down,
    }
}

fn decode_tablet_button_change(
    m: pb::TabletButtonChange,
) -> Result<TabletButtonChange, ProtocolError> {
    check_unknown(&m)?;
    let button = m.button.ok_or(ProtocolError::MissingRequired(
        "tablet_button_change.button",
    ))?;
    let state = m
        .state
        .ok_or(ProtocolError::MissingRequired("tablet_button_change.state"))?;
    Ok(TabletButtonChange {
        button: decode_tablet_button(button),
        state: decode_button_state(state),
    })
}

fn decode_tablet_sample(m: pb::TabletSample) -> Result<TabletSample, ProtocolError> {
    check_unknown(&m)?;
    let at =
        m.at.into_option()
            .ok_or(ProtocolError::MissingRequired("tablet_sample.at"))?;
    let at = decode_point(at)?;
    let pressure = m
        .pressure
        .ok_or(ProtocolError::MissingRequired("tablet_sample.pressure"))?;
    let distance = m
        .distance
        .ok_or(ProtocolError::MissingRequired("tablet_sample.distance"))?;
    let tilt_x_256 = m
        .tilt_x_256
        .ok_or(ProtocolError::MissingRequired("tablet_sample.tilt_x_256"))?;
    let tilt_y_256 = m
        .tilt_y_256
        .ok_or(ProtocolError::MissingRequired("tablet_sample.tilt_y_256"))?;
    let rotation_256 = m
        .rotation_256
        .ok_or(ProtocolError::MissingRequired("tablet_sample.rotation_256"))?;
    let dt_us = m
        .dt_us
        .ok_or(ProtocolError::MissingRequired("tablet_sample.dt_us"))?;
    let pressure =
        u16::try_from(pressure).map_err(|_| ProtocolError::OutOfRange("tablet_sample.pressure"))?;
    let distance =
        u16::try_from(distance).map_err(|_| ProtocolError::OutOfRange("tablet_sample.distance"))?;
    TabletSample::new(
        at,
        pressure,
        distance,
        tilt_x_256,
        tilt_y_256,
        rotation_256,
        dt_us,
    )
}

fn decode_tablet_proximity_in(
    m: pb::TabletProximityIn,
) -> Result<TabletProximityIn, ProtocolError> {
    check_unknown(&m)?;
    let tool = m
        .tool
        .ok_or(ProtocolError::MissingRequired("tablet_proximity_in.tool"))?;
    let pose = m
        .pose
        .into_option()
        .ok_or(ProtocolError::MissingRequired("tablet_proximity_in.pose"))?;
    Ok(TabletProximityIn {
        tool: decode_tablet_tool(tool),
        pose: decode_tablet_sample(pose)?,
    })
}

fn decode_tablet_motion(m: pb::TabletMotion) -> Result<TabletMotion, ProtocolError> {
    check_unknown(&m)?;
    if m.samples.len() > TabletMotion::MAX_SAMPLES {
        return Err(ProtocolError::InvalidLength("tablet_motion.samples"));
    }
    if m.buttons.len() > TabletMotion::MAX_BUTTONS {
        return Err(ProtocolError::InvalidLength("tablet_motion.buttons"));
    }
    let samples = m
        .samples
        .into_iter()
        .map(decode_tablet_sample)
        .collect::<Result<Vec<_>, _>>()?;
    let tip = m.tip.map(decode_tablet_tip);
    let buttons = m
        .buttons
        .into_iter()
        .map(decode_tablet_button_change)
        .collect::<Result<Vec<_>, _>>()?;
    TabletMotion::new(samples, tip, buttons)
}

fn decode_tablet_frame(m: pb::TabletFrame) -> Result<TabletFrame, ProtocolError> {
    check_unknown(&m)?;
    match m
        .event
        .ok_or(ProtocolError::MissingOneof("tablet_frame.event"))?
    {
        oneof::tablet_frame::Event::ProximityIn(p) => {
            Ok(TabletFrame::ProximityIn(decode_tablet_proximity_in(*p)?))
        }
        oneof::tablet_frame::Event::Motion(motion) => {
            Ok(TabletFrame::Motion(decode_tablet_motion(*motion)?))
        }
        oneof::tablet_frame::Event::ProximityOut(po) => {
            check_unknown(po.as_ref())?;
            Ok(TabletFrame::ProximityOut)
        }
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

fn decode_link(m: pb::Link) -> Result<Link, ProtocolError> {
    check_unknown(&m)?;
    let url = m.url.ok_or(ProtocolError::MissingRequired("link.url"))?;
    Link::parse(url)
}

fn decode_failure(m: pb::Failure) -> Result<Failure, ProtocolError> {
    check_unknown(&m)?;
    let detail = m
        .detail
        .ok_or(ProtocolError::MissingRequired("failure.detail"))?;
    Failure::new(detail)
}

fn decode_open(mut m: pb::Open) -> Result<Open, ProtocolError> {
    let cap_bytes = m.capability.take();
    let res = (|| {
        check_unknown(&m)?;
        let cap_slice = cap_bytes
            .as_deref()
            .ok_or(ProtocolError::MissingRequired("open.capability"))?;
        let codec_str = m
            .codec
            .take()
            .ok_or(ProtocolError::MissingRequired("open.codec"))?;
        let schema_bytes = m
            .schema
            .take()
            .ok_or(ProtocolError::MissingRequired("open.schema"))?;
        Ok(Open {
            capability: Capability::from_slice(cap_slice)?,
            codec: Codec::parse(codec_str)?,
            schema: SchemaDigest::from_slice(&schema_bytes)?,
        })
    })();
    if let Some(mut buf) = cap_bytes {
        Capability::scrub(&mut buf);
    }
    res
}

fn decode_cursor_image(m: pb::CursorImage) -> Result<CursorImage, ProtocolError> {
    check_unknown(&m)?;
    let width = m
        .width
        .ok_or(ProtocolError::MissingRequired("cursor_image.width"))?;
    let height = m
        .height
        .ok_or(ProtocolError::MissingRequired("cursor_image.height"))?;
    let hot_x = m
        .hot_x
        .ok_or(ProtocolError::MissingRequired("cursor_image.hot_x"))?;
    let hot_y = m
        .hot_y
        .ok_or(ProtocolError::MissingRequired("cursor_image.hot_y"))?;
    let bgra = m
        .bgra
        .ok_or(ProtocolError::MissingRequired("cursor_image.bgra"))?;
    CursorImage::new(width, height, hot_x, hot_y, bgra)
}

fn decode_cursor(m: pb::Cursor) -> Result<Cursor, ProtocolError> {
    check_unknown(&m)?;
    match m.is.ok_or(ProtocolError::MissingOneof("cursor.is"))? {
        oneof::cursor::Is::Hidden(h) => {
            check_unknown(h.as_ref())?;
            Ok(Cursor::Hidden)
        }
        oneof::cursor::Is::Image(img) => Ok(Cursor::Image(decode_cursor_image(*img)?)),
    }
}

fn decode_representation(m: pb::Representation) -> Result<Representation, ProtocolError> {
    check_unknown(&m)?;
    let mime_str = m
        .mime
        .ok_or(ProtocolError::MissingRequired("representation.mime"))?;
    let mime = MimeType::parse(mime_str)?;
    let payload = match m
        .content
        .ok_or(ProtocolError::MissingOneof("representation.content"))?
    {
        oneof::representation::Content::Text(s) => RepresentationPayload::Text(s),
        oneof::representation::Content::Data(b) => RepresentationPayload::Bytes(b),
    };
    Representation::new(mime, payload)
}

fn decode_selection(m: pb::Selection) -> Result<Selection, ProtocolError> {
    check_unknown(&m)?;
    if !(Selection::MIN_ITEMS..=Selection::MAX_ITEMS).contains(&m.representations.len()) {
        return Err(ProtocolError::InvalidLength("selection.representations"));
    }
    let reps = m
        .representations
        .into_iter()
        .map(decode_representation)
        .collect::<Result<Vec<_>, _>>()?;
    Selection::new(reps)
}

fn decode_ended(m: pb::Ended) -> Result<Ended, ProtocolError> {
    check_unknown(&m)?;
    match m.why.ok_or(ProtocolError::MissingOneof("ended.why"))? {
        oneof::ended::Why::Displaced(d) => {
            check_unknown(d.as_ref())?;
            Ok(Ended::Displaced)
        }
        oneof::ended::Why::Refused(r) => {
            check_unknown(r.as_ref())?;
            let detail = r
                .detail
                .ok_or(ProtocolError::MissingRequired("refused.detail"))?;
            Ok(Ended::Refused(Failure::new(detail)?))
        }
    }
}

fn decode_audio_packet(m: pb::AudioPacket) -> Result<AudioPacket, ProtocolError> {
    check_unknown(&m)?;
    let pts_us = m
        .pts_us
        .ok_or(ProtocolError::MissingRequired("audio_packet.pts_us"))?;
    let samples_raw = m
        .samples
        .ok_or(ProtocolError::MissingRequired("audio_packet.samples"))?;
    let channels_raw = m
        .channels
        .ok_or(ProtocolError::MissingRequired("audio_packet.channels"))?;
    let opus = m
        .opus
        .ok_or(ProtocolError::MissingRequired("audio_packet.opus"))?;
    let samples = AudioSamples::from_u32(samples_raw)?;
    AudioPacket::new(pts_us, samples, decode_audio_channels(channels_raw), opus)
}

fn decode_audio_wish(m: pb::AudioWish) -> Result<AudioWish, ProtocolError> {
    check_unknown(&m)?;
    match m.is.ok_or(ProtocolError::MissingOneof("audio_wish.is"))? {
        oneof::audio_wish::Is::Off(o) => {
            check_unknown(o.as_ref())?;
            Ok(AudioWish::Off)
        }
        oneof::audio_wish::Is::On(o) => {
            check_unknown(o.as_ref())?;
            Ok(AudioWish::On)
        }
    }
}

fn decode_mic_wish(m: pb::MicWish) -> Result<MicWish, ProtocolError> {
    check_unknown(&m)?;
    match m.is.ok_or(ProtocolError::MissingOneof("mic_wish.is"))? {
        oneof::mic_wish::Is::Off(o) => {
            check_unknown(o.as_ref())?;
            Ok(MicWish::Off)
        }
        oneof::mic_wish::Is::On(o) => {
            check_unknown(o.as_ref())?;
            Ok(MicWish::On)
        }
    }
}

fn decode_audio_status(m: pb::AudioStatus) -> Result<AudioStatus, ProtocolError> {
    check_unknown(&m)?;
    match m.is.ok_or(ProtocolError::MissingOneof("audio_status.is"))? {
        oneof::audio_status::Is::Off(o) => {
            check_unknown(o.as_ref())?;
            Ok(AudioStatus::Off)
        }
        oneof::audio_status::Is::Active(o) => {
            check_unknown(o.as_ref())?;
            Ok(AudioStatus::Active)
        }
        oneof::audio_status::Is::Unavailable(f) => {
            Ok(AudioStatus::Unavailable(decode_failure(*f)?))
        }
    }
}

fn decode_point(m: pb::Point) -> Result<Point, ProtocolError> {
    check_unknown(&m)?;
    let x = m.x.ok_or(ProtocolError::MissingRequired("point.x"))?;
    let y = m.y.ok_or(ProtocolError::MissingRequired("point.y"))?;
    Point::new(x, y)
}

fn decode_button_change(m: pb::ButtonChange) -> Result<ButtonChange, ProtocolError> {
    check_unknown(&m)?;
    let button = m
        .button
        .ok_or(ProtocolError::MissingRequired("button_change.button"))?;
    let state = m
        .state
        .ok_or(ProtocolError::MissingRequired("button_change.state"))?;
    Ok(ButtonChange {
        button: decode_button(button),
        state: decode_button_state(state),
    })
}

fn decode_continuous_scroll(m: pb::ContinuousScroll) -> Result<ContinuousScroll, ProtocolError> {
    check_unknown(&m)?;
    let dx =
        m.dx.ok_or(ProtocolError::MissingRequired("continuous_scroll.dx"))?;
    let dy =
        m.dy.ok_or(ProtocolError::MissingRequired("continuous_scroll.dy"))?;
    let phase = m.phase.map(decode_scroll_phase);
    ContinuousScroll::new(dx, dy, phase)
}

fn decode_discrete_scroll(m: pb::DiscreteScroll) -> Result<DiscreteScroll, ProtocolError> {
    check_unknown(&m)?;
    let dx_120 = m
        .dx_120
        .ok_or(ProtocolError::MissingRequired("discrete_scroll.dx_120"))?;
    let dy_120 = m
        .dy_120
        .ok_or(ProtocolError::MissingRequired("discrete_scroll.dy_120"))?;
    DiscreteScroll::new(dx_120, dy_120)
}

fn decode_scroll(m: pb::Scroll) -> Result<Scroll, ProtocolError> {
    check_unknown(&m)?;
    match m.kind.ok_or(ProtocolError::MissingOneof("scroll.kind"))? {
        oneof::scroll::Kind::Continuous(c) => Ok(Scroll::Continuous(decode_continuous_scroll(*c)?)),
        oneof::scroll::Kind::Discrete(d) => Ok(Scroll::Discrete(decode_discrete_scroll(*d)?)),
    }
}

fn decode_pointer_frame(m: pb::PointerFrame) -> Result<PointerFrame, ProtocolError> {
    check_unknown(&m)?;
    if m.buttons.len() > PointerFrame::MAX_BUTTONS {
        return Err(ProtocolError::InvalidLength("pointer_frame.buttons"));
    }
    let at = m.at.into_option().map(decode_point).transpose()?;
    let buttons = m
        .buttons
        .into_iter()
        .map(decode_button_change)
        .collect::<Result<Vec<_>, _>>()?;
    let scroll = m.scroll.into_option().map(decode_scroll).transpose()?;
    PointerFrame::new(at, buttons, scroll)
}

fn decode_keyboard_enter(m: pb::KeyboardEnter) -> Result<KeyboardEnter, ProtocolError> {
    check_unknown(&m)?;
    let pressed = m
        .pressed
        .into_iter()
        .map(decode_key_usage)
        .collect::<Result<Vec<_>, _>>()?;
    let locked = m.locked.into_iter().map(decode_lock).collect();
    KeyboardEnter::new(pressed, locked)
}

fn decode_key(m: pb::Key) -> Result<Key, ProtocolError> {
    check_unknown(&m)?;
    let usage = m.usage.ok_or(ProtocolError::MissingRequired("key.usage"))?;
    let state = m.state.ok_or(ProtocolError::MissingRequired("key.state"))?;
    Ok(Key {
        usage: decode_key_usage(usage)?,
        state: decode_key_state(state),
    })
}

fn decode_text_commit(m: pb::TextCommit) -> Result<TextCommit, ProtocolError> {
    check_unknown(&m)?;
    let text = m
        .text
        .ok_or(ProtocolError::MissingRequired("text_commit.text"))?;
    TextCommit::new(text)
}

fn decode_text_delete(m: pb::TextDelete) -> Result<TextDelete, ProtocolError> {
    check_unknown(&m)?;
    let before = m
        .before
        .ok_or(ProtocolError::MissingRequired("text_delete.before"))?;
    let after = m
        .after
        .ok_or(ProtocolError::MissingRequired("text_delete.after"))?;
    TextDelete::new(before, after)
}

fn decode_display_wish(m: pb::DisplayWish) -> Result<DisplayWish, ProtocolError> {
    check_unknown(&m)?;
    let width = m
        .width
        .ok_or(ProtocolError::MissingRequired("display_wish.width"))?;
    let height = m
        .height
        .ok_or(ProtocolError::MissingRequired("display_wish.height"))?;
    let scale_120 = m
        .scale_120
        .ok_or(ProtocolError::MissingRequired("display_wish.scale_120"))?;
    DisplayWish::new(width, height, scale_120)
}

fn decode_holds(m: pb::Holds) -> Result<Holds, ProtocolError> {
    check_unknown(&m)?;
    match m.is.ok_or(ProtocolError::MissingOneof("holds.is"))? {
        oneof::holds::Is::Nothing(n) => {
            check_unknown(n.as_ref())?;
            Ok(Holds::Nothing)
        }
        oneof::holds::Is::Through(ver) => Ok(Holds::Through(ver)),
    }
}

fn decode_watch(m: pb::Watch) -> Result<Watch, ProtocolError> {
    check_unknown(&m)?;
    let holds = m
        .holds
        .into_option()
        .ok_or(ProtocolError::MissingRequired("watch.holds"))?;
    Ok(Watch {
        holds: decode_holds(holds)?,
    })
}

fn decode_took(m: pb::Took) -> Result<Took, ProtocolError> {
    check_unknown(&m)?;
    let version = m
        .version
        .ok_or(ProtocolError::MissingRequired("took.version"))?;
    Ok(Took { version })
}

fn decode_relay_ended(m: pb::RelayEnded) -> Result<RelayEnded, ProtocolError> {
    check_unknown(&m)?;
    match m
        .why
        .ok_or(ProtocolError::MissingOneof("relay_ended.why"))?
    {
        oneof::relay_ended::Why::NoDoor(n) => {
            check_unknown(n.as_ref())?;
            Ok(RelayEnded::NoDoor)
        }
        oneof::relay_ended::Why::Ssh(f) => Ok(RelayEnded::Ssh(decode_failure(*f)?)),
        oneof::relay_ended::Why::ControlEnded(f) => {
            Ok(RelayEnded::ControlEnded(decode_failure(*f)?))
        }
        oneof::relay_ended::Why::LaneRefused(f) => Ok(RelayEnded::LaneRefused(decode_failure(*f)?)),
        oneof::relay_ended::Why::Malformed(f) => Ok(RelayEnded::Malformed(decode_failure(*f)?)),
    }
}

impl TryFrom<pb::Opening> for Opening {
    type Error = ProtocolError;

    fn try_from(m: pb::Opening) -> Result<Self, Self::Error> {
        check_unknown(&m)?;
        match m.is.ok_or(ProtocolError::MissingOneof("opening.is"))? {
            oneof::opening::Is::Join(j) => {
                check_unknown(j.as_ref())?;
                Ok(Opening::Join)
            }
            oneof::opening::Is::Stats(s) => {
                check_unknown(s.as_ref())?;
                Ok(Opening::Stats)
            }
            oneof::opening::Is::Screenshot(s) => {
                check_unknown(s.as_ref())?;
                Ok(Opening::Screenshot)
            }
            oneof::opening::Is::Open(l) => Ok(Opening::Open(decode_link(*l)?)),
        }
    }
}

impl TryFrom<pb::Answer> for Answer {
    type Error = ProtocolError;

    fn try_from(m: pb::Answer) -> Result<Self, Self::Error> {
        check_unknown(&m)?;
        match m.is.ok_or(ProtocolError::MissingOneof("answer.is"))? {
            oneof::answer::Is::StatsJson(s) => Ok(Answer::StatsJson(StatsJson::new(s)?)),
            oneof::answer::Is::Png(b) => Ok(Answer::Png(Png::new(b)?)),
            oneof::answer::Is::Told(t) => Ok(Answer::Told(decode_told(t))),
            oneof::answer::Is::Failed(f) => Ok(Answer::Failed(decode_failure(*f)?)),
        }
    }
}

impl TryFrom<pb::Down> for Down {
    type Error = ProtocolError;

    fn try_from(mut m: pb::Down) -> Result<Self, Self::Error> {
        if let Err(e) = check_unknown(&m) {
            scrub_pb_down(&mut m);
            return Err(e);
        }
        match m.is.ok_or(ProtocolError::MissingOneof("down.is"))? {
            oneof::down::Is::Open(o) => Ok(Down::Open(decode_open(*o)?)),
            oneof::down::Is::LaneAttached(a) => {
                check_unknown(a.as_ref())?;
                Ok(Down::LaneAttached)
            }
            oneof::down::Is::Cursor(c) => Ok(Down::Cursor(decode_cursor(*c)?)),
            oneof::down::Is::Selection(s) => Ok(Down::Selection(decode_selection(*s)?)),
            oneof::down::Is::Link(l) => Ok(Down::Link(decode_link(*l)?)),
            oneof::down::Is::Ended(e) => Ok(Down::Ended(decode_ended(*e)?)),
            oneof::down::Is::Audio(a) => Ok(Down::Audio(decode_audio_packet(*a)?)),
            oneof::down::Is::AudioStatus(s) => Ok(Down::AudioStatus(decode_audio_status(*s)?)),
            oneof::down::Is::MicStatus(s) => Ok(Down::MicStatus(decode_audio_status(*s)?)),
        }
    }
}

impl TryFrom<pb::Up> for Up {
    type Error = ProtocolError;

    fn try_from(m: pb::Up) -> Result<Self, Self::Error> {
        check_unknown(&m)?;
        match m.is.ok_or(ProtocolError::MissingOneof("up.is"))? {
            oneof::up::Is::Pointer(p) => Ok(Up::Pointer(decode_pointer_frame(*p)?)),
            oneof::up::Is::KeyboardEnter(ke) => Ok(Up::KeyboardEnter(decode_keyboard_enter(*ke)?)),
            oneof::up::Is::Key(k) => Ok(Up::Key(decode_key(*k)?)),
            oneof::up::Is::Leave(l) => {
                check_unknown(l.as_ref())?;
                Ok(Up::Leave)
            }
            oneof::up::Is::TextCommit(tc) => Ok(Up::TextCommit(decode_text_commit(*tc)?)),
            oneof::up::Is::TextDelete(td) => Ok(Up::TextDelete(decode_text_delete(*td)?)),
            oneof::up::Is::Selection(s) => Ok(Up::Selection(decode_selection(*s)?)),
            oneof::up::Is::Display(d) => Ok(Up::Display(decode_display_wish(*d)?)),
            oneof::up::Is::Watch(w) => Ok(Up::Watch(decode_watch(*w)?)),
            oneof::up::Is::Unwatch(u) => {
                check_unknown(u.as_ref())?;
                Ok(Up::Unwatch)
            }
            oneof::up::Is::Took(t) => Ok(Up::Took(decode_took(*t)?)),
            oneof::up::Is::Audio(a) => Ok(Up::Audio(decode_audio_wish(*a)?)),
            oneof::up::Is::Mic(mw) => Ok(Up::Mic(decode_mic_wish(*mw)?)),
            oneof::up::Is::MicPacket(p) => Ok(Up::MicPacket(decode_audio_packet(*p)?)),
            oneof::up::Is::Tablet(t) => Ok(Up::Tablet(decode_tablet_frame(*t)?)),
        }
    }
}

impl TryFrom<pb::LaneOpening> for LaneOpening {
    type Error = ProtocolError;

    fn try_from(mut m: pb::LaneOpening) -> Result<Self, Self::Error> {
        let cap_bytes = m.capability.take();
        let res = (|| {
            check_unknown(&m)?;
            let cap_slice = cap_bytes
                .as_deref()
                .ok_or(ProtocolError::MissingRequired("lane_opening.capability"))?;
            let holds = std::mem::take(&mut m.holds)
                .into_option()
                .ok_or(ProtocolError::MissingRequired("lane_opening.holds"))?;
            Ok(LaneOpening {
                capability: Capability::from_slice(cap_slice)?,
                holds: decode_holds(holds)?,
            })
        })();
        if let Some(mut buf) = cap_bytes {
            Capability::scrub(&mut buf);
        }
        res
    }
}

impl TryFrom<pb::Frame> for Frame {
    type Error = ProtocolError;

    fn try_from(m: pb::Frame) -> Result<Self, Self::Error> {
        check_unknown(&m)?;
        let version = m
            .version
            .ok_or(ProtocolError::MissingRequired("frame.version"))?;
        let coding = m
            .coding
            .ok_or(ProtocolError::MissingRequired("frame.coding"))?;
        let pipe_us = m
            .pipe_us
            .ok_or(ProtocolError::MissingRequired("frame.pipe_us"))?;
        let av1 = m.av1.ok_or(ProtocolError::MissingRequired("frame.av1"))?;
        Frame::new(version, decode_coding(coding), pipe_us, av1)
    }
}

impl TryFrom<pb::FromPage> for FromPage {
    type Error = ProtocolError;

    fn try_from(mut m: pb::FromPage) -> Result<Self, Self::Error> {
        if let Err(e) = check_unknown(&m) {
            scrub_pb_from_page(&mut m);
            return Err(e);
        }
        match m.is.ok_or(ProtocolError::MissingOneof("from_page.is"))? {
            oneof::from_page::Is::Up(u) => Ok(FromPage::Up(Up::try_from(*u)?)),
            oneof::from_page::Is::OpenLane(l) => Ok(FromPage::OpenLane(LaneOpening::try_from(*l)?)),
        }
    }
}

impl TryFrom<pb::ToPage> for ToPage {
    type Error = ProtocolError;

    fn try_from(mut m: pb::ToPage) -> Result<Self, Self::Error> {
        if let Err(e) = check_unknown(&m) {
            scrub_pb_to_page(&mut m);
            return Err(e);
        }
        match m.is.ok_or(ProtocolError::MissingOneof("to_page.is"))? {
            oneof::to_page::Is::Down(d) => Ok(ToPage::Down(Down::try_from(*d)?)),
            oneof::to_page::Is::Frame(f) => Ok(ToPage::Frame(Frame::try_from(*f)?)),
            oneof::to_page::Is::LaneEnded(le) => {
                check_unknown(le.as_ref())?;
                Ok(ToPage::LaneEnded)
            }
            oneof::to_page::Is::Ended(e) => Ok(ToPage::Ended(decode_relay_ended(*e)?)),
        }
    }
}
