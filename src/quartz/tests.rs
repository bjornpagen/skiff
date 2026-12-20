//! Unit tests for the macOS Quartz host backend (`src/quartz/`):
//! - Coordinate scaling & clamping (`DisplayGeometry`)
//! - Apple Pencil Pro telemetry conversions & capability bitmask
//! - USB HID Digitizer Pen Report Descriptor structure & packet encoding
//! - `CgEventTablet` proximity / coalesced-sample / hover-barrel state transitions
//! - Scale-aware `CGDisplayMode` selection (`DisplayWish` -> best mode)
//! - UTF-16 chunking (surrogate-pair safety), modifier/scroll mapping, clipboard MIME/UTI,
//!   dirty-rect clamping, and live Objective-C Block ABI round-trip.

use super::capture::clamp_dirty_rect;
use super::desktop::{
    build_pasteboard_selection, canonicalize_mime, is_concealed_types, mime_to_uti,
    uti_to_canonical_mime, CONCEALED_PASTEBOARD_TYPE,
};
use super::ffi::*;
use super::hid_tablet::{
    encode_hid_report, hid_report_descriptor, rotation_256_to_centideg, scale_fixed_to_hid_u16,
    tilt_256_to_centideg, HidPenState, HID_FLAG_BARREL_SWITCH, HID_FLAG_ERASER, HID_FLAG_INVERT,
    HID_FLAG_IN_RANGE, HID_FLAG_SECONDARY_BARREL_SWITCH, HID_FLAG_TIP_SWITCH, HID_REPORT_ID,
    HID_REPORT_LEN,
};
use super::input::{
    cg_scroll_move_phase, cg_scroll_stop_phase, modifier_spec, utf16_chunks, MAX_UTF16_CHUNK,
};
use super::screen::{choose_best_mode, max_shape_for_modes, DisplayModeInfo};
use super::tablet::{
    combine_button_mask, normalize_pressure, normalize_rotation, normalize_tilt,
    pose_to_quartz_point, tablet_button_bit, tool_pointer_types, CgEventTablet, PlannedTabletEvent,
    TabletState, TABLET_BTN_STYLUS, TABLET_BTN_STYLUS2, TABLET_BTN_STYLUS3, TABLET_BTN_TIP,
};
use super::{even_size, DisplayGeometry};
use crate::keys::KeyUsage;
use crate::protocol::{
    ButtonState, ContactPose, DisplayWish, HoverPose, MimeType, Point, ScrollMovePhase, ScrollStop,
    TabletButton, TabletButtonChange, TabletButtons, TabletFrame, TabletGesture, TabletPose,
    TabletPoses, TabletProximityIn, TabletTool, TabletUpdate,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn retina_geom() -> DisplayGeometry {
    DisplayGeometry {
        display: 1,
        bounds: CGRect {
            origin: CGPoint { x: 100.0, y: 50.0 },
            size: CGSize {
                width: 1440.0,
                height: 900.0,
            },
        },
        width: 2880,
        height: 1800,
    }
}

// ---------------------------------------------------------------------------
// Coordinate scaling & geometry

#[test]
fn geometry_scales_subpixel_fixed_coords_with_origin_and_clamps() {
    let g = retina_geom();
    assert!((g.scale_x() - 2.0).abs() < 1e-9);
    assert!((g.scale_y() - 2.0).abs() < 1e-9);
    assert!((g.backing_scale() - 2.0).abs() < 1e-9);

    // Top-left maps to display origin.
    let p0 = g.fixed_to_cg_point(0, 0);
    assert!((p0.x - 100.0).abs() < 1e-9);
    assert!((p0.y - 50.0).abs() < 1e-9);

    // Center picture pixel (1440, 900) on 2x display maps to origin + (720, 450).
    let mid = g.fixed_to_cg_point(1440 * 256, 900 * 256);
    assert!((mid.x - 820.0).abs() < 1e-9);
    assert!((mid.y - 500.0).abs() < 1e-9);

    // Sub-pixel precision: 1.5 picture pixels on 2x display = 0.75 pt.
    let sub = g.fixed_to_cg_point(256 + 128, 512 + 64);
    assert!((sub.x - 100.75).abs() < 1e-9);
    assert!((sub.y - 51.125).abs() < 1e-9);

    // Out-of-bounds coordinates from an in-flight resize clamp strictly inside display bounds.
    let clamped = g.fixed_to_cg_point(16_777_216, 16_777_216);
    assert!(clamped.x >= 100.0 && clamped.x < 1540.0);
    assert!(clamped.y >= 50.0 && clamped.y < 950.0);
}

#[test]
fn even_size_aligns_to_420() {
    assert_eq!(even_size(3024, 1964), (3024, 1964));
    assert_eq!(even_size(1921, 1081), (1920, 1080));
    assert_eq!(even_size(0, 1), (2, 2));
}

// ---------------------------------------------------------------------------
// Tablet telemetry conversions & capability constants

#[test]
fn tablet_conversions_match_appkit_and_iollevent_specs() {
    assert_eq!(SKIFF_TABLET_CAPABILITY_MASK, 0x27C7);
    assert_eq!(tool_pointer_types(TabletTool::Pen).0, NX_TABLET_POINTER_PEN);
    assert_eq!(
        tool_pointer_types(TabletTool::Eraser).0,
        NX_TABLET_POINTER_ERASER
    );

    // Pressure: 0..=65535 -> 0.0..=1.0
    assert_eq!(normalize_pressure(0), 0.0);
    assert!((normalize_pressure(65_535) - 1.0).abs() < 1e-12);
    assert!((normalize_pressure(32_768) - (32_768.0 / 65_535.0)).abs() < 1e-12);

    // Tilt: ±60° physical maps to ±1.0, ±90° clamps to ±1.0
    assert_eq!(normalize_tilt(0), 0.0);
    assert!((normalize_tilt(60 * 256) - 1.0).abs() < 1e-12);
    assert!((normalize_tilt(-60 * 256) + 1.0).abs() < 1e-12);
    assert!((normalize_tilt(30 * 256) - 0.5).abs() < 1e-12);
    assert_eq!(normalize_tilt(90 * 256), 1.0);
    assert_eq!(normalize_tilt(-90 * 256), -1.0);

    // Rotation: 1/256 deg -> [0.0, 360.0)
    assert_eq!(normalize_rotation(0), 0.0);
    assert!((normalize_rotation(90 * 256) - 90.0).abs() < 1e-12);
    assert!((normalize_rotation(270 * 256) - 270.0).abs() < 1e-12);
    assert!(normalize_rotation(92_159) < 360.0);

    // Button bitmask
    assert_eq!(tablet_button_bit(TabletButton::Stylus), TABLET_BTN_STYLUS);
    assert_eq!(tablet_button_bit(TabletButton::Stylus2), TABLET_BTN_STYLUS2);
    assert_eq!(tablet_button_bit(TabletButton::Stylus3), TABLET_BTN_STYLUS3);
    assert_eq!(
        combine_button_mask(true, TABLET_BTN_STYLUS | TABLET_BTN_STYLUS3),
        TABLET_BTN_TIP | TABLET_BTN_STYLUS | TABLET_BTN_STYLUS3
    );
    assert_eq!(
        combine_button_mask(false, TABLET_BTN_STYLUS2),
        TABLET_BTN_STYLUS2
    );

    // Hover forces pressure to 0.0 in QuartzTabletPoint while keeping Z, tilt, rotation.
    let hover_pose = TabletPose::Hover(
        HoverPose::new(
            Point::new(2560, 5120).unwrap(),
            12_345,
            30 * 256,
            -15 * 256,
            180 * 256,
            0,
        )
        .unwrap(),
    );
    let hover = pose_to_quartz_point(&hover_pose, 0, retina_geom());
    assert_eq!(hover.pressure, 0.0);
    assert_eq!(hover.abs_z, 12_345);
    assert_eq!(hover.abs_x, 2560);
    assert_eq!(hover.abs_y, 5120);
    assert!((hover.tilt_x - 0.5).abs() < 1e-9);
    assert!((hover.tilt_y + 0.25).abs() < 1e-9);
    assert!((hover.rotation - 180.0).abs() < 1e-9);

    let contact_pose = TabletPose::Contact(
        ContactPose::new(
            Point::new(2560, 5120).unwrap(),
            40_000,
            30 * 256,
            -15 * 256,
            180 * 256,
            0,
        )
        .unwrap(),
    );
    let contact = pose_to_quartz_point(&contact_pose, TABLET_BTN_STYLUS, retina_geom());
    assert!((contact.pressure - (40_000.0 / 65_535.0)).abs() < 1e-9);
    assert_eq!(contact.abs_z, 0);
    assert_eq!(
        contact.buttons,
        i64::from(TABLET_BTN_TIP | TABLET_BTN_STYLUS)
    );
}

// ---------------------------------------------------------------------------
// USB HID Digitizer Pen Report Descriptor & Packet Encoding

/// Minimal USB HID 1.11 short-item parser verifying descriptor syntax, balanced collections,
/// signed Logical Maximum correctness, and exact input report bit length.
#[test]
fn hid_report_descriptor_is_spec_valid_and_matches_report_len() {
    let desc = hid_report_descriptor();
    assert!(desc.len() > 20);
    // Begins with Usage Page (Digitizers = 0x0D), Usage (Pen = 0x02), Collection (Application = 0x01)
    assert_eq!(&desc[0..6], &[0x05, 0x0D, 0x09, 0x02, 0xA1, 0x01]);
    // Ends with two End Collection tags (Physical + Application)
    assert_eq!(&desc[desc.len() - 2..], &[0xC0, 0xC0]);

    let mut i = 0usize;
    let mut depth = 0i32;
    let mut report_id: Option<u8> = None;
    let mut report_size: u32 = 0;
    let mut report_count: u32 = 0;
    let mut total_input_bits: u32 = 0;
    let mut logical_min: i32 = 0;
    let mut logical_max: i32 = 0;
    let mut saw_positive_65535 = false;
    let mut saw_positive_35999 = false;
    let mut saw_tilt_range = false;

    while i < desc.len() {
        let prefix = desc[i];
        i += 1;
        assert_ne!(prefix, 0xFE, "long items not expected");
        let size_code = prefix & 0x03;
        let data_len = match size_code {
            0 => 0,
            1 => 1,
            2 => 2,
            3 => 4,
            _ => unreachable!(),
        };
        assert!(i + data_len <= desc.len(), "truncated HID item at {i}");
        let data = &desc[i..i + data_len];
        i += data_len;

        let item_type = (prefix >> 2) & 0x03; // 0=Main, 1=Global, 2=Local
        let tag = (prefix >> 4) & 0x0F;

        let signed_val = match data_len {
            0 => 0i32,
            1 => i32::from(data[0] as i8),
            2 => i32::from(i16::from_le_bytes([data[0], data[1]])),
            4 => i32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            _ => unreachable!(),
        };
        let unsigned_val = match data_len {
            0 => 0u32,
            1 => u32::from(data[0]),
            2 => u32::from(u16::from_le_bytes([data[0], data[1]])),
            4 => u32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            _ => unreachable!(),
        };

        match (item_type, tag) {
            (0, 0x0A) => depth += 1, // Collection
            (0, 0x0C) => depth -= 1, // End Collection
            (0, 0x08) => {
                // Input item
                total_input_bits += report_size * report_count;
                assert!(
                    logical_max >= logical_min,
                    "signed Logical Maximum ({logical_max}) must be >= Logical Minimum ({logical_min})"
                );
            }
            (1, 0x01) => logical_min = signed_val,
            (1, 0x02) => {
                logical_max = signed_val;
                if logical_max == 65_535 {
                    saw_positive_65535 = true;
                }
                if logical_max == 35_999 {
                    saw_positive_35999 = true;
                }
                if logical_min == -9000 && logical_max == 9000 {
                    saw_tilt_range = true;
                }
            }
            (1, 0x07) => report_size = unsigned_val,
            (1, 0x08) => report_id = Some(unsigned_val as u8),
            (1, 0x09) => report_count = unsigned_val,
            _ => {}
        }
    }

    assert_eq!(depth, 0, "unbalanced HID collections");
    assert_eq!(report_id, Some(HID_REPORT_ID));
    assert_eq!(total_input_bits % 8, 0, "HID report must be byte-aligned");
    assert_eq!(
        1 + (total_input_bits as usize / 8),
        HID_REPORT_LEN,
        "descriptor payload + Report ID must match HID_REPORT_LEN"
    );
    assert!(saw_positive_65535, "65535 must encode as signed +65535");
    assert!(saw_positive_35999, "35999 must encode as signed +35999");
    assert!(saw_tilt_range, "tilt range -9000..=9000 must be present");
}

#[test]
fn hid_report_encoding_covers_pen_eraser_tilt_twist_and_out_of_range() {
    assert_eq!(scale_fixed_to_hid_u16(0, 2880), 0);
    assert_eq!(scale_fixed_to_hid_u16(2880 * 256, 2880), 65_535);
    assert_eq!(scale_fixed_to_hid_u16(1440 * 256, 2880), 32_768);
    assert_eq!(tilt_256_to_centideg(23_040), 9000);
    assert_eq!(tilt_256_to_centideg(-23_040), -9000);
    assert_eq!(tilt_256_to_centideg(45 * 256), 4500);
    assert_eq!(rotation_256_to_centideg(0), 0);
    assert_eq!(rotation_256_to_centideg(270 * 256), 27_000);
    assert_eq!(rotation_256_to_centideg(92_159), 35_999);

    // Active Pen contact with squeeze + secondary barrel + tilt + twist.
    let pen = HidPenState {
        in_range: true,
        tool: Some(TabletTool::Pen),
        tip_down: true,
        barrel_primary: true,
        barrel_secondary: true,
        x_fixed: 1440 * 256,
        y_fixed: 900 * 256,
        display_width: 2880,
        display_height: 1800,
        pressure: 50_000,
        tilt_x_256: 45 * 256,
        tilt_y_256: -30 * 256,
        rotation_256: 270 * 256,
    };
    let rep = encode_hid_report(&pen);
    assert_eq!(rep[0], HID_REPORT_ID);
    assert_eq!(
        rep[1],
        HID_FLAG_IN_RANGE
            | HID_FLAG_TIP_SWITCH
            | HID_FLAG_BARREL_SWITCH
            | HID_FLAG_SECONDARY_BARREL_SWITCH
    );
    assert_eq!(u16::from_le_bytes([rep[2], rep[3]]), 32_768);
    assert_eq!(u16::from_le_bytes([rep[4], rep[5]]), 32_768);
    assert_eq!(u16::from_le_bytes([rep[6], rep[7]]), 50_000);
    assert_eq!(i16::from_le_bytes([rep[8], rep[9]]), 4500);
    assert_eq!(i16::from_le_bytes([rep[10], rep[11]]), -3000);
    assert_eq!(u16::from_le_bytes([rep[12], rep[13]]), 27_000);

    // Eraser contact asserts Invert + Eraser + InRange (NOT TipSwitch).
    let eraser = HidPenState {
        tool: Some(TabletTool::Eraser),
        barrel_primary: false,
        barrel_secondary: false,
        ..pen
    };
    let rep_e = encode_hid_report(&eraser);
    assert_eq!(
        rep_e[1],
        HID_FLAG_IN_RANGE | HID_FLAG_INVERT | HID_FLAG_ERASER
    );
    assert_eq!(rep_e[1] & HID_FLAG_TIP_SWITCH, 0);

    // Out of range clears all switches, pressure, tilt, and twist.
    let out = HidPenState {
        in_range: false,
        ..pen
    };
    let rep_out = encode_hid_report(&out);
    assert_eq!(rep_out[1], 0);
    assert_eq!(u16::from_le_bytes([rep_out[6], rep_out[7]]), 0);
    assert_eq!(i16::from_le_bytes([rep_out[8], rep_out[9]]), 0);
    assert_eq!(u16::from_le_bytes([rep_out[12], rep_out[13]]), 0);
}

// ---------------------------------------------------------------------------
// CgEventTablet state machine transitions

#[test]
fn cgevent_tablet_lifecycle_coalesced_poses_hover_barrel_gesture_and_release() {
    let geom = retina_geom();
    let mut tab = CgEventTablet::new(std::ptr::null_mut());
    assert_eq!(tab.state(), TabletState::OutOfProximity);

    // 0. DoubleTap out of proximity sends synthetic ProximityIn + TabletPointer pulse + ProximityOut
    //    without clicking at (0, 0), and leaves state OutOfProximity.
    let evs = tab.plan_frame(&TabletFrame::Gesture(TabletGesture::DoubleTap), geom);
    assert_eq!(evs.len(), 4);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::Proximity {
            enter: true,
            tool: TabletTool::Pen,
            ..
        }
    ));
    assert!(matches!(
        evs[1],
        PlannedTabletEvent::TabletPointer { point } if point.buttons == i64::from(TABLET_BTN_STYLUS2)
    ));
    assert!(matches!(
        evs[2],
        PlannedTabletEvent::TabletPointer { point } if point.buttons == 0
    ));
    assert!(matches!(
        evs[3],
        PlannedTabletEvent::Proximity {
            enter: false,
            tool: TabletTool::Pen,
            ..
        }
    ));
    assert_eq!(tab.state(), TabletState::OutOfProximity);

    // 1. ProximityIn (Pen hovering)
    let p_in = TabletPose::Hover(
        HoverPose::new(
            Point::new(200 * 256, 400 * 256).unwrap(),
            5000,
            15 * 256,
            0,
            45 * 256,
            0,
        )
        .unwrap(),
    );
    let evs = tab.plan_frame(
        &TabletFrame::ProximityIn(TabletProximityIn {
            tool: TabletTool::Pen,
            pose: p_in,
        }),
        geom,
    );
    assert_eq!(evs.len(), 2);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::Proximity {
            enter: true,
            tool: TabletTool::Pen,
            ..
        }
    ));
    assert!(matches!(
        evs[1],
        PlannedTabletEvent::MousePoint { event_type, .. } if event_type == kCGEventMouseMoved
    ));

    // 1b. DoubleTap while hovering triggers a clean secondary-barrel click pulse.
    let evs = tab.plan_frame(&TabletFrame::Gesture(TabletGesture::DoubleTap), geom);
    assert_eq!(evs.len(), 2);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::MousePoint {
            event_type,
            mouse_button,
            point,
            ..
        } if event_type == kCGEventOtherMouseDown
            && mouse_button == kCGMouseButtonCenter
            && point.buttons == i64::from(TABLET_BTN_STYLUS2)
    ));
    assert!(matches!(
        evs[1],
        PlannedTabletEvent::MousePoint {
            event_type,
            mouse_button,
            point,
            ..
        } if event_type == kCGEventOtherMouseUp
            && mouse_button == kCGMouseButtonCenter
            && point.buttons == 0
    ));

    // 2. Hover Squeeze (Stylus) via TabletUpdate::Buttons triggers right-click down + up cleanly.
    let squeeze_dn = TabletUpdate::Buttons(
        TabletButtons::new(vec![TabletButtonChange {
            button: TabletButton::Stylus,
            state: ButtonState::Pressed,
        }])
        .unwrap(),
    );
    let evs = tab.plan_frame(&TabletFrame::Update(squeeze_dn), geom);
    assert!(evs.iter().any(|e| matches!(
        e,
        PlannedTabletEvent::MousePoint {
            event_type,
            mouse_button,
            ..
        } if *event_type == kCGEventRightMouseDown && *mouse_button == kCGMouseButtonRight
    )));

    let squeeze_up = TabletUpdate::Buttons(
        TabletButtons::new(vec![TabletButtonChange {
            button: TabletButton::Stylus,
            state: ButtonState::Released,
        }])
        .unwrap(),
    );
    let evs = tab.plan_frame(&TabletFrame::Update(squeeze_up), geom);
    assert!(evs.iter().any(|e| matches!(
        e,
        PlannedTabletEvent::MousePoint {
            event_type,
            mouse_button,
            ..
        } if *event_type == kCGEventRightMouseUp && *mouse_button == kCGMouseButtonRight
    )));

    // 3. Coalesced hover pose (tilt changed) + contact pose transitions Hover -> Contact cleanly.
    let s0 = TabletPose::Hover(
        HoverPose::new(
            Point::new(210 * 256, 410 * 256).unwrap(),
            2000,
            30 * 256,
            10 * 256,
            90 * 256,
            0,
        )
        .unwrap(),
    );
    let s1 = TabletPose::Contact(
        ContactPose::new(
            Point::new(220 * 256, 420 * 256).unwrap(),
            32_768,
            30 * 256,
            10 * 256,
            90 * 256,
            4167,
        )
        .unwrap(),
    );
    let down = TabletUpdate::Poses(TabletPoses::new(vec![s0, s1], vec![]).unwrap());
    let evs = tab.plan_frame(&TabletFrame::Update(down), geom);
    // Intermediate hover moved + standalone TabletPointer (because tilt/distance/roll changed) + LeftMouseDown.
    assert_eq!(evs.len(), 3);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::MousePoint { event_type, .. } if event_type == kCGEventMouseMoved
    ));
    assert!(matches!(evs[1], PlannedTabletEvent::TabletPointer { .. }));
    match evs[2] {
        PlannedTabletEvent::MousePoint {
            event_type,
            point,
            click_state,
            ..
        } => {
            assert_eq!(event_type, kCGEventLeftMouseDown);
            assert_eq!(click_state, 1);
            assert!((point.pressure - (32_768.0 / 65_535.0)).abs() < 1e-6);
            assert_eq!(point.buttons, i64::from(TABLET_BTN_TIP));
        }
        other @ (PlannedTabletEvent::Proximity { .. }
        | PlannedTabletEvent::TabletPointer { .. }) => {
            panic!("expected LeftMouseDown, got {other:?}")
        }
    }

    // 3b. DoubleTap during contact emits pure TabletPointer pulse (never disrupts active drag).
    let evs = tab.plan_frame(&TabletFrame::Gesture(TabletGesture::DoubleTap), geom);
    assert_eq!(evs.len(), 2);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::TabletPointer { point }
            if point.buttons == i64::from(TABLET_BTN_TIP | TABLET_BTN_STYLUS2)
    ));
    assert!(matches!(
        evs[1],
        PlannedTabletEvent::TabletPointer { point } if point.buttons == i64::from(TABLET_BTN_TIP)
    ));

    // 4. Coalesced 2-pose drag preserves BOTH poses as LeftMouseDragged.
    let d0 = TabletPose::Contact(
        ContactPose::new(
            Point::new(230 * 256, 430 * 256).unwrap(),
            45_000,
            30 * 256,
            15 * 256,
            100 * 256,
            0,
        )
        .unwrap(),
    );
    let d1 = TabletPose::Contact(
        ContactPose::new(
            Point::new(240 * 256, 440 * 256).unwrap(),
            65_535,
            30 * 256,
            20 * 256,
            110 * 256,
            4167,
        )
        .unwrap(),
    );
    let drag = TabletUpdate::Poses(TabletPoses::new(vec![d0, d1], vec![]).unwrap());
    let evs = tab.plan_frame(&TabletFrame::Update(drag), geom);
    assert_eq!(evs.len(), 2);
    assert!(evs.iter().all(|e| matches!(
        e,
        PlannedTabletEvent::MousePoint { event_type, .. } if *event_type == kCGEventLeftMouseDragged
    )));

    // 4b. Mid-batch Contact -> Hover -> Contact transitions emit LeftMouseUp then LeftMouseDown.
    let lift_recontact = TabletUpdate::Poses(TabletPoses::new(vec![s0, s1], vec![]).unwrap());
    let evs = tab.plan_frame(&TabletFrame::Update(lift_recontact), geom);
    assert_eq!(evs.len(), 2);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::MousePoint { event_type, .. } if event_type == kCGEventLeftMouseUp
    ));
    assert!(matches!(
        evs[1],
        PlannedTabletEvent::MousePoint { event_type, .. } if event_type == kCGEventLeftMouseDown
    ));

    // 5. ProximityOut while tip is STILL down emits LeftMouseUp THEN Proximity(enter=false).
    let evs = tab.plan_frame(&TabletFrame::ProximityOut, geom);
    assert_eq!(evs.len(), 2);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::MousePoint { event_type, .. } if event_type == kCGEventLeftMouseUp
    ));
    assert!(matches!(
        evs[1],
        PlannedTabletEvent::Proximity {
            enter: false,
            tool: TabletTool::Pen,
            ..
        }
    ));
    assert_eq!(tab.state(), TabletState::OutOfProximity);

    // 6. Duplicate ProximityOut is a no-op.
    assert!(tab.plan_frame(&TabletFrame::ProximityOut, geom).is_empty());

    // 7. Hover Stylus2 triggers middle click, and tool switch Pen -> Eraser (entering directly in
    //    Contact) cleanly releases tip + middle button + old tool before entering Eraser with LeftMouseDown.
    let _ = tab.plan_frame(
        &TabletFrame::ProximityIn(TabletProximityIn {
            tool: TabletTool::Pen,
            pose: p_in,
        }),
        geom,
    );
    let s2_dn = TabletUpdate::Buttons(
        TabletButtons::new(vec![TabletButtonChange {
            button: TabletButton::Stylus2,
            state: ButtonState::Pressed,
        }])
        .unwrap(),
    );
    let evs = tab.plan_frame(&TabletFrame::Update(s2_dn), geom);
    assert!(evs.iter().any(|e| matches!(
        e,
        PlannedTabletEvent::MousePoint {
            event_type,
            mouse_button,
            ..
        } if *event_type == kCGEventOtherMouseDown && *mouse_button == kCGMouseButtonCenter
    )));

    let tip_dn = TabletUpdate::Poses(TabletPoses::new(vec![s1], vec![]).unwrap());
    let _ = tab.plan_frame(&TabletFrame::Update(tip_dn), geom);

    // Switch tool directly to Eraser in Contact without explicit ProximityOut.
    let evs = tab.plan_frame(
        &TabletFrame::ProximityIn(TabletProximityIn {
            tool: TabletTool::Eraser,
            pose: s1,
        }),
        geom,
    );
    assert_eq!(evs.len(), 5);
    assert!(matches!(
        evs[0],
        PlannedTabletEvent::MousePoint { event_type, .. } if event_type == kCGEventLeftMouseUp
    ));
    assert!(matches!(
        evs[1],
        PlannedTabletEvent::MousePoint {
            event_type,
            mouse_button,
            ..
        } if event_type == kCGEventOtherMouseUp && mouse_button == kCGMouseButtonCenter
    ));
    assert!(matches!(
        evs[2],
        PlannedTabletEvent::Proximity {
            enter: false,
            tool: TabletTool::Pen,
            ..
        }
    ));
    assert!(matches!(
        evs[3],
        PlannedTabletEvent::Proximity {
            enter: true,
            tool: TabletTool::Eraser,
            ..
        }
    ));
    assert!(matches!(
        evs[4],
        PlannedTabletEvent::MousePoint { event_type, .. } if event_type == kCGEventLeftMouseDown
    ));
}

// ---------------------------------------------------------------------------
// Scale-aware CGDisplayMode selection

fn sample_modes() -> Vec<DisplayModeInfo> {
    vec![
        DisplayModeInfo {
            io_mode_id: 1,
            width_pt: 1512,
            height_pt: 982,
            pixel_width: 3024,
            pixel_height: 1964,
            refresh_hz: 120.0,
            usable: true,
        },
        DisplayModeInfo {
            io_mode_id: 2,
            width_pt: 1280,
            height_pt: 800,
            pixel_width: 2560,
            pixel_height: 1600,
            refresh_hz: 60.0,
            usable: true,
        },
        DisplayModeInfo {
            io_mode_id: 3,
            width_pt: 1280,
            height_pt: 800,
            pixel_width: 2560,
            pixel_height: 1600,
            refresh_hz: 120.0,
            usable: true,
        },
        DisplayModeInfo {
            io_mode_id: 4,
            width_pt: 2560,
            height_pt: 1600,
            pixel_width: 2560,
            pixel_height: 1600,
            refresh_hz: 120.0,
            usable: true,
        },
        DisplayModeInfo {
            io_mode_id: 5,
            width_pt: 1920,
            height_pt: 1080,
            pixel_width: 1920,
            pixel_height: 1080,
            refresh_hz: 60.0,
            usable: false, // unusable mode must be skipped
        },
    ]
}

#[test]
fn choose_best_mode_prefers_hidpi_for_retina_wish_and_1x_for_non_retina_wish() {
    let modes = sample_modes();

    // 2x Retina wish (2560x1600 @ 240/120) -> chooses 1280x800 HiDPI @ 120 Hz (id 3, beating 60 Hz id 2 and 1x id 4).
    let retina_wish = DisplayWish::new(2560, 1600, 240).unwrap();
    let idx = choose_best_mode(&modes, retina_wish, 120.0).unwrap();
    assert_eq!(modes[idx].io_mode_id, 3);

    // 1x non-Retina wish (2560x1600 @ 120/120) -> chooses 2560x1600 1x (id 4).
    let std_wish = DisplayWish::new(2560, 1600, 120).unwrap();
    let idx = choose_best_mode(&modes, std_wish, 120.0).unwrap();
    assert_eq!(modes[idx].io_mode_id, 4);

    // iPad Pro 13" 2x wish (2752x2064 @ 240/120 => 1376x1032 pt) -> chooses HiDPI mode (id 1: 1512x982 pt), not 1x id 4.
    let ipad_wish = DisplayWish::new(2752, 2064, 240).unwrap();
    let idx = choose_best_mode(&modes, ipad_wish, 120.0).unwrap();
    assert!(modes[idx].is_hidpi());
    assert_eq!(modes[idx].io_mode_id, 1);

    // max_shape_for_modes computes largest even AV1-safe envelope across usable modes.
    assert_eq!(max_shape_for_modes(&modes, (1920, 1080)), (3024, 1964));
}

// ---------------------------------------------------------------------------
// Input, Clipboard, Capture, and Objective-C Block ABI helpers

#[test]
fn utf16_chunks_respect_20_unit_cap_and_preserve_surrogate_pairs() {
    assert!(utf16_chunks("").is_empty());

    let ascii_45 = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHI";
    let chunks = utf16_chunks(ascii_45);
    assert_eq!(
        chunks.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![20, 20, 5]
    );
    let roundtrip: String = chunks
        .iter()
        .flat_map(|c| char::decode_utf16(c.iter().copied()))
        .map(Result::unwrap)
        .collect();
    assert_eq!(roundtrip, ascii_45);

    // 19 ASCII chars + 1 emoji (2 UTF-16 units) MUST split BEFORE the emoji: [19, 2], never [20, 1]!
    let boundary = format!("{}🎨", "a".repeat(19));
    let chunks = utf16_chunks(&boundary);
    assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), vec![19, 2]);
    for c in &chunks {
        assert!(c.len() <= MAX_UTF16_CHUNK);
        let decoded = String::from_utf16(c).expect("every chunk must be valid UTF-16");
        assert!(!decoded.is_empty());
    }

    // 11 emoji = 22 UTF-16 code units -> [20, 2]
    let emojis = "🎨".repeat(11);
    let chunks = utf16_chunks(&emojis);
    assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), vec![20, 2]);
    assert_eq!(
        chunks
            .iter()
            .map(|c| String::from_utf16(c).unwrap())
            .collect::<String>(),
        emojis
    );
}

#[test]
fn modifiers_and_scroll_phases_match_sdk_constants() {
    let mods = [
        KeyUsage::ShiftLeft,
        KeyUsage::ShiftRight,
        KeyUsage::ControlLeft,
        KeyUsage::ControlRight,
        KeyUsage::AltLeft,
        KeyUsage::AltRight,
        KeyUsage::MetaLeft,
        KeyUsage::MetaRight,
    ];
    let mut seen_masks = std::collections::HashSet::new();
    for m in mods {
        let (vk, mask) = modifier_spec(m).expect("modifier must map");
        assert_eq!(Some(vk), m.mac_virtual_key());
        assert!(seen_masks.insert(mask), "duplicate device mask for {m:?}");
    }
    assert!(modifier_spec(KeyUsage::KeyA).is_none());

    assert_eq!(cg_scroll_move_phase(ScrollMovePhase::Began), 1);
    assert_eq!(cg_scroll_move_phase(ScrollMovePhase::Changed), 2);
    assert_eq!(cg_scroll_stop_phase(ScrollStop::Ended), 4);
    assert_eq!(cg_scroll_stop_phase(ScrollStop::Cancelled), 8);
}

#[test]
fn clipboard_mime_uti_concealed_and_selection_rules() {
    assert!(is_concealed_types(&[
        "public.utf8-plain-text".into(),
        CONCEALED_PASTEBOARD_TYPE.into(),
    ]));
    assert!(!is_concealed_types(&["public.utf8-plain-text".into()]));

    let plain = uti_to_canonical_mime("public.utf8-plain-text").unwrap();
    assert_eq!(plain.as_str(), "text/plain");
    assert_eq!(mime_to_uti(&plain), Some("public.utf8-plain-text"));

    let png = uti_to_canonical_mime("public.png").unwrap();
    assert_eq!(png.as_str(), "image/png");
    assert_eq!(mime_to_uti(&png), Some("public.png"));

    assert_eq!(
        canonicalize_mime("TEXT/Plain; charset=utf-8")
            .unwrap()
            .as_str(),
        "text/plain"
    );

    // Drops uncompressed TIFF when PNG is present and orders text/plain first.
    let tiff = MimeType::parse("image/tiff").unwrap();
    let sel = build_pasteboard_selection(vec![
        (tiff, vec![1, 2, 3, 4]),
        (png.clone(), vec![0x89, b'P', b'N', b'G']),
        (plain.clone(), b"hello".to_vec()),
    ])
    .unwrap();
    let mimes: Vec<&str> = sel
        .representations()
        .iter()
        .map(|r| r.mime().as_str())
        .collect();
    assert_eq!(mimes, vec!["text/plain", "image/png"]);
}

#[test]
fn dirty_rect_clamping_handles_fractional_and_invalid_rects() {
    let r = CGRect {
        origin: CGPoint { x: -5.2, y: 10.7 },
        size: CGSize {
            width: 50.4,
            height: 20.5,
        },
    };
    assert_eq!(clamp_dirty_rect(r, 100, 100), Some((0, 10, 46, 32)));
    assert_eq!(
        clamp_dirty_rect(
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 0.0,
                    height: 10.0
                }
            },
            100,
            100
        ),
        None
    );
    assert_eq!(
        clamp_dirty_rect(
            CGRect {
                origin: CGPoint {
                    x: f64::NAN,
                    y: 0.0
                },
                size: CGSize {
                    width: 10.0,
                    height: 10.0
                }
            },
            100,
            100
        ),
        None
    );
}

#[test]
fn objc_block_abi_copies_invokes_and_disposes_cleanly() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_in = hits.clone();
    // SAFETY: tests `_Block_copy` + invocation + `_Block_release` using our Clang Block ABI helper.
    unsafe {
        let heap_block = with_block_1(
            move |arg: Id| {
                hits_in.fetch_add(arg as usize, Ordering::SeqCst);
            },
            |stack_blk| _Block_copy(stack_blk),
        );
        assert!(!heap_block.is_null());
        // Invoke copied heap block after `with_block_1` stack frame has already returned!
        #[repr(C)]
        struct BlockPrefix {
            isa: *const std::ffi::c_void,
            flags: i32,
            reserved: i32,
            invoke: unsafe extern "C" fn(*mut std::ffi::c_void, Id),
        }
        let invoke = (*(heap_block as *const BlockPrefix)).invoke;
        invoke(heap_block, 42usize as Id);
        // Second invocation must be a no-op (FnOnce consumed once).
        invoke(heap_block, 99usize as Id);
        _Block_release(heap_block);
    }
    assert_eq!(hits.load(Ordering::SeqCst), 42);
}

#[test]
fn screen_capture_error_keeps_native_fields_after_pool_drain() {
    use super::ffi::*;
    use crate::backend::{BackendError, QuartzError, ScreenCaptureError};
    use std::error::Error;

    let cause = {
        let _pool = AutoreleasePool::new();
        let domain = cf_str("org.skiff.fixture").unwrap();
        // SAFETY: NSError's factory accepts NSString, NSInteger and nullable NSDictionary.
        // Only Rust-owned data leaves the autorelease pool.
        unsafe {
            type Create = unsafe extern "C" fn(Class, Sel, CFStringRef, isize, Id) -> Id;
            let send: Create = std::mem::transmute(objc_msgSend as *const ());
            let err = send(
                objc_getClass(c"NSError".as_ptr()),
                sel_registerName(c"errorWithDomain:code:userInfo:".as_ptr()),
                domain.as_ptr().cast(),
                -73,
                std::ptr::null_mut(),
            );
            screen_capture_error(err).unwrap()
        }
    };
    let expected = format!("SCStream startCapture failed: {cause}");
    let failure = BackendError::from(QuartzError::Start(Some(cause)));
    assert_eq!(failure.to_string(), expected);
    let native = failure
        .source()
        .unwrap()
        .source()
        .unwrap()
        .downcast_ref::<ScreenCaptureError>()
        .unwrap();
    assert_eq!(native.domain.as_deref(), Some("org.skiff.fixture"));
    assert_eq!(native.code, -73);
    assert!(!native.description.is_empty());
    let missing = QuartzError::AddOutput(None);
    assert!(missing.source().is_none());
    assert_eq!(
        missing.to_string(),
        "SCStream addStreamOutput failed: unknown error"
    );
}
