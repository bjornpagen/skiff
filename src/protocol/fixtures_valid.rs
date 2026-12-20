//! Deterministic valid conformance vectors for `apple/Fixtures/wire.binpb`.

use super::{
    append_bytes_field, append_varint_field, valid_framed_case, valid_msg_case, valid_roundtrip,
};
use crate::proto::skiff::fixtures as fpb;
use crate::protocol::*;
use std::num::NonZeroU64;

fn cap_a() -> Capability {
    Capability::from_bytes([0x11; 32])
}

fn cap_b() -> Capability {
    Capability::from_bytes([
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d,
        0x1e, 0x1f,
    ])
}

pub(super) fn build_valid_cases() -> Vec<fpb::WireCase> {
    use fpb::MessageKind as K;
    let mut v = Vec::with_capacity(110);

    // --- Framed valid vectors ---
    v.push(valid_framed_case("valid/framed/empty", vec![]));
    v.push(valid_framed_case(
        "valid/framed/small",
        vec![0x0a, 0x0b, 0x0c],
    ));
    v.push(valid_framed_case("valid/framed/len_128", vec![0x5A; 128]));
    v.push(valid_framed_case(
        "valid/framed/len_16384",
        vec![0x3C; 16_384],
    ));

    // --- Opening (all 4 oneof arms + all OpenTarget / SurfaceAction arms) ---
    v.push(valid_roundtrip(
        "valid/opening/join",
        K::MESSAGE_KIND_OPENING,
        &Opening::Join,
    ));
    v.push(valid_roundtrip(
        "valid/opening/stats",
        K::MESSAGE_KIND_OPENING,
        &Opening::Stats,
    ));
    v.push(valid_roundtrip(
        "valid/opening/screenshot",
        K::MESSAGE_KIND_OPENING,
        &Opening::Screenshot,
    ));
    v.push(valid_roundtrip(
        "valid/opening/open_external_https",
        K::MESSAGE_KIND_OPENING,
        &Opening::Open(OpenTarget::External(
            Url::parse("https://example.com/path?q=1&b=2#frag").unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/opening/open_external_http_ipv6",
        K::MESSAGE_KIND_OPENING,
        &Opening::Open(OpenTarget::External(
            Url::parse("http://[::1]:8080/test").unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/opening/open_external_userinfo_pct",
        K::MESSAGE_KIND_OPENING,
        &Opening::Open(OpenTarget::External(
            Url::parse("https://user:pass@example.org/a%20b").unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/opening/open_surface_show",
        K::MESSAGE_KIND_OPENING,
        &Opening::Open(OpenTarget::Surface(SurfaceAction::Show(
            SurfaceShow::url_only(Url::parse("https://example.org/surface").unwrap()),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/opening/open_surface_show_with_target",
        K::MESSAGE_KIND_OPENING,
        &Opening::Open(OpenTarget::Surface(SurfaceAction::Show(
            SurfaceShow::new(
                Url::parse("https://example.org/surface").unwrap(),
                NonZeroU64::new(0x0240_0007),
                None,
            )
            .unwrap(),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/opening/open_surface_dismiss",
        K::MESSAGE_KIND_OPENING,
        &Opening::Open(OpenTarget::Surface(SurfaceAction::Dismiss)),
    ));

    // --- Answer (all 4 oneof arms + both Told variants) ---
    v.push(valid_roundtrip(
        "valid/answer/stats_json",
        K::MESSAGE_KIND_ANSWER,
        &Answer::StatsJson(StatsJson::new(r#"{"fps":60}"#).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/answer/png",
        K::MESSAGE_KIND_ANSWER,
        &Answer::Png(Png::new(vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/answer/told_viewer",
        K::MESSAGE_KIND_ANSWER,
        &Answer::Told(Told::Viewer),
    ));
    v.push(valid_roundtrip(
        "valid/answer/told_nobody",
        K::MESSAGE_KIND_ANSWER,
        &Answer::Told(Told::Nobody),
    ));
    v.push(valid_roundtrip(
        "valid/answer/failed",
        K::MESSAGE_KIND_ANSWER,
        &Answer::Failed(Failure::new("daemon busy").unwrap()),
    ));

    // --- Down (all 9 oneof arms + inner variants + all 6 Opus sample counts) ---
    v.push(valid_roundtrip(
        "valid/down/open_main_8bit",
        K::MESSAGE_KIND_DOWN,
        &Down::Open(Open {
            capability: cap_a(),
            codec: Codec::parse("av01.0.04M.08").unwrap(),
            schema: SchemaDigest::CURRENT,
        }),
    ));
    v.push(valid_roundtrip(
        "valid/down/open_pro_10bit",
        K::MESSAGE_KIND_DOWN,
        &Down::Open(Open {
            capability: cap_b(),
            codec: Codec::parse("av01.1.00M.10").unwrap(),
            schema: SchemaDigest::CURRENT,
        }),
    ));
    v.push(valid_roundtrip(
        "valid/down/open_high_12bit",
        K::MESSAGE_KIND_DOWN,
        &Down::Open(Open {
            capability: cap_a(),
            codec: Codec::parse("av01.2.31H.12").unwrap(),
            schema: SchemaDigest::CURRENT,
        }),
    ));
    v.push(valid_roundtrip(
        "valid/down/lane_attached",
        K::MESSAGE_KIND_DOWN,
        &Down::LaneAttached,
    ));
    v.push(valid_roundtrip(
        "valid/down/cursor_hidden",
        K::MESSAGE_KIND_DOWN,
        &Down::Cursor(Cursor::Hidden),
    ));
    v.push(valid_roundtrip(
        "valid/down/cursor_image_1x1",
        K::MESSAGE_KIND_DOWN,
        &Down::Cursor(Cursor::Image(
            CursorImage::new(1, 1, 0, 0, vec![0x10, 0x20, 0x30, 0xFF]).unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/down/cursor_image_2x3",
        K::MESSAGE_KIND_DOWN,
        &Down::Cursor(Cursor::Image(
            CursorImage::new(2, 3, 1, 2, (0u8..24).collect()).unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/down/selection_multi",
        K::MESSAGE_KIND_DOWN,
        &Down::Selection(
            Selection::new(vec![
                Representation::text(MimeType::parse("text/plain").unwrap(), "hello world")
                    .unwrap(),
                Representation::text(MimeType::parse("text/html").unwrap(), "<b>hi</b>").unwrap(),
                Representation::bytes(
                    MimeType::parse("image/png").unwrap(),
                    vec![0x89, 0x50, 0x4e, 0x47],
                )
                .unwrap(),
                Representation::bytes(
                    MimeType::parse("application/x-custom+vnd.foo_1").unwrap(),
                    vec![1, 2, 3],
                )
                .unwrap(),
            ])
            .unwrap(),
        ),
    ));
    v.push(valid_roundtrip(
        "valid/down/open_target_external",
        K::MESSAGE_KIND_DOWN,
        &Down::OpenTarget(OpenTarget::External(
            Url::parse("https://example.org/docs").unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/down/open_target_surface_show",
        K::MESSAGE_KIND_DOWN,
        &Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(
            SurfaceShow::url_only(Url::parse("https://example.org/app").unwrap()),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/down/open_target_surface_show_with_target_and_origin",
        K::MESSAGE_KIND_DOWN,
        &Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(
            SurfaceShow::new(
                Url::parse("https://example.org/app").unwrap(),
                NonZeroU64::new(7),
                Some("agent-1 — bash".to_string()),
            )
            .unwrap(),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/down/open_target_surface_dismiss",
        K::MESSAGE_KIND_DOWN,
        &Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Dismiss)),
    ));
    v.push(valid_roundtrip(
        "valid/down/ended_displaced",
        K::MESSAGE_KIND_DOWN,
        &Down::Ended(Ended::Displaced),
    ));
    v.push(valid_roundtrip(
        "valid/down/ended_refused",
        K::MESSAGE_KIND_DOWN,
        &Down::Ended(Ended::Refused(Failure::new("schema violation").unwrap())),
    ));
    for (label, samples, channels, pts) in [
        ("2_5ms_mono", AudioSamples::Ms2_5, AudioChannels::Mono, 0u64),
        (
            "5ms_stereo",
            AudioSamples::Ms5,
            AudioChannels::Stereo,
            5_000,
        ),
        (
            "10ms_stereo",
            AudioSamples::Ms10,
            AudioChannels::Stereo,
            10_000,
        ),
        ("20ms_mono", AudioSamples::Ms20, AudioChannels::Mono, 20_000),
        (
            "40ms_stereo",
            AudioSamples::Ms40,
            AudioChannels::Stereo,
            40_000,
        ),
        (
            "60ms_stereo_max_pts",
            AudioSamples::Ms60,
            AudioChannels::Stereo,
            u64::MAX,
        ),
    ] {
        v.push(valid_roundtrip(
            &format!("valid/down/audio_{label}"),
            K::MESSAGE_KIND_DOWN,
            &Down::Audio(AudioPacket::new(pts, samples, channels, vec![0xFC, 0xFF, 0xFE]).unwrap()),
        ));
    }
    v.push(valid_roundtrip(
        "valid/down/audio_status_off",
        K::MESSAGE_KIND_DOWN,
        &Down::AudioStatus(AudioStatus::Off),
    ));
    v.push(valid_roundtrip(
        "valid/down/audio_status_active",
        K::MESSAGE_KIND_DOWN,
        &Down::AudioStatus(AudioStatus::Active),
    ));
    v.push(valid_roundtrip(
        "valid/down/audio_status_unavailable",
        K::MESSAGE_KIND_DOWN,
        &Down::AudioStatus(AudioStatus::Unavailable(
            Failure::new("no audio sink").unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/down/mic_status_off",
        K::MESSAGE_KIND_DOWN,
        &Down::MicStatus(AudioStatus::Off),
    ));
    v.push(valid_roundtrip(
        "valid/down/mic_status_active",
        K::MESSAGE_KIND_DOWN,
        &Down::MicStatus(AudioStatus::Active),
    ));
    v.push(valid_roundtrip(
        "valid/down/mic_status_unavailable",
        K::MESSAGE_KIND_DOWN,
        &Down::MicStatus(AudioStatus::Unavailable(
            Failure::new("mic fifo unavailable").unwrap(),
        )),
    ));

    // --- Up (all 15 oneof arms + all inner variants & edges) ---
    v.push(valid_roundtrip(
        "valid/up/pointer_move_point_min",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Move(
            PointerMove::new(Point::new(0, 0).unwrap(), vec![], None).unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_move_point_max",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Move(
            PointerMove::new(Point::new(Point::MAX, Point::MAX).unwrap(), vec![], None).unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_buttons_all_5",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Buttons(
            PointerButtons::new(
                vec![
                    ButtonChange {
                        button: Button::Primary,
                        state: ButtonState::Pressed,
                    },
                    ButtonChange {
                        button: Button::Secondary,
                        state: ButtonState::Released,
                    },
                    ButtonChange {
                        button: Button::Tertiary,
                        state: ButtonState::Pressed,
                    },
                    ButtonChange {
                        button: Button::Back,
                        state: ButtonState::Released,
                    },
                    ButtonChange {
                        button: Button::Forward,
                        state: ButtonState::Pressed,
                    },
                ],
                None,
            )
            .unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_scroll_cont_move_extremes",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Scroll(Scroll::Continuous(
            ContinuousScroll::Move(
                ScrollMove::new(ScrollMove::MIN, ScrollMove::MAX, None).unwrap(),
            ),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_scroll_cont_move_began",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Scroll(Scroll::Continuous(
            ContinuousScroll::Move(ScrollMove::new(0, 256, Some(ScrollMovePhase::Began)).unwrap()),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_scroll_cont_move_changed",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Scroll(Scroll::Continuous(
            ContinuousScroll::Move(
                ScrollMove::new(-128, 0, Some(ScrollMovePhase::Changed)).unwrap(),
            ),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_scroll_cont_stop_ended",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Scroll(Scroll::Continuous(
            ContinuousScroll::Stop(ScrollStop::Ended),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_scroll_cont_stop_cancelled",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Scroll(Scroll::Continuous(
            ContinuousScroll::Stop(ScrollStop::Cancelled),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/pointer_move_buttons_discrete_extremes",
        K::MESSAGE_KIND_UP,
        &Up::Pointer(PointerEvent::Move(
            PointerMove::new(
                Point::new(1024, 2048).unwrap(),
                vec![ButtonChange {
                    button: Button::Primary,
                    state: ButtonState::Pressed,
                }],
                Some(Scroll::Discrete(
                    DiscreteScroll::new(DiscreteScroll::MIN, DiscreteScroll::MAX).unwrap(),
                )),
            )
            .unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/up/keyboard_enter_empty",
        K::MESSAGE_KIND_UP,
        &Up::KeyboardEnter(KeyboardEnter::new(vec![], vec![]).unwrap()),
    ));
    let ke_packed = Up::KeyboardEnter(
        KeyboardEnter::new(
            vec![KeyUsage::KeyA, KeyUsage::ShiftLeft, KeyUsage::MetaRight],
            vec![Lock::Caps, Lock::Num],
        )
        .unwrap(),
    );
    v.push(valid_roundtrip(
        "valid/up/keyboard_enter_packed",
        K::MESSAGE_KIND_UP,
        &ke_packed,
    ));
    // Unpacked repeated enums on wire must normalize to packed canonical encoding.
    let mut ke_inner_unpacked = Vec::new();
    append_varint_field(1, u64::from(KeyUsage::KeyA.hid()), &mut ke_inner_unpacked);
    append_varint_field(
        1,
        u64::from(KeyUsage::ShiftLeft.hid()),
        &mut ke_inner_unpacked,
    );
    append_varint_field(
        1,
        u64::from(KeyUsage::MetaRight.hid()),
        &mut ke_inner_unpacked,
    );
    append_varint_field(2, 1, &mut ke_inner_unpacked);
    append_varint_field(2, 2, &mut ke_inner_unpacked);
    let mut ke_unpacked_wire = Vec::new();
    append_bytes_field(2, &ke_inner_unpacked, &mut ke_unpacked_wire);
    v.push(valid_msg_case(
        "valid/up/keyboard_enter_unpacked_to_canonical",
        K::MESSAGE_KIND_UP,
        ke_unpacked_wire,
        ke_packed.encode(),
    ));
    v.push(valid_roundtrip(
        "valid/up/keyboard_enter_max_16",
        K::MESSAGE_KIND_UP,
        &Up::KeyboardEnter(KeyboardEnter::new(KeyUsage::ALL[..16].to_vec(), vec![]).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/key_released",
        K::MESSAGE_KIND_UP,
        &Up::Key(Key {
            usage: KeyUsage::KeyA,
            state: KeyState::Released,
        }),
    ));
    v.push(valid_roundtrip(
        "valid/up/key_pressed",
        K::MESSAGE_KIND_UP,
        &Up::Key(Key {
            usage: KeyUsage::Enter,
            state: KeyState::Pressed,
        }),
    ));
    v.push(valid_roundtrip(
        "valid/up/key_repeated",
        K::MESSAGE_KIND_UP,
        &Up::Key(Key {
            usage: KeyUsage::MetaRight,
            state: KeyState::Repeated,
        }),
    ));
    v.push(valid_roundtrip(
        "valid/up/leave",
        K::MESSAGE_KIND_UP,
        &Up::Leave,
    ));
    v.push(valid_roundtrip(
        "valid/up/text_commit_utf8",
        K::MESSAGE_KIND_UP,
        &Up::TextCommit(TextCommit::new("hello\n\tworld — 日本語 🎉").unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/text_commit_max_4096",
        K::MESSAGE_KIND_UP,
        &Up::TextCommit(TextCommit::new("a".repeat(TextCommit::MAX_BYTES)).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/text_delete_before",
        K::MESSAGE_KIND_UP,
        &Up::TextDelete(TextDelete::before(1).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/text_delete_after",
        K::MESSAGE_KIND_UP,
        &Up::TextDelete(TextDelete::after(1).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/text_delete_both_max",
        K::MESSAGE_KIND_UP,
        &Up::TextDelete(TextDelete::both(TextDelete::MAX_SIDE, TextDelete::MAX_SIDE).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/selection",
        K::MESSAGE_KIND_UP,
        &Up::Selection(
            Selection::new(vec![Representation::text(
                MimeType::parse("text/plain").unwrap(),
                "copied",
            )
            .unwrap()])
            .unwrap(),
        ),
    ));
    v.push(valid_roundtrip(
        "valid/up/display_min",
        K::MESSAGE_KIND_UP,
        &Up::Display(
            DisplayWish::new(
                DisplayWish::MIN_SIDE,
                DisplayWish::MIN_SIDE,
                DisplayWish::MIN_SCALE_120,
            )
            .unwrap(),
        ),
    ));
    v.push(valid_roundtrip(
        "valid/up/display_retina",
        K::MESSAGE_KIND_UP,
        &Up::Display(DisplayWish::new(3024, 1898, 240).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/display_max",
        K::MESSAGE_KIND_UP,
        &Up::Display(
            DisplayWish::new(
                DisplayWish::MAX_SIDE,
                DisplayWish::MAX_SIDE,
                DisplayWish::MAX_SCALE_120,
            )
            .unwrap(),
        ),
    ));
    v.push(valid_roundtrip(
        "valid/up/watch_off",
        K::MESSAGE_KIND_UP,
        &Up::Watch(WatchState::Off),
    ));
    v.push(valid_roundtrip(
        "valid/up/watch_nothing",
        K::MESSAGE_KIND_UP,
        &Up::Watch(WatchState::Watching(Holds::Nothing)),
    ));
    v.push(valid_roundtrip(
        "valid/up/watch_through_0",
        K::MESSAGE_KIND_UP,
        &Up::Watch(WatchState::Watching(Holds::Through(0))),
    ));
    v.push(valid_roundtrip(
        "valid/up/watch_through_max",
        K::MESSAGE_KIND_UP,
        &Up::Watch(WatchState::Watching(Holds::Through(u32::MAX))),
    ));
    v.push(valid_roundtrip(
        "valid/up/took_0",
        K::MESSAGE_KIND_UP,
        &Up::Took(0),
    ));
    v.push(valid_roundtrip(
        "valid/up/took_42",
        K::MESSAGE_KIND_UP,
        &Up::Took(42),
    ));
    v.push(valid_roundtrip(
        "valid/up/audio_off",
        K::MESSAGE_KIND_UP,
        &Up::Audio(StreamWish::Off),
    ));
    v.push(valid_roundtrip(
        "valid/up/audio_on",
        K::MESSAGE_KIND_UP,
        &Up::Audio(StreamWish::On),
    ));
    v.push(valid_roundtrip(
        "valid/up/mic_off",
        K::MESSAGE_KIND_UP,
        &Up::Mic(StreamWish::Off),
    ));
    v.push(valid_roundtrip(
        "valid/up/mic_on",
        K::MESSAGE_KIND_UP,
        &Up::Mic(StreamWish::On),
    ));
    v.push(valid_roundtrip(
        "valid/up/mic_packet",
        K::MESSAGE_KIND_UP,
        &Up::MicPacket(
            AudioPacket::new(
                123_456,
                AudioSamples::Ms20,
                AudioChannels::Mono,
                vec![0xB8, 0x01],
            )
            .unwrap(),
        ),
    ));
    let tablet_hover_pose = TabletPose::Hover(
        HoverPose::new(
            Point::new(64_000, 32_000).unwrap(),
            HoverPose::MAX_DISTANCE,
            HoverPose::MIN_TILT_256,
            HoverPose::MAX_TILT_256,
            0,
            0,
        )
        .unwrap(),
    );
    let tablet_contact_pose = TabletPose::Contact(
        ContactPose::new(
            Point::new(64_256, 32_512).unwrap(),
            ContactPose::MAX_PRESSURE,
            1536,
            -2048,
            ContactPose::MAX_ROTATION_256,
            4_167,
        )
        .unwrap(),
    );
    v.push(valid_roundtrip(
        "valid/up/tablet_proximity_in_pen_hover",
        K::MESSAGE_KIND_UP,
        &Up::Tablet(TabletFrame::ProximityIn(TabletProximityIn {
            tool: TabletTool::Pen,
            pose: tablet_hover_pose,
        })),
    ));
    v.push(valid_roundtrip(
        "valid/up/tablet_proximity_in_eraser_contact",
        K::MESSAGE_KIND_UP,
        &Up::Tablet(TabletFrame::ProximityIn(TabletProximityIn {
            tool: TabletTool::Eraser,
            pose: tablet_contact_pose,
        })),
    ));
    v.push(valid_roundtrip(
        "valid/up/tablet_update_poses_hover_to_contact",
        K::MESSAGE_KIND_UP,
        &Up::Tablet(TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(vec![tablet_hover_pose, tablet_contact_pose], vec![]).unwrap(),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/tablet_update_poses_with_button",
        K::MESSAGE_KIND_UP,
        &Up::Tablet(TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(
                vec![tablet_contact_pose],
                vec![TabletButtonChange {
                    button: TabletButton::Stylus,
                    state: ButtonState::Pressed,
                }],
            )
            .unwrap(),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/tablet_update_buttons_all_3",
        K::MESSAGE_KIND_UP,
        &Up::Tablet(TabletFrame::Update(TabletUpdate::Buttons(
            TabletButtons::new(vec![
                TabletButtonChange {
                    button: TabletButton::Stylus,
                    state: ButtonState::Pressed,
                },
                TabletButtonChange {
                    button: TabletButton::Stylus2,
                    state: ButtonState::Released,
                },
                TabletButtonChange {
                    button: TabletButton::Stylus3,
                    state: ButtonState::Pressed,
                },
            ])
            .unwrap(),
        ))),
    ));
    v.push(valid_roundtrip(
        "valid/up/tablet_proximity_out",
        K::MESSAGE_KIND_UP,
        &Up::Tablet(TabletFrame::ProximityOut),
    ));
    v.push(valid_roundtrip(
        "valid/up/tablet_gesture_double_tap",
        K::MESSAGE_KIND_UP,
        &Up::Tablet(TabletFrame::Gesture(TabletGesture::DoubleTap)),
    ));
    v.push(valid_roundtrip(
        "valid/up/up_deliver_text_submit",
        K::MESSAGE_KIND_UP,
        &Up::Deliver(Deliver::text("hello\nworld — 日本語 🎉", true).unwrap()),
    ));
    v.push(valid_roundtrip(
        "valid/up/up_deliver_text_submit_targeted",
        K::MESSAGE_KIND_UP,
        &Up::Deliver(
            Deliver::text("reply to origin", true)
                .unwrap()
                .with_target(NonZeroU64::new(7)),
        ),
    ));
    v.push(valid_roundtrip(
        "valid/up/up_deliver_png_no_submit",
        K::MESSAGE_KIND_UP,
        &Up::Deliver(
            Deliver::png(vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], false).unwrap(),
        ),
    ));

    // --- LaneOpening & Frame ---
    let lo_nothing = LaneOpening {
        capability: cap_a(),
        holds: Holds::Nothing,
    };
    let lo_through = LaneOpening {
        capability: cap_b(),
        holds: Holds::Through(77),
    };
    v.push(valid_roundtrip(
        "valid/lane_opening/nothing",
        K::MESSAGE_KIND_LANE_OPENING,
        &lo_nothing,
    ));
    v.push(valid_roundtrip(
        "valid/lane_opening/through",
        K::MESSAGE_KIND_LANE_OPENING,
        &lo_through,
    ));
    let frame_key = Frame::new(0, Coding::Key, 0, vec![0x12, 0x00, 0x0a, 0x01]).unwrap();
    let frame_delta = Frame::new(999, Coding::Delta, 4_200, vec![0x12, 0x00, 0x32]).unwrap();
    v.push(valid_roundtrip(
        "valid/frame/key",
        K::MESSAGE_KIND_FRAME,
        &frame_key,
    ));
    v.push(valid_roundtrip(
        "valid/frame/delta",
        K::MESSAGE_KIND_FRAME,
        &frame_delta,
    ));

    // --- FromPage (both arms) ---
    v.push(valid_roundtrip(
        "valid/from_page/up",
        K::MESSAGE_KIND_FROM_PAGE,
        &FromPage::Up(Up::Leave),
    ));
    v.push(valid_roundtrip(
        "valid/from_page/open_lane",
        K::MESSAGE_KIND_FROM_PAGE,
        &FromPage::OpenLane(lo_through),
    ));

    // --- ToPage (all 4 arms + all 5 RelayEnded arms) ---
    v.push(valid_roundtrip(
        "valid/to_page/down",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::Down(Down::LaneAttached),
    ));
    v.push(valid_roundtrip(
        "valid/to_page/frame",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::Frame(frame_key),
    ));
    v.push(valid_roundtrip(
        "valid/to_page/lane_ended",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::LaneEnded,
    ));
    v.push(valid_roundtrip(
        "valid/to_page/ended_no_door",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::Ended(RelayEnded::NoDoor),
    ));
    v.push(valid_roundtrip(
        "valid/to_page/ended_ssh",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::Ended(RelayEnded::Ssh(Failure::new("ssh exited 255").unwrap())),
    ));
    v.push(valid_roundtrip(
        "valid/to_page/ended_control_ended",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::Ended(RelayEnded::ControlEnded(Failure::new("eof").unwrap())),
    ));
    v.push(valid_roundtrip(
        "valid/to_page/ended_lane_refused",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::Ended(RelayEnded::LaneRefused(
            Failure::new("connection refused").unwrap(),
        )),
    ));
    v.push(valid_roundtrip(
        "valid/to_page/ended_malformed",
        K::MESSAGE_KIND_TO_PAGE,
        &ToPage::Ended(RelayEnded::Malformed(Failure::new("bad frame").unwrap())),
    ));

    v
}
