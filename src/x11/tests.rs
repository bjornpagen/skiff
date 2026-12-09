//! Unit tests for X11 isolation, RandR display fitting, pointer/scroll math, key
//! planning, text commit/delete normalization, and MIME clipboard canonicalization.

use super::clipboard::{
    build_selection, canonical_mime, filter_targets, OwnedSelections, SelectionSlot,
};
use super::keys::{is_modifier, lock_masks, plan_key, x_keycode, KeyStroke};
use super::pointer::{point_to_x11, x11_button, ScrollAccumulator, PX_PER_NOTCH};
use super::screen::{fit, ModeSpec};
use super::text::{
    plan_text_commit, tap_strokes, unicode_to_keysym, KeysymSlot, ShiftNeed, TextKeymap, TextPlan,
    TextStep, SAFE_SCRATCH, XK_SHIFT_L,
};
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ContinuousScroll, DiscreteScroll, DisplayWish, Key, KeyState, Lock, MimeType, Point,
    RepresentationPayload, Scroll, ScrollPhase,
};
use std::collections::{HashMap, HashSet};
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

    // Backspace (`HID 0x2A -> evdev 14 -> X11 keycode 22`) and Delete (`evdev 111 -> X11 119`).
    assert_eq!(KeyUsage::Backspace.hid(), 0x2A);
    assert_eq!(KeyUsage::Backspace.evdev(), 14);
    assert_eq!(x_keycode(KeyUsage::Backspace), 22);
    assert_eq!(x_keycode(KeyUsage::Delete), 119);
    assert_eq!(
        plan_key(Key {
            usage: KeyUsage::Backspace,
            state: KeyState::Pressed,
        }),
        vec![KeyStroke::Press(22)]
    );
    assert_eq!(
        plan_key(Key {
            usage: KeyUsage::Backspace,
            state: KeyState::Repeated,
        }),
        vec![KeyStroke::Release(22), KeyStroke::Press(22)]
    );
    assert_eq!(
        tap_strokes(x_keycode(KeyUsage::Backspace), false),
        [KeyStroke::Press(22), KeyStroke::Release(22)]
    );
    assert_eq!(
        tap_strokes(x_keycode(KeyUsage::Backspace), true),
        [KeyStroke::Release(22), KeyStroke::Press(22)]
    );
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
    assert_eq!(owned.get(SelectionSlot::Clipboard), None);
    assert_eq!(owned.get(SelectionSlot::Primary), None);

    // Setting viewer selection owns BOTH CLIPBOARD and PRIMARY.
    owned.set_both(sel_a.clone());
    assert!(owned.holds_clipboard(&sel_a));
    assert!(!owned.holds_clipboard(&sel_b));
    assert_eq!(owned.get(SelectionSlot::Clipboard), Some(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Primary), Some(&sel_a));

    // Highlighting text in a Linux terminal clears PRIMARY only, preserving CLIPBOARD!
    owned.clear(SelectionSlot::Primary);
    assert!(owned.holds_clipboard(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Clipboard), Some(&sel_a));
    assert_eq!(owned.get(SelectionSlot::Primary), None);

    // Losing CLIPBOARD clears CLIPBOARD only.
    owned.set_both(sel_b.clone());
    owned.clear(SelectionSlot::Clipboard);
    assert!(!owned.holds_clipboard(&sel_b));
    assert_eq!(owned.get(SelectionSlot::Clipboard), None);
    assert_eq!(owned.get(SelectionSlot::Primary), Some(&sel_b));

    // Safari HTML artifact selection carrying both text/plain and text/html populates BOTH
    // CLIPBOARD and PRIMARY so Ctrl+Shift+V and middle-click both paste plain text.
    let artifact = build_selection(vec![
        (
            MimeType::parse("text/plain").unwrap(),
            b"artifact snippet".to_vec(),
        ),
        (
            MimeType::parse("text/html").unwrap(),
            b"<p>artifact snippet</p>".to_vec(),
        ),
    ])
    .unwrap();
    owned.set_both(artifact.clone());
    assert!(owned.holds_clipboard(&artifact));
    assert_eq!(owned.get(SelectionSlot::Clipboard), Some(&artifact));
    assert_eq!(owned.get(SelectionSlot::Primary), Some(&artifact));
}

/// Builds a synthetic US-QWERTY X11 `GetKeyboardMapping` table (`min_kc = 8`, `per = 4`)
/// containing printable ASCII, Shift_L, Shift_R, Return, Tab, and `scratch_slots` empty
/// `SAFE_SCRATCH` keycodes.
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

    // Reserve every SAFE_SCRATCH slot beyond the first `scratch_slots` with a non-zero sentinel
    // so tests can deterministically control `scratch_pool.len()`.
    for &kc in SAFE_SCRATCH.iter().skip(scratch_slots) {
        set_row(kc, 0x1008_ff01, 0);
    }

    // Standard evdev + 8 US QWERTY printable ASCII rows.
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
    // Space is shift-neutral (`l1 == 0`) just like Xvfb's default US keymap.
    set_row(x_keycode(KeyUsage::Space), unicode_to_keysym(' '), 0);
    set_row(x_keycode(KeyUsage::ShiftLeft), XK_SHIFT_L, 0);
    set_row(x_keycode(KeyUsage::ShiftRight), 0xffe2, 0);
    set_row(x_keycode(KeyUsage::Enter), 0xff0d, 0);
    set_row(x_keycode(KeyUsage::Tab), 0xff09, 0);

    (MIN_KC, PER, table, server_rows)
}

/// Simulates X11 server execution of a `TextPlan` against a live keymap and held keycode set,
/// asserting valid press/release transitions, exact character output, no intra-wave remap races,
/// and exact restoration of physically held keycodes.
fn execute_text_plan(
    plan: &TextPlan,
    server_rows: &mut HashMap<u8, [u32; 2]>,
    initial_held: &HashSet<u8>,
) -> String {
    let shift_l = x_keycode(KeyUsage::ShiftLeft);
    let shift_r = x_keycode(KeyUsage::ShiftRight);
    let enter_kc = x_keycode(KeyUsage::Enter);
    let tab_kc = x_keycode(KeyUsage::Tab);

    let mut held = initial_held.clone();
    let mut produced = String::new();

    for (wave_idx, wave) in plan.waves.iter().enumerate() {
        // Every keycode remapped in a wave must be unique within that wave.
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
                    if kc == shift_l || kc == shift_r {
                        continue;
                    }
                    let shifted = held.contains(&shift_l) || held.contains(&shift_r);
                    if kc == enter_kc {
                        assert!(
                            !shifted,
                            "Return pressed with Shift held in wave {wave_idx}"
                        );
                        produced.push('\n');
                        continue;
                    }
                    if kc == tab_kc {
                        assert!(!shifted, "Tab pressed with Shift held in wave {wave_idx}");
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
fn bulk_4096_ascii_text_commit_is_single_wave_zero_remaps_minimal_shifts_and_preserves_held_keys() {
    let (min_kc, per, table, mut server_rows) = build_us_qwerty_table(8);
    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);
    assert_eq!(km.shift_keycode(), x_keycode(KeyUsage::ShiftLeft));
    assert_eq!(
        km.slot(unicode_to_keysym(' ')),
        KeysymSlot::Native {
            keycode: x_keycode(KeyUsage::Space),
            shift: ShiftNeed::Either,
        }
    );
    assert_eq!(
        km.slot(unicode_to_keysym('a')),
        KeysymSlot::Native {
            keycode: x_keycode(KeyUsage::KeyA),
            shift: ShiftNeed::Unshifted,
        }
    );
    assert_eq!(
        km.slot(unicode_to_keysym('A')),
        KeysymSlot::Native {
            keycode: x_keycode(KeyUsage::KeyA),
            shift: ShiftNeed::Shifted,
        }
    );

    // Build a deterministic 4,096-byte payload with long mixed-case runs, digits, punctuation,
    // spaces, tabs, and newlines.
    let chunk = "Hello WORLD 1234567890!@#$%^&*()_+-=[]{}|;':\",./<>? `~UPPER CASE\tline\n";
    let mut payload = String::with_capacity(4096 + chunk.len());
    while payload.len() < 4096 {
        payload.push_str(chunk);
    }
    payload.truncate(4096);
    assert_eq!(payload.len(), 4096);

    // Case 1: no physically held keys.
    let empty_held = HashSet::new();
    let plan = km.plan(&payload, &empty_held, &[]);
    assert_eq!(plan.waves.len(), 1);
    assert!(plan.waves[0].remaps.is_empty());
    assert!(plan.needs_unmasked_shift);
    assert!(!plan.newly_used_scratch);
    assert_eq!(
        execute_text_plan(&plan, &mut server_rows, &empty_held),
        payload
    );

    // Verify minimal Shift transitions on a run: `"HELLO WORLD"` needs ONLY 1 Shift press + 1
    // Shift release (Space is ShiftNeed::Either), NOT per-character Shift toggling.
    let run_plan = km.plan("HELLO WORLD", &empty_held, &[]);
    let shift_kc = x_keycode(KeyUsage::ShiftLeft);
    let shift_strokes: Vec<_> = run_plan.waves[0]
        .strokes
        .iter()
        .copied()
        .filter(|s| matches!(s, KeyStroke::Press(k) | KeyStroke::Release(k) if *k == shift_kc))
        .collect();
    assert_eq!(
        shift_strokes,
        vec![KeyStroke::Press(shift_kc), KeyStroke::Release(shift_kc)]
    );

    // Case 2: physically held ShiftLeft + KeyA + Enter preserved across the full 4,096-byte bulk
    // commit!
    let held: HashSet<u8> = [
        x_keycode(KeyUsage::ShiftLeft),
        x_keycode(KeyUsage::KeyA),
        x_keycode(KeyUsage::Enter),
    ]
    .into_iter()
    .collect();
    let held_shifts = [x_keycode(KeyUsage::ShiftLeft)];
    let held_plan = km.plan(&payload, &held, &held_shifts);
    assert_eq!(held_plan.waves.len(), 1);
    assert!(held_plan.waves[0].remaps.is_empty());
    assert_eq!(
        execute_text_plan(&held_plan, &mut server_rows, &held),
        payload
    );
}

#[test]
fn mixed_ascii_and_five_unicode_symbols_remaps_only_unicode_once_and_caches_repeats() {
    let (min_kc, per, table, mut server_rows) = build_us_qwerty_table(8);
    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);

    let text = "status: ✓ αβγ → 😀 (α✓)";
    let held = HashSet::new();

    // First commit: single wave, ONLY the 5 unique Unicode symbols (`✓`, `α`, `β`, `γ`, `→`, wait:
    // use exactly 5 unique out-of-layout Unicode symbols!).
    let five_unicode = "ASCII 123: α β γ → 😀 and again αβγ→😀!";
    let plan1 = km.plan(five_unicode, &held, &[]);
    assert_eq!(plan1.waves.len(), 1);
    assert_eq!(plan1.waves[0].remaps.len(), 5);
    assert!(plan1.newly_used_scratch);
    let remapped_syms: HashSet<u32> = plan1.waves[0].remaps.iter().map(|&(_, ks)| ks).collect();
    let expected_syms: HashSet<u32> = ['α', 'β', 'γ', '→', '😀']
        .into_iter()
        .map(unicode_to_keysym)
        .collect();
    assert_eq!(remapped_syms, expected_syms);
    assert_eq!(
        execute_text_plan(&plan1, &mut server_rows, &held),
        five_unicode
    );

    // Repeating the same mixed commit produces zero remaps and zero newly-used scratch persistence.
    let plan2 = km.plan(five_unicode, &held, &[]);
    assert_eq!(plan2.waves.len(), 1);
    assert!(plan2.waves[0].remaps.is_empty());
    assert!(!plan2.newly_used_scratch);
    assert_eq!(
        execute_text_plan(&plan2, &mut server_rows, &held),
        five_unicode
    );

    // One additional new symbol ('✓') remaps only that 1 symbol while keeping the 5 cached.
    let plan3 = km.plan(text, &held, &[]);
    assert_eq!(plan3.waves.len(), 1);
    assert_eq!(plan3.waves[0].remaps.len(), 1);
    assert_eq!(plan3.waves[0].remaps[0].1, unicode_to_keysym('✓'));
    assert_eq!(execute_text_plan(&plan3, &mut server_rows, &held), text);
}

#[test]
fn unicode_exceeding_scratch_pool_splits_into_ceil_waves_without_intra_wave_eviction() {
    const POOL_LEN: usize = 4;
    let (min_kc, per, table, mut server_rows) = build_us_qwerty_table(POOL_LEN);
    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);
    assert_eq!(km.scratch_pool_len(), POOL_LEN);

    // 10 unique out-of-layout Unicode symbols across a 4-slot pool -> ceil(10 / 4) = 3 waves
    // (4 + 4 + 2 remaps).
    let symbols = "αβγδεζηθικ";
    assert_eq!(symbols.chars().count(), 10);
    let held = HashSet::new();

    let plan = km.plan(symbols, &held, &[]);
    assert_eq!(plan.waves.len(), 10usize.div_ceil(POOL_LEN));
    assert_eq!(plan.waves[0].remaps.len(), 4);
    assert_eq!(plan.waves[1].remaps.len(), 4);
    assert_eq!(plan.waves[2].remaps.len(), 2);
    assert!(!plan.needs_unmasked_shift);
    assert!(plan.newly_used_scratch);
    assert_eq!(execute_text_plan(&plan, &mut server_rows, &held), symbols);

    // Now test hitting cached scratch symbols BEFORE an eviction in the same commit:
    // Currently the 4 slots hold the last 4 symbols ('η', 'θ', 'ι', 'κ').
    // Typing "ηθικλ" hits all 4 cached slots in wave 0 (0 remaps, pinning all 4), then MUST
    // start wave 1 for 'λ' rather than remapping a keycode already referenced in wave 0!
    let cached_then_evict = "ηθικλ";
    let plan2 = km.plan(cached_then_evict, &held, &[]);
    assert_eq!(plan2.waves.len(), 2);
    assert!(plan2.waves[0].remaps.is_empty());
    assert_eq!(plan2.waves[1].remaps.len(), 1);
    assert_eq!(plan2.waves[1].remaps[0].1, unicode_to_keysym('λ'));
    // Every scratch keycode was already used in `plan`, so no second persistence write needed.
    assert!(!plan2.newly_used_scratch);
    assert_eq!(
        execute_text_plan(&plan2, &mut server_rows, &held),
        cached_then_evict
    );
}

#[test]
fn keymap_reload_refreshes_native_layout_and_tracks_scratch_lifecycle() {
    let (min_kc, per, mut table, _server_rows) = build_us_qwerty_table(4);
    let mut km = TextKeymap::new();
    km.load_from_mapping(min_kc, per, &table);
    assert!(km.native_len() >= 90);

    let held = HashSet::new();
    let p = km.plan("😀", &held, &[]);
    assert_eq!(p.waves.len(), 1);
    let scratch_kc = p.waves[0].remaps[0].0;
    assert!(km.is_scratch_keycode(scratch_kc));
    assert!(!km.is_scratch_keycode(x_keycode(KeyUsage::KeyA)));
    let used: Vec<u8> = km.ever_remapped_keycodes().collect();
    assert_eq!(used, vec![scratch_kc]);

    // Simulate an external `setxkbmap` that swaps 'a'/'A' onto KeyQ and clears scratch rows.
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
    // Scratch cache was cleared by the simulated `setxkbmap` reset.
    assert_eq!(
        km.slot(unicode_to_keysym('😀')),
        KeysymSlot::Unmapped(unicode_to_keysym('😀'))
    );
    let restored = km.take_remapped_keycodes();
    assert_eq!(restored, vec![scratch_kc]);
    assert!(km.ever_remapped_keycodes().next().is_none());
}
