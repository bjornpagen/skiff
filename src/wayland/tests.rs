//! Platform-independent unit tests for the native Wayland backend (display fitting,
//! fractional scale conversion, head selection, SHM buffer/cursor packing, Y-invert flip,
//! damage clipping, `libei` coordinate scaling, ASCII fallback typing, and MIME filtering).

use super::capture::{
    clip_damage_rect, copy_contiguous_bgrx, cursor_from_shm_bgra, flip_bgrx_rows_in_place,
};
use super::clipboard::{
    build_selection, canonical_mime, filter_mime_offers, lookup_selection_bytes,
    wire_mimes_for_selection,
};
use super::input::{ascii_char_to_key, scale_point_for_ei};
use super::screen::{fit, scale_from_120, select_head_index, HeadSummary, DEFAULT_MAX_SHAPE};
use super::{pack_size, unpack_size};
use crate::keys::KeyUsage;
use crate::protocol::{Cursor, DisplayWish, MimeType, Point, RepresentationPayload};

#[test]
fn wayland_pack_size_and_display_wish_fitting() {
    assert_eq!(unpack_size(pack_size(2388, 1668)), (2388, 1668));

    let ipad = DisplayWish::new(2388, 1668, 240).unwrap();
    assert_eq!(fit(ipad, DEFAULT_MAX_SHAPE), (2384, 1668));
    assert!((scale_from_120(ipad.scale_120()) - 2.0).abs() < 1e-9);

    let fractional = DisplayWish::new(1920, 1080, 180).unwrap();
    assert_eq!(fit(fractional, DEFAULT_MAX_SHAPE), (1920, 1080));
    assert!((scale_from_120(fractional.scale_120()) - 1.5).abs() < 1e-9);

    let tiny = DisplayWish::new(1, 1, 30).unwrap();
    assert_eq!(fit(tiny, DEFAULT_MAX_SHAPE), (8, 2));
}

#[test]
fn wayland_head_selection_prefers_headless_virtual_then_enabled() {
    let heads = vec![
        HeadSummary {
            name: "DP-1".into(),
            enabled: true,
            finished: false,
        },
        HeadSummary {
            name: "HEADLESS-1".into(),
            enabled: true,
            finished: false,
        },
    ];
    assert_eq!(select_head_index(&heads), Some(1));

    let physical_only = vec![
        HeadSummary {
            name: "HDMI-A-1".into(),
            enabled: false,
            finished: false,
        },
        HeadSummary {
            name: "DP-2".into(),
            enabled: true,
            finished: false,
        },
    ];
    assert_eq!(select_head_index(&physical_only), Some(1));
}

#[test]
fn wayland_damage_clipping_y_invert_flip_stride_copy_and_cursor_packing() {
    assert_eq!(
        clip_damage_rect(-10, 5, 30, 20, 100, 100),
        Some((0, 5, 20, 25))
    );
    assert_eq!(clip_damage_rect(100, 0, 10, 10, 100, 100), None);
    assert_eq!(clip_damage_rect(0, 0, 0, 10, 100, 100), None);

    let mut rows = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    flip_bgrx_rows_in_place(&mut rows, 4, 3);
    assert_eq!(rows, vec![9, 10, 11, 12, 5, 6, 7, 8, 1, 2, 3, 4]);

    // Padded stride (12 bytes for 2-pixel 8-byte rows) strips padding cleanly.
    let padded = vec![
        1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0, // row 0
        9, 10, 11, 12, 13, 14, 15, 16, 0, 0, 0, 0, // row 1
    ];
    let tight = copy_contiguous_bgrx(&padded, 12, 2, 2);
    assert_eq!(
        tight,
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
    );

    // Cursor packing handles hidden (0x0) and valid BGRA8 with clamped hotspot.
    assert_eq!(
        cursor_from_shm_bgra(0, 0, 0, 0, 0, &[]),
        Some(Cursor::Hidden)
    );
    let cur = cursor_from_shm_bgra(2, 2, 12, 5, -3, &padded).unwrap();
    match cur {
        Cursor::Image(img) => {
            assert_eq!((img.width(), img.height()), (2, 2));
            assert_eq!((img.hot_x(), img.hot_y()), (1, 0));
            assert_eq!(img.bgra().len(), 16);
        }
        Cursor::Hidden => panic!("expected cursor image"),
    }
}

#[test]
fn wayland_ei_coordinate_scaling_and_ascii_key_chords() {
    // 2x Retina 2000x1000 physical -> 1000x500 logical region at offset (100, 50).
    let (x, y) = scale_point_for_ei(
        Point::new(1000 * 256, 500 * 256).unwrap(),
        100,
        50,
        1000,
        500,
        2000,
        1000,
    );
    assert!((x - 600.0).abs() < 1e-3);
    assert!((y - 300.0).abs() < 1e-3);

    assert_eq!(ascii_char_to_key('a'), Some((KeyUsage::KeyA, false)));
    assert_eq!(ascii_char_to_key('A'), Some((KeyUsage::KeyA, true)));
    assert_eq!(ascii_char_to_key('\n'), Some((KeyUsage::Enter, false)));
    assert_eq!(ascii_char_to_key('\t'), Some((KeyUsage::Tab, false)));
    assert_eq!(ascii_char_to_key('!'), Some((KeyUsage::Digit1, true)));
    assert_eq!(ascii_char_to_key('😀'), None);
}

#[test]
fn wayland_clipboard_mime_canonicalization_offer_filtering_and_lookup() {
    assert_eq!(
        canonical_mime("text/plain;charset=utf-8").unwrap().as_str(),
        "text/plain"
    );
    assert_eq!(
        canonical_mime("UTF8_STRING").unwrap().as_str(),
        "text/plain"
    );

    let offered = vec![
        "text/plain".into(),
        "text/plain;charset=utf-8".into(),
        "UTF8_STRING".into(),
        "image/bmp".into(),
        "image/tiff".into(),
        "image/png".into(),
        "text/html".into(),
    ];
    let filtered = filter_mime_offers(&offered);
    assert_eq!(filtered.len(), 3);
    assert_eq!(filtered[0].0, "text/plain;charset=utf-8");
    assert_eq!(filtered[0].1.as_str(), "text/plain");
    assert_eq!(filtered[1].1.as_str(), "image/png");
    assert_eq!(filtered[2].1.as_str(), "text/html");

    let sel = build_selection(vec![
        (
            MimeType::parse("text/plain").unwrap(),
            b"hello wayland".to_vec(),
        ),
        (
            MimeType::parse("image/png").unwrap(),
            vec![0x89, 0x50, 0x4E, 0x47],
        ),
    ])
    .unwrap();
    assert_eq!(
        sel.representations()[0].payload(),
        &RepresentationPayload::Text("hello wayland".into())
    );
    assert_eq!(
        wire_mimes_for_selection(&sel),
        vec![
            "text/plain;charset=utf-8",
            "text/plain",
            "UTF8_STRING",
            "image/png"
        ]
    );
    assert_eq!(
        lookup_selection_bytes(&sel, "UTF8_STRING"),
        Some(b"hello wayland".as_slice())
    );
    assert_eq!(
        lookup_selection_bytes(&sel, "text/plain;charset=utf-8"),
        Some(b"hello wayland".as_slice())
    );
    assert_eq!(
        lookup_selection_bytes(&sel, "image/png"),
        Some([0x89u8, 0x50, 0x4E, 0x47].as_slice())
    );
}
