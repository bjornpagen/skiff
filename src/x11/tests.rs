//! Unit tests for X11 isolation, RandR display fitting, pointer/scroll math, key
//! planning, text commit/delete normalization, and MIME clipboard canonicalization.

use super::clipboard::{build_selection, canonical_mime, filter_targets};
use super::keys::{is_modifier, lock_masks, plan_key, x_keycode, KeyStroke};
use super::pointer::{point_to_x11, x11_button, ScrollAccumulator, PX_PER_NOTCH};
use super::screen::{fit, ModeSpec};
use super::text::{plan_text_commit, tap_strokes, unicode_to_keysym, TextStep};
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ContinuousScroll, DiscreteScroll, DisplayWish, Key, KeyState, Lock, MimeType, Point,
    RepresentationPayload, Scroll, ScrollPhase,
};
use std::path::{Path, PathBuf};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Stage 6 architectural boundary: ZERO `x11rb` references may exist anywhere under
/// `src/` outside `src/x11/`.
#[test]
fn no_x11rb_references_outside_src_x11() {
    let src_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let x11_root = src_root.join("x11");
    let mut files = Vec::new();
    collect_rs_files(&src_root, &mut files);
    assert!(!files.is_empty());

    let mut violations = Vec::new();
    for path in files {
        if path.starts_with(&x11_root) {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("read source file");
        if content.contains("x11rb") {
            violations.push(path);
        }
    }
    assert!(
        violations.is_empty(),
        "x11rb leaked outside src/x11/: {violations:?}"
    );
}

#[test]
fn screen_fit_clamps_and_aligns_any_display_wish_without_refusal() {
    // Real Apple Retina sizes never refused; clamped & aligned to %8 / %2.
    let ipad = DisplayWish::new(2388, 1668, 240).unwrap();
    assert_eq!(fit(ipad, (3840, 2160)), (2384, 1668));

    let mba = DisplayWish::new(2940, 1912, 240).unwrap();
    assert_eq!(fit(mba, (2560, 1600)), (2560, 1600));

    // Tiny wish floors cleanly to >= 8x2 (no 640x480 MIN floor!).
    let tiny = DisplayWish::new(100, 99, 120).unwrap();
    assert_eq!(fit(tiny, (1920, 1080)), (96, 98));

    let min_wish = DisplayWish::new(1, 1, 30).unwrap();
    assert_eq!(fit(min_wish, (1920, 1080)), (8, 2));
}

#[test]
fn mode_spec_computes_exact_120hz_dot_clock_and_rejects_stale_60hz_modes() {
    for (w, h) in [(2064, 2752), (3024, 1898), (3840, 3840)] {
        let mode_120 = ModeSpec::for_size(w, h, 120);
        assert_eq!(mode_120.htotal, w + 3);
        assert_eq!(mode_120.vtotal, h + 3);
        // Exact 120.00 Hz with zero remainder.
        assert_eq!(
            u64::from(mode_120.dot_clock),
            u64::from(mode_120.htotal) * u64::from(mode_120.vtotal) * 120
        );
        assert!(mode_120.matches_mode(w, h, mode_120.htotal, mode_120.vtotal, mode_120.dot_clock));
        // An existing 59.85 Hz mode of the exact same (w, h) does NOT match.
        assert!(!mode_120.matches_mode(w, h, w + 3, h + 3, w * h * 60));
        // A 60.00 Hz mode of the same (w, h) does NOT match.
        let mode_60 = ModeSpec::for_size(w, h, 60);
        assert!(!mode_120.matches_mode(w, h, mode_60.htotal, mode_60.vtotal, mode_60.dot_clock));
        assert_eq!(mode_120.name(120), format!("voxl-{w}x{h}@120"));
    }
}

#[test]
fn pointer_coordinates_buttons_and_scroll_accumulator() {
    assert_eq!(point_to_x11(Point::new(0, 0).unwrap(), 1920, 1080), (0, 0));
    assert_eq!(
        point_to_x11(
            Point::new(500 * 256 + 200, 300 * 256 + 10).unwrap(),
            1920,
            1080
        ),
        (500, 300)
    );
    // Clamps cleanly when resize raced in flight.
    assert_eq!(
        point_to_x11(Point::new(4000 * 256, 3000 * 256).unwrap(), 1920, 1080),
        (1919, 1079)
    );

    assert_eq!(x11_button(Button::Primary), 1);
    assert_eq!(x11_button(Button::Tertiary), 2);
    assert_eq!(x11_button(Button::Secondary), 3);
    assert_eq!(x11_button(Button::Back), 8);
    assert_eq!(x11_button(Button::Forward), 9);

    let mut acc = ScrollAccumulator::new();
    // Discrete scroll passes through in exact v120 units without touching remainders.
    assert_eq!(
        acc.step(Scroll::Discrete(DiscreteScroll::new(60, -120).unwrap())),
        Some((60, -120))
    );
    assert_eq!(acc.remainders(), (0, 0));

    // Continuous scroll accumulates exact fractional remainders across frames.
    // Moving exactly PX_PER_NOTCH pixels (= PX_PER_NOTCH * 256 fixed units) equals 120 v120!
    let half_notch = (PX_PER_NOTCH as i32) * 128;
    let first = acc.step(Scroll::Continuous(
        ContinuousScroll::new(0, half_notch, Some(ScrollPhase::Began)).unwrap(),
    ));
    let second = acc.step(Scroll::Continuous(
        ContinuousScroll::new(0, half_notch, Some(ScrollPhase::Changed)).unwrap(),
    ));
    assert_eq!(first.unwrap().1 + second.unwrap().1, 120);
    assert_eq!(acc.remainders(), (0, 0));

    // Remainder cleared on Ended / Cancelled.
    let _ = acc.step(Scroll::Continuous(
        ContinuousScroll::new(100, 100, Some(ScrollPhase::Changed)).unwrap(),
    ));
    assert_ne!(acc.remainders(), (0, 0));
    assert_eq!(
        acc.step(Scroll::Continuous(
            ContinuousScroll::new(0, 0, Some(ScrollPhase::Ended)).unwrap()
        )),
        None
    );
    assert_eq!(acc.remainders(), (0, 0));
}

#[test]
fn x11_key_planning_and_lock_masks() {
    assert_eq!(x_keycode(KeyUsage::KeyA), 30 + 8);
    assert_eq!(x_keycode(KeyUsage::F24), 194 + 8);
    assert!(is_modifier(KeyUsage::ShiftLeft));
    assert!(!is_modifier(KeyUsage::KeyA));

    let kc_a = x_keycode(KeyUsage::KeyA);
    assert_eq!(
        plan_key(Key {
            usage: KeyUsage::KeyA,
            state: KeyState::Pressed
        }),
        vec![KeyStroke::Press(kc_a)]
    );
    assert_eq!(
        plan_key(Key {
            usage: KeyUsage::KeyA,
            state: KeyState::Repeated
        }),
        vec![KeyStroke::Release(kc_a), KeyStroke::Press(kc_a)]
    );
    assert_eq!(
        plan_key(Key {
            usage: KeyUsage::ShiftLeft,
            state: KeyState::Repeated
        }),
        Vec::<KeyStroke>::new()
    );
    assert_eq!(lock_masks(&[]), (0x12, 0x00));
    assert_eq!(lock_masks(&[Lock::Caps]), (0x12, 0x02));
    assert_eq!(lock_masks(&[Lock::Num]), (0x12, 0x10));
    assert_eq!(lock_masks(&[Lock::Caps, Lock::Num]), (0x12, 0x12));
}

#[test]
fn text_commit_normalization_keysyms_and_held_state_preservation() {
    assert_eq!(
        plan_text_commit("a\r\nb\nc\r\td😀"),
        vec![
            TextStep::Char('a'),
            TextStep::Return,
            TextStep::Char('b'),
            TextStep::Return,
            TextStep::Char('c'),
            TextStep::Tab,
            TextStep::Char('d'),
            TextStep::Char('😀'),
        ]
    );
    assert_eq!(unicode_to_keysym('A'), 0x41);
    assert_eq!(unicode_to_keysym('é'), 0xE9);
    assert_eq!(unicode_to_keysym('😀'), 0x0101_F600);

    // Physically held key uses Release+Press so it remains held after tap.
    assert_eq!(
        tap_strokes(36, true),
        [KeyStroke::Release(36), KeyStroke::Press(36)]
    );
    assert_eq!(
        tap_strokes(36, false),
        [KeyStroke::Press(36), KeyStroke::Release(36)]
    );
}

#[test]
fn clipboard_canonicalization_dedup_and_raw_image_filtering() {
    assert_eq!(
        canonical_mime("UTF8_STRING").unwrap().as_str(),
        "text/plain"
    );
    assert_eq!(
        canonical_mime("text/plain;charset=utf-8").unwrap().as_str(),
        "text/plain"
    );
    assert!(canonical_mime("TARGETS").is_none());

    let offered = vec![
        (1, "TARGETS".into()),
        (2, "text/plain".into()),
        (3, "text/plain;charset=utf-8".into()),
        (4, "UTF8_STRING".into()),
        (5, "image/bmp".into()),
        (6, "image/tiff".into()),
        (7, "image/png".into()),
        (8, "text/html".into()),
    ];
    let filtered = filter_targets(&offered);
    // UTF8_STRING wins for text/plain; image/bmp and image/tiff dropped because image/png exists.
    assert_eq!(filtered.len(), 3);
    assert_eq!(filtered[0].0, 4);
    assert_eq!(filtered[0].1.as_str(), "text/plain");
    assert_eq!(filtered[1].1.as_str(), "image/png");
    assert_eq!(filtered[2].1.as_str(), "text/html");

    // Non-UTF-8 text/* dropped; valid UTF-8 and PNG kept.
    let sel = build_selection(vec![
        (MimeType::parse("text/x-moz-url").unwrap(), vec![0xFF, 0xFE]),
        (MimeType::parse("text/plain").unwrap(), b"hello".to_vec()),
        (MimeType::parse("image/png").unwrap(), vec![0x89, 0x50]),
    ])
    .unwrap();
    assert_eq!(sel.representations().len(), 2);
    assert_eq!(
        sel.representations()[0].payload(),
        &RepresentationPayload::Text("hello".into())
    );
}
