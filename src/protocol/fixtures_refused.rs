//! Deterministic refused conformance vectors covering all 26 `RefusalRule`s.
//! Every vector violates exactly one rule so refusal classification is order-independent.

use super::{append_bytes_field, append_varint_field, refused_framed_case, refused_msg_case};
use crate::proto::skiff as pb;
use crate::proto::skiff::__buffa::oneof;
use crate::proto::skiff::fixtures as fpb;
use crate::protocol::*;
use buffa::{Enumeration as _, Message as _, MessageField};

fn wrap_down(is: oneof::down::Is) -> Vec<u8> {
    pb::Down {
        is: Some(is),
        ..Default::default()
    }
    .encode_to_vec()
}

fn wrap_up(is: oneof::up::Is) -> Vec<u8> {
    pb::Up {
        is: Some(is),
        ..Default::default()
    }
    .encode_to_vec()
}

fn wrap_opening_url(raw: &str) -> Vec<u8> {
    pb::Opening {
        is: Some(oneof::opening::Is::from(pb::OpenTarget {
            kind: Some(oneof::open_target::Kind::from(pb::Url {
                raw: Some(raw.to_owned()),
                ..Default::default()
            })),
            ..Default::default()
        })),
        ..Default::default()
    }
    .encode_to_vec()
}

fn wrap_down_surface_show(show: pb::SurfaceShow) -> Vec<u8> {
    wrap_down(oneof::down::Is::from(pb::OpenTarget {
        kind: Some(oneof::open_target::Kind::from(pb::SurfaceAction {
            is: Some(oneof::surface_action::Is::from(show)),
            ..Default::default()
        })),
        ..Default::default()
    }))
}

fn wrap_up_scroll(kind: oneof::scroll::Kind) -> Vec<u8> {
    wrap_up(oneof::up::Is::from(pb::PointerEvent {
        is: Some(oneof::pointer_event::Is::from(pb::Scroll {
            kind: Some(kind),
            ..Default::default()
        })),
        ..Default::default()
    }))
}

pub(super) fn build_refused_cases() -> Vec<fpb::WireCase> {
    use fpb::MessageKind as K;
    use fpb::RefusalRule as R;
    let mut v = Vec::with_capacity(110);

    // 1. TRUNCATED
    v.push(refused_framed_case(
        "refused/framed/truncated_varint_1",
        vec![0x80],
        R::REFUSAL_RULE_TRUNCATED,
    ));
    v.push(refused_framed_case(
        "refused/framed/truncated_varint_2",
        vec![0x81, 0x80],
        R::REFUSAL_RULE_TRUNCATED,
    ));
    v.push(refused_framed_case(
        "refused/framed/truncated_body",
        vec![0x05, 0x0a, 0x0b],
        R::REFUSAL_RULE_TRUNCATED,
    ));

    // 2. OVERLONG_VARINT
    v.push(refused_framed_case(
        "refused/framed/overlong_varint_zero",
        vec![0x80, 0x00],
        R::REFUSAL_RULE_OVERLONG_VARINT,
    ));
    v.push(refused_framed_case(
        "refused/framed/overlong_varint_nonzero",
        vec![0x83, 0x00, 0x01, 0x02, 0x03],
        R::REFUSAL_RULE_OVERLONG_VARINT,
    ));
    v.push(refused_framed_case(
        "refused/framed/overlong_varint_6_bytes",
        vec![0x80, 0x80, 0x80, 0x80, 0x80, 0x01],
        R::REFUSAL_RULE_OVERLONG_VARINT,
    ));
    v.push(refused_framed_case(
        "refused/framed/overlong_varint_11_bytes",
        vec![
            0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01,
        ],
        R::REFUSAL_RULE_OVERLONG_VARINT,
    ));

    // 3. OVER_MAX_MESSAGE
    let mut over_max = Vec::new();
    encode_varint((MAX_MESSAGE + 1) as u64, &mut over_max);
    v.push(refused_framed_case(
        "refused/framed/over_max_plus_one",
        over_max,
        R::REFUSAL_RULE_OVER_MAX_MESSAGE,
    ));
    let mut u32_max = Vec::new();
    encode_varint(u64::from(u32::MAX), &mut u32_max);
    v.push(refused_framed_case(
        "refused/framed/over_max_u32",
        u32_max,
        R::REFUSAL_RULE_OVER_MAX_MESSAGE,
    ));

    // 4. WIRE_DECODE
    v.push(refused_msg_case(
        "refused/wire/invalid_wire_type_6",
        K::MESSAGE_KIND_DOWN,
        vec![0x0e],
        R::REFUSAL_RULE_WIRE_DECODE,
    ));
    v.push(refused_msg_case(
        "refused/wire/field_number_zero",
        K::MESSAGE_KIND_UP,
        vec![0x00],
        R::REFUSAL_RULE_WIRE_DECODE,
    ));
    v.push(refused_msg_case(
        "refused/wire/truncated_submessage",
        K::MESSAGE_KIND_OPENING,
        vec![0x0a, 0x05, 0x01],
        R::REFUSAL_RULE_WIRE_DECODE,
    ));
    v.push(refused_msg_case(
        "refused/wire/invalid_utf8",
        K::MESSAGE_KIND_ANSWER,
        vec![0x0a, 0x02, 0xff, 0xfe],
        R::REFUSAL_RULE_WIRE_DECODE,
    ));
    v.push(refused_msg_case(
        "refused/wire/wire_type_mismatch",
        K::MESSAGE_KIND_FRAME,
        vec![0x09, 0, 0, 0, 0, 0, 0, 0, 0],
        R::REFUSAL_RULE_WIRE_DECODE,
    ));

    // 5. UNKNOWN_FIELD (top-level, nested empty, nested struct, and closed enums)
    let mut top_unk = Down::LaneAttached.encode();
    append_varint_field(99, 1, &mut top_unk);
    v.push(refused_msg_case(
        "refused/unknown/top_level_field",
        K::MESSAGE_KIND_DOWN,
        top_unk,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut leave_unk_inner = Vec::new();
    append_varint_field(1, 42, &mut leave_unk_inner);
    let mut leave_unk = Vec::new();
    append_bytes_field(4, &leave_unk_inner, &mut leave_unk);
    v.push(refused_msg_case(
        "refused/unknown/nested_empty_leave",
        K::MESSAGE_KIND_UP,
        leave_unk,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut point_unk_inner = pb::Point {
        x: Some(10),
        y: Some(20),
        ..Default::default()
    }
    .encode_to_vec();
    append_varint_field(9, 1, &mut point_unk_inner);
    let mut pm_unk = Vec::new();
    append_bytes_field(1, &point_unk_inner, &mut pm_unk);
    let mut pe_unk = Vec::new();
    append_bytes_field(1, &pm_unk, &mut pe_unk);
    let mut up_pe_unk = Vec::new();
    append_bytes_field(1, &pe_unk, &mut up_pe_unk);
    v.push(refused_msg_case(
        "refused/unknown/nested_point",
        K::MESSAGE_KIND_UP,
        up_pe_unk,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut ans_bad_told = Vec::new();
    append_varint_field(3, 99, &mut ans_bad_told);
    v.push(refused_msg_case(
        "refused/unknown/enum_answer_told",
        K::MESSAGE_KIND_ANSWER,
        ans_bad_told,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut bad_audio_pkt = Vec::new();
    append_varint_field(1, 1000, &mut bad_audio_pkt);
    append_varint_field(2, 480, &mut bad_audio_pkt);
    append_varint_field(3, 3, &mut bad_audio_pkt); // unknown AudioChannels
    append_bytes_field(4, &[0xAA], &mut bad_audio_pkt);
    let mut down_bad_chan = Vec::new();
    append_bytes_field(7, &bad_audio_pkt, &mut down_bad_chan);
    v.push(refused_msg_case(
        "refused/unknown/enum_audio_channels",
        K::MESSAGE_KIND_DOWN,
        down_bad_chan,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut up_bad_stream_wish = Vec::new();
    append_varint_field(11, 99, &mut up_bad_stream_wish); // unknown StreamWish
    v.push(refused_msg_case(
        "refused/unknown/enum_stream_wish",
        K::MESSAGE_KIND_UP,
        up_bad_stream_wish,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut bad_sm = pb::ScrollMove {
        dx: Some(10),
        dy: Some(0),
        phase: None,
        ..Default::default()
    }
    .encode_to_vec();
    append_varint_field(3, 99, &mut bad_sm); // unknown ScrollMovePhase
    let mut bad_cs = Vec::new();
    append_bytes_field(1, &bad_sm, &mut bad_cs);
    let mut bad_scroll = Vec::new();
    append_bytes_field(1, &bad_cs, &mut bad_scroll);
    let mut bad_pe = Vec::new();
    append_bytes_field(3, &bad_scroll, &mut bad_pe);
    let mut up_bad_phase = Vec::new();
    append_bytes_field(1, &bad_pe, &mut up_bad_phase);
    v.push(refused_msg_case(
        "refused/unknown/enum_scroll_move_phase",
        K::MESSAGE_KIND_UP,
        up_bad_phase,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut bad_cs_stop = Vec::new();
    append_varint_field(2, 99, &mut bad_cs_stop); // unknown ScrollStop
    let mut bad_scroll_stop = Vec::new();
    append_bytes_field(1, &bad_cs_stop, &mut bad_scroll_stop);
    let mut bad_pe_stop = Vec::new();
    append_bytes_field(3, &bad_scroll_stop, &mut bad_pe_stop);
    let mut up_bad_stop = Vec::new();
    append_bytes_field(1, &bad_pe_stop, &mut up_bad_stop);
    v.push(refused_msg_case(
        "refused/unknown/enum_scroll_stop",
        K::MESSAGE_KIND_UP,
        up_bad_stop,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut ke_bad_packed = Vec::new();
    append_bytes_field(1, &[0x04, 0x32], &mut ke_bad_packed); // 0x32 is gap in KeyUsage
    let mut up_ke_packed = Vec::new();
    append_bytes_field(2, &ke_bad_packed, &mut up_ke_packed);
    v.push(refused_msg_case(
        "refused/unknown/enum_keyboard_enter_pressed_packed",
        K::MESSAGE_KIND_UP,
        up_ke_packed,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut ke_bad_unpacked = Vec::new();
    append_varint_field(1, 0x00, &mut ke_bad_unpacked);
    let mut up_ke_unpacked = Vec::new();
    append_bytes_field(2, &ke_bad_unpacked, &mut up_ke_unpacked);
    v.push(refused_msg_case(
        "refused/unknown/enum_keyboard_enter_pressed_unpacked",
        K::MESSAGE_KIND_UP,
        up_ke_unpacked,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut bad_frame_coding = Vec::new();
    append_varint_field(1, 1, &mut bad_frame_coding);
    append_varint_field(2, 3, &mut bad_frame_coding); // unknown Coding
    append_varint_field(3, 100, &mut bad_frame_coding);
    append_bytes_field(4, &[0x12, 0x00], &mut bad_frame_coding);
    v.push(refused_msg_case(
        "refused/unknown/enum_frame_coding",
        K::MESSAGE_KIND_FRAME,
        bad_frame_coding,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    // 6. MISSING_ONEOF
    v.push(refused_msg_case(
        "refused/missing_oneof/opening",
        K::MESSAGE_KIND_OPENING,
        vec![],
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/answer",
        K::MESSAGE_KIND_ANSWER,
        vec![],
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/down",
        K::MESSAGE_KIND_DOWN,
        vec![],
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/up",
        K::MESSAGE_KIND_UP,
        vec![],
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/from_page",
        K::MESSAGE_KIND_FROM_PAGE,
        vec![],
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/to_page",
        K::MESSAGE_KIND_TO_PAGE,
        vec![],
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/open_target",
        K::MESSAGE_KIND_OPENING,
        pb::Opening {
            is: Some(oneof::opening::Is::from(pb::OpenTarget::default())),
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/surface_action",
        K::MESSAGE_KIND_OPENING,
        pb::Opening {
            is: Some(oneof::opening::Is::from(pb::OpenTarget {
                kind: Some(oneof::open_target::Kind::from(pb::SurfaceAction::default())),
                ..Default::default()
            })),
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/cursor",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Cursor::default())),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/audio_status",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::AudioStatus(Box::default())),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/watch_state",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::WatchState::default())),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/holds",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::WatchState {
            is: Some(oneof::watch_state::Is::from(pb::Holds::default())),
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/pointer_event",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::PointerEvent::default())),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/continuous_scroll",
        K::MESSAGE_KIND_UP,
        wrap_up_scroll(oneof::scroll::Kind::from(pb::ContinuousScroll::default())),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/text_delete",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TextDelete::default())),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/representation_content",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![pb::Representation {
                mime: Some("text/plain".to_owned()),
                content: None,
                ..Default::default()
            }],
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));

    // 7. MISSING_REQUIRED
    v.push(refused_msg_case(
        "refused/missing_required/open_capability",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Open {
            capability: None,
            codec: Some("av01.0.04M.08".to_owned()),
            schema: Some(SCHEMA_DIGEST.to_vec()),
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_REQUIRED,
    ));
    v.push(refused_msg_case(
        "refused/missing_required/audio_pts",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::AudioPacket {
            pts_us: None,
            samples: Some(480),
            channels: Some(pb::AudioChannels::AUDIO_CHANNELS_STEREO),
            opus: Some(vec![0xFC]),
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_REQUIRED,
    ));
    v.push(refused_msg_case(
        "refused/missing_required/display_scale",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::DisplayWish {
            width: Some(1920),
            height: Some(1080),
            scale_120: None,
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_REQUIRED,
    ));
    v.push(refused_msg_case(
        "refused/missing_required/lane_opening_holds",
        K::MESSAGE_KIND_LANE_OPENING,
        pb::LaneOpening {
            capability: Some(vec![0x11; 32]),
            holds: MessageField::default(),
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_MISSING_REQUIRED,
    ));
    v.push(refused_msg_case(
        "refused/missing_required/frame_av1",
        K::MESSAGE_KIND_FRAME,
        pb::Frame {
            version: Some(1),
            coding: Some(pb::Coding::CODING_KEY),
            pipe_us: Some(50),
            av1: None,
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_MISSING_REQUIRED,
    ));

    // 8. OUT_OF_RANGE
    v.push(refused_msg_case(
        "refused/out_of_range/display_width_0",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::DisplayWish {
            width: Some(0),
            height: Some(100),
            scale_120: Some(120),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/display_width_16385",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::DisplayWish {
            width: Some(16_385),
            height: Some(100),
            scale_120: Some(120),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/display_scale_29",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::DisplayWish {
            width: Some(100),
            height: Some(100),
            scale_120: Some(29),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/display_scale_1201",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::DisplayWish {
            width: Some(100),
            height: Some(100),
            scale_120: Some(1201),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/point_x_too_large",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::PointerEvent {
            is: Some(oneof::pointer_event::Is::from(pb::PointerMove {
                at: MessageField::some(pb::Point {
                    x: Some(Point::MAX + 1),
                    y: Some(0),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/scroll_move_dx_low",
        K::MESSAGE_KIND_UP,
        wrap_up_scroll(oneof::scroll::Kind::from(pb::ContinuousScroll {
            is: Some(oneof::continuous_scroll::Is::from(pb::ScrollMove {
                dx: Some(ScrollMove::MIN - 1),
                dy: Some(0),
                phase: None,
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/discrete_scroll_dy_high",
        K::MESSAGE_KIND_UP,
        wrap_up_scroll(oneof::scroll::Kind::from(pb::DiscreteScroll {
            dx_120: Some(0),
            dy_120: Some(DiscreteScroll::MAX + 1),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/cursor_height_513",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Cursor {
            is: Some(oneof::cursor::Is::from(pb::CursorImage {
                width: Some(1),
                height: Some(513),
                hot_x: Some(0),
                hot_y: Some(0),
                bgra: Some(vec![0u8; 513 * 4]),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/text_delete_before_0",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TextDelete {
            is: Some(oneof::text_delete::Is::Before(0)),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/text_delete_after_0",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TextDelete {
            is: Some(oneof::text_delete::Is::After(0)),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/text_delete_both_after_0",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TextDelete {
            is: Some(oneof::text_delete::Is::from(pb::TextDeleteRange {
                before: Some(1),
                after: Some(0),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/text_delete_before_1025",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TextDelete {
            is: Some(oneof::text_delete::Is::Before(1025)),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));

    // 9. INVALID_LENGTH
    v.push(refused_msg_case(
        "refused/invalid_length/open_capability_31",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Open {
            capability: Some(vec![0x11; 31]),
            codec: Some("av01.0.04M.08".to_owned()),
            schema: Some(SCHEMA_DIGEST.to_vec()),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/answer_stats_empty",
        K::MESSAGE_KIND_ANSWER,
        pb::Answer {
            is: Some(oneof::answer::Is::StatsJson(String::new())),
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/answer_png_empty",
        K::MESSAGE_KIND_ANSWER,
        pb::Answer {
            is: Some(oneof::answer::Is::Png(vec![])),
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/failure_detail_1025",
        K::MESSAGE_KIND_ANSWER,
        pb::Answer {
            is: Some(oneof::answer::Is::from(pb::Failure {
                detail: Some("x".repeat(1025)),
                ..Default::default()
            })),
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/selection_empty",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection::default())),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/selection_33_items",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: (0..33)
                .map(|i| pb::Representation {
                    mime: Some(format!("text/x-t{i}")),
                    content: Some(oneof::representation::Content::Text("a".to_owned())),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/mime_256_chars",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![pb::Representation {
                mime: Some(format!("text/{}", "a".repeat(251))),
                content: Some(oneof::representation::Content::Text("ok".to_owned())),
                ..Default::default()
            }],
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/representation_text_empty",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![pb::Representation {
                mime: Some("text/plain".to_owned()),
                content: Some(oneof::representation::Content::Text(String::new())),
                ..Default::default()
            }],
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/audio_opus_4097",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::AudioPacket {
            pts_us: Some(0),
            samples: Some(480),
            channels: Some(pb::AudioChannels::AUDIO_CHANNELS_STEREO),
            opus: Some(vec![0u8; 4097]),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/keyboard_enter_17_keys",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::KeyboardEnter {
            pressed: KeyUsage::ALL[..17]
                .iter()
                .map(|k| pb::KeyUsage::from_i32(k.hid() as i32).unwrap())
                .collect(),
            locked: vec![],
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/text_commit_4097",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TextCommit {
            text: Some("a".repeat(4097)),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/frame_av1_empty",
        K::MESSAGE_KIND_FRAME,
        pb::Frame {
            version: Some(1),
            coding: Some(pb::Coding::CODING_KEY),
            pipe_us: Some(1),
            av1: Some(vec![]),
            ..Default::default()
        }
        .encode_to_vec(),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/url_raw_empty",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url(""),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/url_raw_8193",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url(&format!("https://example.com/{}", "a".repeat(8173))),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/pointer_buttons_empty",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::PointerEvent {
            is: Some(oneof::pointer_event::Is::from(pb::PointerButtons::default())),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));

    // 10. INVALID_PATTERN
    v.push(refused_msg_case(
        "refused/invalid_pattern/open_codec_profile_3",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Open {
            capability: Some(vec![0x11; 32]),
            codec: Some("av01.3.04M.08".to_owned()),
            schema: Some(SCHEMA_DIGEST.to_vec()),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_PATTERN,
    ));
    v.push(refused_msg_case(
        "refused/invalid_pattern/open_codec_depth_09",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Open {
            capability: Some(vec![0x11; 32]),
            codec: Some("av01.0.04M.09".to_owned()),
            schema: Some(SCHEMA_DIGEST.to_vec()),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_PATTERN,
    ));
    v.push(refused_msg_case(
        "refused/invalid_pattern/mime_uppercase",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![pb::Representation {
                mime: Some("Text/plain".to_owned()),
                content: Some(oneof::representation::Content::Data(vec![1])),
                ..Default::default()
            }],
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_PATTERN,
    ));
    v.push(refused_msg_case(
        "refused/invalid_pattern/mime_with_params",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![pb::Representation {
                mime: Some("text/plain;charset=utf-8".to_owned()),
                content: Some(oneof::representation::Content::Text("hi".to_owned())),
                ..Default::default()
            }],
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_PATTERN,
    ));

    // 11. DUPLICATE_ITEM
    v.push(refused_msg_case(
        "refused/duplicate_item/keyboard_enter_pressed",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::KeyboardEnter {
            pressed: vec![pb::KeyUsage::KEY_USAGE_KEY_A, pb::KeyUsage::KEY_USAGE_KEY_A],
            locked: vec![],
            ..Default::default()
        })),
        R::REFUSAL_RULE_DUPLICATE_ITEM,
    ));
    v.push(refused_msg_case(
        "refused/duplicate_item/keyboard_enter_locked",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::KeyboardEnter {
            pressed: vec![],
            locked: vec![pb::Lock::LOCK_CAPS, pb::Lock::LOCK_CAPS],
            ..Default::default()
        })),
        R::REFUSAL_RULE_DUPLICATE_ITEM,
    ));

    // 12. CURSOR_PIXELS
    v.push(refused_msg_case(
        "refused/cursor_pixels/wrong_byte_count",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Cursor {
            is: Some(oneof::cursor::Is::from(pb::CursorImage {
                width: Some(2),
                height: Some(2),
                hot_x: Some(0),
                hot_y: Some(0),
                bgra: Some(vec![0u8; 12]),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_CURSOR_PIXELS,
    ));

    // 13. CURSOR_HOT
    v.push(refused_msg_case(
        "refused/cursor_hot/hot_x_eq_width",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Cursor {
            is: Some(oneof::cursor::Is::from(pb::CursorImage {
                width: Some(2),
                height: Some(2),
                hot_x: Some(2),
                hot_y: Some(0),
                bgra: Some(vec![0u8; 16]),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_CURSOR_HOT,
    ));
    v.push(refused_msg_case(
        "refused/cursor_hot/hot_y_eq_height",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Cursor {
            is: Some(oneof::cursor::Is::from(pb::CursorImage {
                width: Some(2),
                height: Some(2),
                hot_x: Some(0),
                hot_y: Some(2),
                bgra: Some(vec![0u8; 16]),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_CURSOR_HOT,
    ));

    // 14. SELECTION_UNIQUE
    v.push(refused_msg_case(
        "refused/selection_unique/duplicate_mime",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![
                pb::Representation {
                    mime: Some("text/plain".to_owned()),
                    content: Some(oneof::representation::Content::Text("a".to_owned())),
                    ..Default::default()
                },
                pb::Representation {
                    mime: Some("text/plain".to_owned()),
                    content: Some(oneof::representation::Content::Text("b".to_owned())),
                    ..Default::default()
                },
            ],
            ..Default::default()
        })),
        R::REFUSAL_RULE_SELECTION_UNIQUE,
    ));

    // 15. SELECTION_TOO_LARGE (2 valid <=16 MiB representations summing to 16 MiB + 1)
    v.push(refused_msg_case(
        "refused/selection_too_large/sum_over_16mib",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![
                pb::Representation {
                    mime: Some("application/octet-stream".to_owned()),
                    content: Some(oneof::representation::Content::Data(vec![0u8; 8 << 20])),
                    ..Default::default()
                },
                pb::Representation {
                    mime: Some("image/png".to_owned()),
                    content: Some(oneof::representation::Content::Data(vec![
                        0u8;
                        (8 << 20) + 1
                    ])),
                    ..Default::default()
                },
            ],
            ..Default::default()
        })),
        R::REFUSAL_RULE_SELECTION_TOO_LARGE,
    ));

    // 16. REPRESENTATION_TEXT
    v.push(refused_msg_case(
        "refused/representation_text/text_mime_with_bytes",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![pb::Representation {
                mime: Some("text/plain".to_owned()),
                content: Some(oneof::representation::Content::Data(b"hi".to_vec())),
                ..Default::default()
            }],
            ..Default::default()
        })),
        R::REFUSAL_RULE_REPRESENTATION_TEXT,
    ));
    v.push(refused_msg_case(
        "refused/representation_text/binary_mime_with_text",
        K::MESSAGE_KIND_DOWN,
        wrap_down(oneof::down::Is::from(pb::Selection {
            representations: vec![pb::Representation {
                mime: Some("image/png".to_owned()),
                content: Some(oneof::representation::Content::Text("not bytes".to_owned())),
                ..Default::default()
            }],
            ..Default::default()
        })),
        R::REFUSAL_RULE_REPRESENTATION_TEXT,
    ));

    // 17. URL_SCHEME
    v.push(refused_msg_case(
        "refused/url_scheme/ftp",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("ftp://example.com/file"),
        R::REFUSAL_RULE_URL_SCHEME,
    ));
    v.push(refused_msg_case(
        "refused/url_scheme/javascript",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("javascript:alert(1)"),
        R::REFUSAL_RULE_URL_SCHEME,
    ));
    v.push(refused_msg_case(
        "refused/url_scheme/uppercase_https",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("HTTPS://example.com"),
        R::REFUSAL_RULE_URL_SCHEME,
    ));

    // 18. URL_INVALID
    v.push(refused_msg_case(
        "refused/url_invalid/space_in_path",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("https://example.com/a b"),
        R::REFUSAL_RULE_URL_INVALID,
    ));
    v.push(refused_msg_case(
        "refused/url_invalid/unclosed_ipv6",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("https://[::1/path"),
        R::REFUSAL_RULE_URL_INVALID,
    ));
    v.push(refused_msg_case(
        "refused/url_invalid/bad_percent",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("http://example.com/%ZZ"),
        R::REFUSAL_RULE_URL_INVALID,
    ));
    v.push(refused_msg_case(
        "refused/url_invalid/port_overflow",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("http://example.com:65536/path"),
        R::REFUSAL_RULE_URL_INVALID,
    ));

    // 19. URL_WITHOUT_HOST
    v.push(refused_msg_case(
        "refused/url_without_host/empty",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("https://"),
        R::REFUSAL_RULE_URL_WITHOUT_HOST,
    ));
    v.push(refused_msg_case(
        "refused/url_without_host/triple_slash",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("https:///path"),
        R::REFUSAL_RULE_URL_WITHOUT_HOST,
    ));
    v.push(refused_msg_case(
        "refused/url_without_host/port_only",
        K::MESSAGE_KIND_OPENING,
        wrap_opening_url("http://:8080/path"),
        R::REFUSAL_RULE_URL_WITHOUT_HOST,
    ));

    // 20. POINTER_BUTTONS_UNIQUE
    v.push(refused_msg_case(
        "refused/pointer_buttons_unique/duplicate_primary",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::PointerEvent {
            is: Some(oneof::pointer_event::Is::from(pb::PointerButtons {
                buttons: vec![
                    pb::ButtonChange {
                        button: Some(pb::Button::BUTTON_PRIMARY),
                        state: Some(pb::ButtonState::BUTTON_STATE_PRESSED),
                        ..Default::default()
                    },
                    pb::ButtonChange {
                        button: Some(pb::Button::BUTTON_PRIMARY),
                        state: Some(pb::ButtonState::BUTTON_STATE_RELEASED),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_POINTER_BUTTONS_UNIQUE,
    ));

    // 21. SCROLL_MOVE_EMPTY
    for (label, phase) in [
        ("zero_no_phase", None),
        (
            "zero_began",
            Some(pb::ScrollMovePhase::SCROLL_MOVE_PHASE_BEGAN),
        ),
        (
            "zero_changed",
            Some(pb::ScrollMovePhase::SCROLL_MOVE_PHASE_CHANGED),
        ),
    ] {
        v.push(refused_msg_case(
            &format!("refused/scroll_move_empty/{label}"),
            K::MESSAGE_KIND_UP,
            wrap_up_scroll(oneof::scroll::Kind::from(pb::ContinuousScroll {
                is: Some(oneof::continuous_scroll::Is::from(pb::ScrollMove {
                    dx: Some(0),
                    dy: Some(0),
                    phase,
                    ..Default::default()
                })),
                ..Default::default()
            })),
            R::REFUSAL_RULE_SCROLL_MOVE_EMPTY,
        ));
    }

    // 22. DISCRETE_SCROLL_EMPTY
    v.push(refused_msg_case(
        "refused/discrete_scroll_empty/zero",
        K::MESSAGE_KIND_UP,
        wrap_up_scroll(oneof::scroll::Kind::from(pb::DiscreteScroll {
            dx_120: Some(0),
            dy_120: Some(0),
            ..Default::default()
        })),
        R::REFUSAL_RULE_DISCRETE_SCROLL_EMPTY,
    ));

    // 23. TEXT_COMMIT_NUL
    v.push(refused_msg_case(
        "refused/text_commit_nul/embedded_nul",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TextCommit {
            text: Some("a\0b".to_owned()),
            ..Default::default()
        })),
        R::REFUSAL_RULE_TEXT_COMMIT_NUL,
    ));

    // 24. AUDIO_SAMPLES
    for bad in [0u32, 500u32] {
        v.push(refused_msg_case(
            &format!("refused/audio_samples/invalid_{bad}"),
            K::MESSAGE_KIND_DOWN,
            wrap_down(oneof::down::Is::from(pb::AudioPacket {
                pts_us: Some(100),
                samples: Some(bad),
                channels: Some(pb::AudioChannels::AUDIO_CHANNELS_MONO),
                opus: Some(vec![0xFC]),
                ..Default::default()
            })),
            R::REFUSAL_RULE_AUDIO_SAMPLES,
        ));
    }

    // Tablet bounds, required fields, unknown enum, missing oneof, and length checks
    let valid_pb_hover = || pb::HoverPose {
        at: MessageField::some(pb::Point {
            x: Some(256),
            y: Some(512),
            ..Default::default()
        }),
        distance: Some(1024),
        tilt_x_256: Some(0),
        tilt_y_256: Some(0),
        rotation_256: Some(0),
        dt_us: Some(0),
        ..Default::default()
    };
    let valid_pb_contact = || pb::ContactPose {
        at: MessageField::some(pb::Point {
            x: Some(256),
            y: Some(512),
            ..Default::default()
        }),
        pressure: Some(1024),
        tilt_x_256: Some(0),
        tilt_y_256: Some(0),
        rotation_256: Some(0),
        dt_us: Some(0),
        ..Default::default()
    };
    let valid_pb_pose = || pb::TabletPose {
        state: Some(oneof::tablet_pose::State::from(valid_pb_contact())),
        ..Default::default()
    };

    v.push(refused_msg_case(
        "refused/missing_oneof/tablet_frame",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame::default())),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/tablet_update",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletUpdate::default())),
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_oneof/tablet_pose",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletProximityIn {
                tool: Some(pb::TabletTool::TABLET_TOOL_PEN),
                pose: MessageField::some(pb::TabletPose::default()),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));

    let mut bad_tablet_tool_in = Vec::new();
    append_varint_field(1, 99, &mut bad_tablet_tool_in); // unknown TabletTool
    append_bytes_field(2, &valid_pb_pose().encode_to_vec(), &mut bad_tablet_tool_in);
    let mut bad_tablet_frame = Vec::new();
    append_bytes_field(1, &bad_tablet_tool_in, &mut bad_tablet_frame);
    let mut up_bad_tablet_tool = Vec::new();
    append_bytes_field(14, &bad_tablet_frame, &mut up_bad_tablet_tool);
    v.push(refused_msg_case(
        "refused/unknown/enum_tablet_tool",
        K::MESSAGE_KIND_UP,
        up_bad_tablet_tool,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    let mut bad_gesture_frame = Vec::new();
    append_varint_field(4, 99, &mut bad_gesture_frame); // unknown TabletGesture
    let mut up_bad_gesture = Vec::new();
    append_bytes_field(14, &bad_gesture_frame, &mut up_bad_gesture);
    v.push(refused_msg_case(
        "refused/unknown/enum_tablet_gesture",
        K::MESSAGE_KIND_UP,
        up_bad_gesture,
        R::REFUSAL_RULE_UNKNOWN_FIELD,
    ));

    v.push(refused_msg_case(
        "refused/out_of_range/tablet_pressure_65536",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletProximityIn {
                tool: Some(pb::TabletTool::TABLET_TOOL_PEN),
                pose: MessageField::some(pb::TabletPose {
                    state: Some(oneof::tablet_pose::State::from(pb::ContactPose {
                        pressure: Some(65_536),
                        ..valid_pb_contact()
                    })),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/tablet_distance_65536",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletProximityIn {
                tool: Some(pb::TabletTool::TABLET_TOOL_PEN),
                pose: MessageField::some(pb::TabletPose {
                    state: Some(oneof::tablet_pose::State::from(pb::HoverPose {
                        distance: Some(65_536),
                        ..valid_pb_hover()
                    })),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/tablet_tilt_x_low",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletProximityIn {
                tool: Some(pb::TabletTool::TABLET_TOOL_PEN),
                pose: MessageField::some(pb::TabletPose {
                    state: Some(oneof::tablet_pose::State::from(pb::HoverPose {
                        tilt_x_256: Some(i32::from(HoverPose::MIN_TILT_256) - 1),
                        ..valid_pb_hover()
                    })),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/tablet_rotation_92160",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletProximityIn {
                tool: Some(pb::TabletTool::TABLET_TOOL_PEN),
                pose: MessageField::some(pb::TabletPose {
                    state: Some(oneof::tablet_pose::State::from(pb::ContactPose {
                        rotation_256: Some(ContactPose::MAX_ROTATION_256 + 1),
                        ..valid_pb_contact()
                    })),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/tablet_dt_us_100001",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletProximityIn {
                tool: Some(pb::TabletTool::TABLET_TOOL_PEN),
                pose: MessageField::some(pb::TabletPose {
                    state: Some(oneof::tablet_pose::State::from(pb::HoverPose {
                        dt_us: Some(HoverPose::MAX_DT_US + 1),
                        ..valid_pb_hover()
                    })),
                    ..Default::default()
                }),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/tablet_poses_empty",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletUpdate {
                is: Some(oneof::tablet_update::Is::from(pb::TabletPoses::default())),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/tablet_poses_65",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletUpdate {
                is: Some(oneof::tablet_update::Is::from(pb::TabletPoses {
                    poses: vec![valid_pb_pose(); TabletPoses::MAX_POSES + 1],
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/tablet_buttons_empty",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletUpdate {
                is: Some(oneof::tablet_update::Is::from(pb::TabletButtons::default())),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));

    // 25. TABLET_BUTTONS_UNIQUE
    v.push(refused_msg_case(
        "refused/tablet_buttons_unique/duplicate_stylus",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::TabletFrame {
            event: Some(oneof::tablet_frame::Event::from(pb::TabletUpdate {
                is: Some(oneof::tablet_update::Is::from(pb::TabletButtons {
                    buttons: vec![
                        pb::TabletButtonChange {
                            button: Some(pb::TabletButton::TABLET_BUTTON_STYLUS),
                            state: Some(pb::ButtonState::BUTTON_STATE_PRESSED),
                            ..Default::default()
                        },
                        pb::TabletButtonChange {
                            button: Some(pb::TabletButton::TABLET_BUTTON_STYLUS),
                            state: Some(pb::ButtonState::BUTTON_STATE_RELEASED),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        })),
        R::REFUSAL_RULE_TABLET_BUTTONS_UNIQUE,
    ));

    // Deliver refusal cases + 26. DELIVER_TEXT_NUL
    v.push(refused_msg_case(
        "refused/missing_oneof/up_deliver_missing_payload",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::Deliver {
            payload: None,
            submit: Some(false),
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_ONEOF,
    ));
    v.push(refused_msg_case(
        "refused/missing_required/up_deliver_missing_submit",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::Deliver {
            payload: Some(oneof::deliver::Payload::Text("hello".to_owned())),
            submit: None,
            ..Default::default()
        })),
        R::REFUSAL_RULE_MISSING_REQUIRED,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/up_deliver_empty_text",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::Deliver {
            payload: Some(oneof::deliver::Payload::Text(String::new())),
            submit: Some(false),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/up_deliver_empty_png",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::Deliver {
            payload: Some(oneof::deliver::Payload::Png(vec![])),
            submit: Some(true),
            ..Default::default()
        })),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));

    // 26. DELIVER_TEXT_NUL
    v.push(refused_msg_case(
        "refused/deliver_text_nul/up_deliver_text_nul",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::Deliver {
            payload: Some(oneof::deliver::Payload::Text("a\0b".to_owned())),
            submit: Some(true),
            ..Default::default()
        })),
        R::REFUSAL_RULE_DELIVER_TEXT_NUL,
    ));

    // SurfaceShow & targeted Deliver boundary refusals
    let valid_surface_url = || {
        MessageField::some(pb::Url {
            raw: Some("https://example.org/app".to_owned()),
            ..Default::default()
        })
    };
    v.push(refused_msg_case(
        "refused/missing_required/surface_show_missing_url",
        K::MESSAGE_KIND_DOWN,
        wrap_down_surface_show(pb::SurfaceShow {
            url: MessageField::default(),
            target: Some(1),
            origin: Some("agent-1".to_owned()),
            ..Default::default()
        }),
        R::REFUSAL_RULE_MISSING_REQUIRED,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/surface_show_target_zero",
        K::MESSAGE_KIND_DOWN,
        wrap_down_surface_show(pb::SurfaceShow {
            url: valid_surface_url(),
            target: Some(0),
            origin: None,
            ..Default::default()
        }),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/surface_show_origin_empty",
        K::MESSAGE_KIND_DOWN,
        wrap_down_surface_show(pb::SurfaceShow {
            url: valid_surface_url(),
            target: Some(1),
            origin: Some(String::new()),
            ..Default::default()
        }),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/surface_show_origin_control",
        K::MESSAGE_KIND_DOWN,
        wrap_down_surface_show(pb::SurfaceShow {
            url: valid_surface_url(),
            target: Some(1),
            origin: Some("term\nbad".to_owned()),
            ..Default::default()
        }),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/invalid_length/surface_show_origin_129_bytes",
        K::MESSAGE_KIND_DOWN,
        wrap_down_surface_show(pb::SurfaceShow {
            url: valid_surface_url(),
            target: Some(1),
            origin: Some("a".repeat(MAX_SURFACE_ORIGIN_BYTES + 1)),
            ..Default::default()
        }),
        R::REFUSAL_RULE_INVALID_LENGTH,
    ));
    v.push(refused_msg_case(
        "refused/out_of_range/up_deliver_target_zero",
        K::MESSAGE_KIND_UP,
        wrap_up(oneof::up::Is::from(pb::Deliver {
            payload: Some(oneof::deliver::Payload::Text("hello".to_owned())),
            submit: Some(true),
            target: Some(0),
            ..Default::default()
        })),
        R::REFUSAL_RULE_OUT_OF_RANGE,
    ));

    v
}
