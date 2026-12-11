//! Unit tests for X11 isolation, RandR CVT-RB & HiDPI sizing, connected output selection,
//! pointer/scroll/discrete-wheel math, key planning, text commit/delete/modifier masking/
//! `XConvertCase`/crash recovery, and outbound/inbound `INCR` MIME clipboard sync.

use super::clipboard::{
    build_selection, filter_targets, outbound_incr_chunk_size, InboundIncrState,
    OutboundIncrTransfer, OwnedSelections, SelectionSlot, MAX_INCR_CHUNK_BYTES,
    MIN_INCR_CHUNK_BYTES,
};
use super::keys::{is_modifier, lock_masks, plan_key, x_keycode, KeyStroke};
use super::pointer::{
    build_xi2_scroll_request, point_to_x11, x11_button, DiscreteWheelAccumulator,
};
use super::screen::{fit, physical_mm, select_output_and_crtc, ModeSpec, OutputCandidate};
use super::text::{
    format_recovery_state, is_cased_keysym, parse_recovery_state, plan_text_commit, tap_strokes,
    unicode_to_keysym, x_convert_case, KeysymSlot, ShiftNeed, TextKeymap, TextPlan, TextStep,
    SAFE_SCRATCH, XK_SHIFT_L,
};
use crate::backend::{canonical_mime, ScrollAccumulator, PX_PER_NOTCH};
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ContinuousScroll, DiscreteScroll, DisplayWish, Key, KeyState, Lock, MimeType, Point,
    RepresentationPayload, Scroll, ScrollMove, ScrollMovePhase, ScrollStop, MAX_SELECTION_BYTES,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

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

/// Architectural boundary: ZERO `x11rb` references may exist anywhere under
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
    let ipad = DisplayWish::new(2388, 1668, 240).unwrap();
    assert_eq!(fit(ipad, (3840, 2160)), (2384, 1668));

    let mba = DisplayWish::new(2940, 1912, 240).unwrap();
    assert_eq!(fit(mba, (2560, 1600)), (2560, 1600));

    let tiny = DisplayWish::new(100, 99, 120).unwrap();
    assert_eq!(fit(tiny, (1920, 1080)), (96, 98));

    let min_wish = DisplayWish::new(1, 1, 30).unwrap();
    assert_eq!(fit(min_wish, (1920, 1080)), (8, 2));
}

#[test]
fn screen_physical_mm_honors_scale_120_dpi_and_never_returns_zero() {
    // 1x (scale_120 = 120 -> 96 DPI): 1920x1080 -> 508x286 mm.
    assert_eq!(physical_mm(1920, 1080, 120), (508, 286));
    // 2x Retina (scale_120 = 240 -> 192 DPI): half physical size -> 254x143 mm.
    assert_eq!(physical_mm(1920, 1080, 240), (254, 143));
    // 1.5x fractional (scale_120 = 180 -> 144 DPI): 339x191 mm.
    assert_eq!(physical_mm(1920, 1080, 180), (339, 191));
    // Tiny display at extreme scale still clamps to >= 1 mm.
    assert_eq!(physical_mm(8, 2, 1200), (1, 1));
}

#[test]
fn mode_spec_uses_cvt_rb_blanking_exact_120hz_and_skiff_naming() {
    for (w, h) in [(1920, 1080), (2064, 2752), (3024, 1898), (3840, 3840)] {
        let mode_120 = ModeSpec::for_size(w, h, 120);
        // CVT-RB v1 horizontal timings: +48 front porch, +32 sync, +160 total blanking.
        assert_eq!(mode_120.hsync_start, w + 48);
        assert_eq!(mode_120.hsync_end, w + 80);
        assert_eq!(mode_120.htotal, w + 160);
        // CVT-RB vertical timings satisfy strict ordering and minimum blanking.
        assert!(mode_120.vsync_start > h);
        assert!(mode_120.vsync_end > mode_120.vsync_start);
        assert!(mode_120.vtotal >= h + 15);
        assert!(mode_120.htotal <= u32::from(u16::MAX));
        assert!(mode_120.vtotal <= u32::from(u16::MAX));
        // Exact 120.00 Hz with zero remainder.
        assert_eq!(
            u64::from(mode_120.dot_clock),
            u64::from(mode_120.htotal) * u64::from(mode_120.vtotal) * 120
        );
        assert!(mode_120.matches_mode(w, h, mode_120.htotal, mode_120.vtotal, mode_120.dot_clock));
        let mode_60 = ModeSpec::for_size(w, h, 60);
        assert!(!mode_120.matches_mode(w, h, mode_60.htotal, mode_60.vtotal, mode_60.dot_clock));
        assert_eq!(mode_120.name(120), format!("skiff-{w}x{h}@120"));
    }
}

#[test]
fn select_output_prefers_first_connected_output_and_falls_back_cleanly() {
    let candidates = vec![
        OutputCandidate {
            output: 10,
            connected: false,
            active_crtc: 0,
            possible_crtcs: vec![100],
        },
        OutputCandidate {
            output: 20,
            connected: true,
            active_crtc: 200,
            possible_crtcs: vec![200, 201],
        },
        OutputCandidate {
            output: 30,
            connected: true,
            active_crtc: 300,
            possible_crtcs: vec![300],
        },
    ];
    assert_eq!(
        select_output_and_crtc(&candidates, Some(99)),
        Some((20, 200))
    );

    // All disconnected -> falls back to outputs[0] + its compatible CRTC.
    let disconnected = vec![
        OutputCandidate {
            output: 10,
            connected: false,
            active_crtc: 0,
            possible_crtcs: vec![100],
        },
        OutputCandidate {
            output: 11,
            connected: false,
            active_crtc: 0,
            possible_crtcs: vec![101],
        },
    ];
    assert_eq!(
        select_output_and_crtc(&disconnected, Some(99)),
        Some((10, 100))
    );
}

#[test]
fn pointer_coordinates_buttons_scroll_discrete_fallback_and_xi2_packet() {
    assert_eq!(point_to_x11(Point::new(0, 0).unwrap(), 1920, 1080), (0, 0));
    assert_eq!(
        point_to_x11(
            Point::new(500 * 256 + 200, 300 * 256 + 10).unwrap(),
            1920,
            1080
        ),
        (500, 300)
    );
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
    assert_eq!(
        acc.step(&Scroll::Discrete(DiscreteScroll::new(60, -120).unwrap())),
        Some((60, -120))
    );
    assert_eq!(acc.remainders(), (0, 0));

    let half_notch = (PX_PER_NOTCH as i32) * 128;
    let first = acc.step(&Scroll::Continuous(ContinuousScroll::Move(
        ScrollMove::new(0, half_notch, Some(ScrollMovePhase::Began)).unwrap(),
    )));
    let second = acc.step(&Scroll::Continuous(ContinuousScroll::Move(
        ScrollMove::new(0, half_notch, Some(ScrollMovePhase::Changed)).unwrap(),
    )));
    assert_eq!(first.unwrap().1 + second.unwrap().1, 120);
    assert_eq!(acc.remainders(), (0, 0));

    let _ = acc.step(&Scroll::Continuous(ContinuousScroll::Move(
        ScrollMove::new(100, 100, Some(ScrollMovePhase::Changed)).unwrap(),
    )));
    assert_ne!(acc.remainders(), (0, 0));
    assert_eq!(
        acc.step(&Scroll::Continuous(ContinuousScroll::Stop(
            ScrollStop::Ended
        ))),
        None
    );
    assert_eq!(acc.remainders(), (0, 0));

    // Discrete button 4-7 fallback accumulates fractional v120 across calls and resets cleanly.
    let mut disc = DiscreteWheelAccumulator::new();
    assert!(disc.step(60, 60).is_empty());
    assert_eq!(disc.step(60, 60), vec![(5, 1), (7, 1)]);
    assert_eq!(disc.step(-240, -120), vec![(4, 1), (6, 2)]);
    assert!(disc.step(60, 60).is_empty());
    disc.reset();
    assert!(disc.step(60, 60).is_empty());

    // XI2 FakeInput packet uses host-native endianness and masks device_id to 7 bits.
    let pkt = build_xi2_scroll_request(132, 80, 4, 3, 2, -120, 60);
    assert_eq!(pkt[0], 132);
    assert_eq!(pkt[1], 2);
    assert_eq!(&pkt[2..4], &17u16.to_ne_bytes());
    assert_eq!(pkt[4], 85);
    assert_eq!(pkt[35], 4);
    assert_eq!(pkt[36], 80);
    assert_eq!(pkt[37], 4);
    assert_eq!(pkt[42], 4);
    assert_eq!(&pkt[44 + 2 * 4..44 + 3 * 4], &60i32.to_ne_bytes());
    assert_eq!(&pkt[44 + 3 * 4..44 + 4 * 4], &(-120i32).to_ne_bytes());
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
fn text_commit_normalization_keysyms_xconvertcase_and_recovery() {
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

    // XConvertCase handles ASCII, Latin-1, and cased Unicode while leaving symbols uncased.
    assert_eq!(x_convert_case(0x61), (0x61, 0x41));
    assert_eq!(x_convert_case(0x41), (0x61, 0x41));
    assert_eq!(x_convert_case(0xE9), (0xE9, 0xC9));
    assert!(is_cased_keysym(unicode_to_keysym('α')));
    assert!(!is_cased_keysym(unicode_to_keysym('😀')));
    assert!(!is_cased_keysym(unicode_to_keysym(' ')));

    // Crash recovery round-trips `repeat_saved` and strictly filters `SAFE_SCRATCH`.
    let mut repeat = [0u8; 32];
    repeat[0] = 0xAA;
    repeat[31] = 0x55;
    let formatted = format_recovery_state(&repeat, &[38, 92, 255, 92]);
    let parsed = parse_recovery_state(&formatted);
    assert_eq!(parsed.repeat_saved, Some(repeat));
    // Native KeyA (38) is filtered out; only SAFE_SCRATCH entries survive.
    assert_eq!(parsed.scratch_keycodes, vec![92, 255]);

    // Corrupted/legacy file with native keycode 38 refuses to clear KeyA.
    let legacy = parse_recovery_state("38 109 255");
    assert_eq!(legacy.repeat_saved, None);
    assert_eq!(legacy.scratch_keycodes, vec![109, 255]);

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
fn clipboard_canonicalization_outbound_incr_16mib_and_inbound_overflow_abort() {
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
    assert_eq!(filtered.len(), 3);
    assert_eq!(filtered[0].0, 4);
    assert_eq!(filtered[0].1.as_str(), "text/plain");
    assert_eq!(filtered[1].1.as_str(), "image/png");
    assert_eq!(filtered[2].1.as_str(), "text/html");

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

    // Outbound INCR chunk size clamps cleanly.
    assert_eq!(outbound_incr_chunk_size(1_000), MIN_INCR_CHUNK_BYTES);
    assert_eq!(
        outbound_incr_chunk_size(16 * 1024 * 1024),
        MAX_INCR_CHUNK_BYTES
    );

    // Full 6 MiB (>4 MiB) outbound INCR transfer reassembles byte-for-byte with 0-byte terminator.
    let payload: Vec<u8> = (0..(6 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
    let started = Instant::now();
    let mut tx = OutboundIncrTransfer::new(42, payload.clone(), MAX_INCR_CHUNK_BYTES, started);
    assert_eq!(tx.target, 42);
    assert_eq!(tx.started, started);
    assert!(!tx.is_expired(started));
    assert!(tx.is_expired(started + super::clipboard::OUTBOUND_INCR_TIMEOUT));
    assert_eq!(tx.declared_len_u32(), payload.len() as u32);
    let mut reassembled = Vec::with_capacity(payload.len());
    let mut chunks = 0usize;
    while let Some(chunk) = tx.next_chunk() {
        assert!(!chunk.is_empty());
        assert!(chunk.len() <= MAX_INCR_CHUNK_BYTES);
        reassembled.extend_from_slice(chunk);
        chunks += 1;
    }
    assert_eq!(chunks, 24);
    assert_eq!(reassembled, payload);
    assert!(tx.next_chunk().is_none());

    // Inbound INCR aborts cleanly (returns None instead of truncated/corrupted bytes) if > 16 MiB.
    let mut rx = InboundIncrState::new();
    rx.push_chunk(&vec![b'a'; MAX_SELECTION_BYTES]);
    assert!(!rx.overflowed());
    rx.push_chunk(b"!");
    assert!(rx.overflowed());
    assert_eq!(rx.finish(), None);
}

#[test]
fn owned_selections_tracks_clipboard_and_primary_independently() {
    let sel_a = build_selection(vec![(
        MimeType::parse("text/plain").unwrap(),
        b"from ipad".to_vec(),
    )])
    .unwrap();
    let sel_b = build_selection(vec![(
        MimeType::parse("text/plain").unwrap(),
        b"second copy".to_vec(),
    )])
    .unwrap();

    let mut owned = OwnedSelections::new();
    assert!(!owned.holds_clipboard(&sel_a));
    owned.set_both(sel_a.clone());
    assert!(owned.holds_clipboard(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Clipboard), Some(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Primary), Some(&sel_a));

    owned.clear(SelectionSlot::Primary);
    assert!(owned.holds_clipboard(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Primary), None);

    owned.set_both(sel_b.clone());
    owned.clear(SelectionSlot::Clipboard);
    assert!(!owned.holds_clipboard(&sel_b));
    assert_eq!(owned.get(SelectionSlot::Primary), Some(&sel_b));

    // set_clipboard_only updates CLIPBOARD while preserving PRIMARY.
    owned.set_clipboard_only(sel_a.clone());
    assert!(owned.holds_clipboard(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Clipboard), Some(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Primary), Some(&sel_b));
}

fn build_us_qwerty_table(scratch_slots: usize) -> (u8, usize, Vec<u32>, HashMap<u8, [u32; 2]>) {
    const MIN_KC: u8 = 8;
    const MAX_KC: u8 = 255;
    const PER: usize = 4;
    let count = usize::from(MAX_KC - MIN_KC) + 1;
    let mut table = vec![0u32; count * PER];
    let mut server_rows: HashMap<u8, [u32; 2]> = HashMap::new();

    let mut set_row = |kc: u8, l0: u32, l1: u32| {
        let i = usize::from(kc - MIN_KC);
        table[i * PER] = l0;
        table[i * PER + 1] = l1;
        server_rows.insert(kc, [l0, l1]);
    };

    for &kc in SAFE_SCRATCH.iter().skip(scratch_slots) {
        set_row(kc, 0x1008_ff01, 0);
    }

    let ascii_pairs: &[(KeyUsage, char, char)] = &[
        (KeyUsage::Digit1, '1', '!'),
        (KeyUsage::Digit2, '2', '@'),
        (KeyUsage::Digit3, '3', '#'),
        (KeyUsage::Digit4, '4', '$'),
        (KeyUsage::Digit5, '5', '%'),
        (KeyUsage::Digit6, '6', '^'),
        (KeyUsage::Digit7, '7', '&'),
        (KeyUsage::Digit8, '8', '*'),
        (KeyUsage::Digit9, '9', '('),
        (KeyUsage::Digit0, '0', ')'),
        (KeyUsage::Minus, '-', '_'),
        (KeyUsage::Equal, '=', '+'),
        (KeyUsage::KeyQ, 'q', 'Q'),
        (KeyUsage::KeyW, 'w', 'W'),
        (KeyUsage::KeyE, 'e', 'E'),
        (KeyUsage::KeyR, 'r', 'R'),
        (KeyUsage::KeyT, 't', 'T'),
        (KeyUsage::KeyY, 'y', 'Y'),
        (KeyUsage::KeyU, 'u', 'U'),
        (KeyUsage::KeyI, 'i', 'I'),
        (KeyUsage::KeyO, 'o', 'O'),
        (KeyUsage::KeyP, 'p', 'P'),
        (KeyUsage::BracketLeft, '[', '{'),
        (KeyUsage::BracketRight, ']', '}'),
        (KeyUsage::KeyA, 'a', 'A'),
        (KeyUsage::KeyS, 's', 'S'),
        (KeyUsage::KeyD, 'd', 'D'),
        (KeyUsage::KeyF, 'f', 'F'),
        (KeyUsage::KeyG, 'g', 'G'),
        (KeyUsage::KeyH, 'h', 'H'),
        (KeyUsage::KeyJ, 'j', 'J'),
        (KeyUsage::KeyK, 'k', 'K'),
        (KeyUsage::KeyL, 'l', 'L'),
        (KeyUsage::Semicolon, ';', ':'),
        (KeyUsage::Quote, '\'', '"'),
        (KeyUsage::Backquote, '`', '~'),
        (KeyUsage::Backslash, '\\', '|'),
        (KeyUsage::KeyZ, 'z', 'Z'),
        (KeyUsage::KeyX, 'x', 'X'),
        (KeyUsage::KeyC, 'c', 'C'),
        (KeyUsage::KeyV, 'v', 'V'),
        (KeyUsage::KeyB, 'b', 'B'),
        (KeyUsage::KeyN, 'n', 'N'),
        (KeyUsage::KeyM, 'm', 'M'),
        (KeyUsage::Comma, ',', '<'),
        (KeyUsage::Period, '.', '>'),
        (KeyUsage::Slash, '/', '?'),
    ];
    for &(usage, lower, upper) in ascii_pairs {
        set_row(
            x_keycode(usage),
            unicode_to_keysym(lower),
            unicode_to_keysym(upper),
        );
    }
    set_row(x_keycode(KeyUsage::Space), unicode_to_keysym(' '), 0);
    set_row(x_keycode(KeyUsage::ShiftLeft), XK_SHIFT_L, 0);
    set_row(x_keycode(KeyUsage::ShiftRight), 0xffe2, 0);
    set_row(x_keycode(KeyUsage::Enter), 0xff0d, 0);
    set_row(x_keycode(KeyUsage::Tab), 0xff09, 0);

    (MIN_KC, PER, table, server_rows)
}

fn execute_text_plan(
    plan: &TextPlan,
    server_rows: &mut HashMap<u8, [u32; 2]>,
    initial_held: &HashSet<u8>,
) -> String {
    let shift_l = x_keycode(KeyUsage::ShiftLeft);
    let shift_r = x_keycode(KeyUsage::ShiftRight);
    let ctrl_l = x_keycode(KeyUsage::ControlLeft);
    let alt_l = x_keycode(KeyUsage::AltLeft);
    let meta_l = x_keycode(KeyUsage::MetaLeft);
    let enter_kc = x_keycode(KeyUsage::Enter);
    let tab_kc = x_keycode(KeyUsage::Tab);

    let mut held = initial_held.clone();
    let mut produced = String::new();

    for (wave_idx, wave) in plan.waves.iter().enumerate() {
        let mut remapped_in_wave = HashSet::new();
        for &(kc, ks) in &wave.remaps {
            assert!(
                remapped_in_wave.insert(kc),
                "wave {wave_idx} remapped keycode {kc} twice"
            );
            server_rows.insert(kc, [ks, ks]);
        }

        for &stroke in &wave.strokes {
            match stroke {
                KeyStroke::Press(kc) => {
                    assert!(
                        held.insert(kc),
                        "wave {wave_idx} double-pressed keycode {kc}"
                    );
                    if kc == shift_l || kc == shift_r || kc == ctrl_l || kc == alt_l || kc == meta_l
                    {
                        continue;
                    }
                    assert!(
                        !held.contains(&ctrl_l)
                            && !held.contains(&alt_l)
                            && !held.contains(&meta_l),
                        "non-Shift modifier held while typing keycode {kc}"
                    );
                    let shifted = held.contains(&shift_l) || held.contains(&shift_r);
                    if kc == enter_kc {
                        assert!(!shifted, "Return pressed with Shift held");
                        produced.push('\n');
                        continue;
                    }
                    if kc == tab_kc {
                        assert!(!shifted, "Tab pressed with Shift held");
                        produced.push('\t');
                        continue;
                    }
                    let [l0, l1] = *server_rows
                        .get(&kc)
                        .unwrap_or_else(|| panic!("unmapped keycode {kc} pressed"));
                    let ks = if shifted && l1 != 0 { l1 } else { l0 };
                    let ch = if ks >= 0x0100_0000 {
                        char::from_u32(ks & 0x00ff_ffff).expect("unicode keysym")
                    } else {
                        char::from_u32(ks).expect("latin1 keysym")
                    };
                    produced.push(ch);
                }
                KeyStroke::Release(kc) => {
                    assert!(
                        held.remove(&kc),
                        "wave {wave_idx} released unpressed keycode {kc}"
                    );
                }
            }
        }
    }

    assert_eq!(
        held, *initial_held,
        "physically held keycodes not restored exactly"
    );
    produced
}

#[test]
fn xconvertcase_single_keysym_row_and_held_ctrl_alt_masking() {
    let (min_kc, per, mut table, mut server_rows) = build_us_qwerty_table(4);
    // Simulate a server sending single-keysym row `[a, 0]` for KeyA (XConvertCase rule).
    let a_kc = x_keycode(KeyUsage::KeyA);
    let idx = usize::from(a_kc - min_kc);
    table[idx * per] = unicode_to_keysym('a');
    table[idx * per + 1] = 0;

    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);
    assert_eq!(
        km.slot(unicode_to_keysym('a')),
        KeysymSlot::Native {
            keycode: a_kc,
            shift: ShiftNeed::Unshifted,
        }
    );
    assert_eq!(
        km.slot(unicode_to_keysym('A')),
        KeysymSlot::Native {
            keycode: a_kc,
            shift: ShiftNeed::Shifted,
        }
    );

    // Held CtrlLeft + AltLeft are cleanly released before typing and restored after.
    let ctrl_l = x_keycode(KeyUsage::ControlLeft);
    let alt_l = x_keycode(KeyUsage::AltLeft);
    let held: HashSet<u8> = [ctrl_l, alt_l].into_iter().collect();
    let plan = km.plan("hello", &held, &[], &[ctrl_l, alt_l]);
    assert_eq!(execute_text_plan(&plan, &mut server_rows, &held), "hello");
}

#[test]
fn bulk_4096_ascii_text_commit_is_single_wave_zero_remaps_and_preserves_held_keys() {
    let (min_kc, per, table, mut server_rows) = build_us_qwerty_table(8);
    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);

    let chunk = "Hello WORLD 1234567890!@#$%^&*()_+-=[]{}|;':\",./<>? `~UPPER CASE\tline\n";
    let mut payload = String::with_capacity(4096 + chunk.len());
    while payload.len() < 4096 {
        payload.push_str(chunk);
    }
    payload.truncate(4096);

    let empty_held = HashSet::new();
    let plan = km.plan(&payload, &empty_held, &[], &[]);
    assert_eq!(plan.waves.len(), 1);
    assert!(plan.waves[0].remaps.is_empty());
    assert!(plan.needs_unmasked_shift);
    assert!(!plan.newly_used_scratch);
    assert_eq!(
        execute_text_plan(&plan, &mut server_rows, &empty_held),
        payload
    );

    let held: HashSet<u8> = [
        x_keycode(KeyUsage::ShiftLeft),
        x_keycode(KeyUsage::KeyA),
        x_keycode(KeyUsage::Enter),
    ]
    .into_iter()
    .collect();
    let held_shifts = [x_keycode(KeyUsage::ShiftLeft)];
    let held_plan = km.plan(&payload, &held, &held_shifts, &[]);
    assert_eq!(
        execute_text_plan(&held_plan, &mut server_rows, &held),
        payload
    );
}

#[test]
fn unicode_scratch_waves_cased_capslock_masking_and_wave0_eviction_sync() {
    const POOL_LEN: usize = 4;
    let (min_kc, per, table, mut server_rows) = build_us_qwerty_table(POOL_LEN);
    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);

    // Uncased symbols leave needs_unmasked_shift = false.
    let held = HashSet::new();
    let uncased = km.plan("😀→✓★", &held, &[], &[]);
    assert_eq!(uncased.waves.len(), 1);
    assert!(!uncased.needs_unmasked_shift);
    assert!(!uncased.waves[0].needs_pre_sync);
    assert_eq!(
        execute_text_plan(&uncased, &mut server_rows, &held),
        "😀→✓★"
    );

    // Next commit evicts a previously used scratch keycode in wave 0 -> MUST set needs_pre_sync!
    // Also typing cased Greek letters ('α'..'κ') MUST set needs_unmasked_shift = true!
    let symbols = "αβγδεζηθικ";
    let plan = km.plan(symbols, &held, &[], &[]);
    assert_eq!(plan.waves.len(), 10usize.div_ceil(POOL_LEN));
    assert!(
        plan.waves[0].needs_pre_sync,
        "wave 0 evicting previously used scratch keycode must sync before remap"
    );
    assert!(
        plan.needs_unmasked_shift,
        "cased Unicode scratch letters must mask CapsLock"
    );
    assert_eq!(execute_text_plan(&plan, &mut server_rows, &held), symbols);
}

#[test]
fn keymap_reload_refreshes_native_layout_and_tracks_scratch_lifecycle() {
    let (min_kc, per, mut table, _server_rows) = build_us_qwerty_table(4);
    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);
    assert!(km.native_len() >= 90);
    assert_eq!(km.shift_keycode(), x_keycode(KeyUsage::ShiftLeft));
    assert_eq!(km.scratch_pool_len(), 4);

    let held = HashSet::new();
    let p = km.plan("😀", &held, &[], &[]);
    let scratch_kc = p.waves[0].remaps[0].0;
    assert!(km.is_scratch_keycode(scratch_kc));
    assert!(!km.is_scratch_keycode(x_keycode(KeyUsage::KeyA)));
    assert_eq!(
        km.ever_remapped_keycodes().collect::<Vec<_>>(),
        vec![scratch_kc]
    );

    let q_idx = usize::from(x_keycode(KeyUsage::KeyQ) - min_kc);
    table[q_idx * per] = unicode_to_keysym('a');
    table[q_idx * per + 1] = unicode_to_keysym('A');
    let a_idx = usize::from(x_keycode(KeyUsage::KeyA) - min_kc);
    table[a_idx * per] = unicode_to_keysym('q');
    table[a_idx * per + 1] = unicode_to_keysym('Q');
    km.load_from_mapping(min_kc, per, &table);

    assert_eq!(
        km.slot(unicode_to_keysym('a')),
        KeysymSlot::Native {
            keycode: x_keycode(KeyUsage::KeyQ),
            shift: ShiftNeed::Unshifted,
        }
    );
    assert_eq!(
        km.slot(unicode_to_keysym('😀')),
        KeysymSlot::Unmapped(unicode_to_keysym('😀'))
    );
    let restored = km.take_remapped_keycodes();
    assert_eq!(restored, vec![scratch_kc]);
}
