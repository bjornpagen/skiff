//! X11 non-physical text injection (`TextCommit`, `TextDelete`) via native keymap lookup
//! and batched wave-planned spare keycodes for out-of-layout Unicode keysyms.
//!
//! - Handles `XConvertCase` single-keysym alphabetic rows (`[sym, 0]`).
//! - Sets `needs_unmasked_shift` whenever any native shifted/unshifted key OR cased Unicode
//!   scratch keysym is typed so active CapsLock cannot invert case.
//! - Temporarily masks held non-Shift modifiers (`Ctrl`/`Alt`/`Meta`) during `TextCommit`.
//! - Synchronizes before wave-0 scratch remaps whenever evicting a previously used scratch
//!   keycode (closing the cross-commit eviction race).
//! - Persists both `repeat_saved` and `SAFE_SCRATCH`-validated scratch keycodes for crash
//!   recovery.

#[cfg(target_os = "linux")]
use super::connection::sent;
use super::keys::{x_keycode, KeyStroke};
use crate::keys::KeyUsage;
use std::collections::{HashMap, HashSet};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::time::Duration;
#[cfg(target_os = "linux")]
use x11rb::connection::Connection;
#[cfg(target_os = "linux")]
use x11rb::protocol::xproto::ConnectionExt as _;
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;
#[cfg(target_os = "linux")]
use x11rb::wrapper::ConnectionExt as _;

/// X11 keysym for Left Shift (`XK_Shift_L`).
pub const XK_SHIFT_L: u32 = 0xffe1;

/// X11 keycodes (`evdev + 8`) outside Chromium's DOM code table, safe for temporary remapping.
pub const SAFE_SCRATCH: &[u8] = &[
    92, 109, 120, 126, 138, 147, 149, 153, 154, 155, 156, 157, 159, 161, 162, 165, 168, 170, 178,
    183, 184, 185, 186, 203, 204, 205, 206, 207, 208, 210, 211, 213, 219, 220, 221, 222, 223, 224,
    226, 227, 228, 229, 230, 231, 234, 235, 244, 245, 246, 247, 248, 249, 250, 251, 253, 254, 255,
];

/// Time for X11 clients to process `MappingNotify` after remapping spare keycodes before
/// XTEST presses them: X11 provides no completion event when clients finish re-fetching the map.
#[cfg(target_os = "linux")]
const MAPPING_SETTLE: Duration = Duration::from_millis(8);

/// One normalized editing step produced from `TextCommit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStep {
    Return,
    Tab,
    Char(char),
}

/// Normalizes committed UTF-8 text into X11 injection steps:
/// `\r\n` and `\n` -> `Return`, lone `\r` stripped, `\t` -> `Tab`, everything else -> `Char`.
pub fn plan_text_commit(text: &str) -> Vec<TextStep> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    out.push(TextStep::Return);
                }
            }
            '\n' => out.push(TextStep::Return),
            '\t' => out.push(TextStep::Tab),
            other => out.push(TextStep::Char(other)),
        }
    }
    out
}

/// Converts a Unicode scalar value to its X11 keysym (`0x0100_0000 | codepoint` outside
/// printable ASCII and Latin-1).
pub const fn unicode_to_keysym(c: char) -> u32 {
    let cp = c as u32;
    if matches!(cp, 0x20..=0x7E | 0xA0..=0xFF) {
        cp
    } else {
        0x0100_0000 | cp
    }
}

/// Approximates X11 `XConvertCase(keysym)` returning `(lower_keysym, upper_keysym)` for
/// ASCII, Latin-1, and direct Unicode (`0x0100_0000 | cp`) keysyms.
pub fn x_convert_case(keysym: u32) -> (u32, u32) {
    match keysym {
        0x41..=0x5A => (keysym + 0x20, keysym),
        0x61..=0x7A => (keysym, keysym - 0x20),
        0xC0..=0xD6 | 0xD8..=0xDE => (keysym + 0x20, keysym),
        0xE0..=0xF6 | 0xF8..=0xFE => (keysym, keysym - 0x20),
        0x0100_0000..=0x0110_FFFF => {
            let Some(c) = char::from_u32(keysym & 0x00ff_ffff) else {
                return (keysym, keysym);
            };
            let mut lo_it = c.to_lowercase();
            let mut hi_it = c.to_uppercase();
            if let (Some(lo), None, Some(hi), None) =
                (lo_it.next(), lo_it.next(), hi_it.next(), hi_it.next())
            {
                if lo != hi {
                    return (unicode_to_keysym(lo), unicode_to_keysym(hi));
                }
            }
            (keysym, keysym)
        }
        _ => (keysym, keysym),
    }
}

/// Returns `true` iff X11/XKB CapsLock (`XConvertCase`) would alter this keysym's case.
pub fn is_cased_keysym(keysym: u32) -> bool {
    let (lo, hi) = x_convert_case(keysym);
    lo != hi
}

/// Produces a tap on `keycode` that preserves its physical held state:
/// if already physically held, emits `[Release, Press]`; otherwise `[Press, Release]`.
pub const fn tap_strokes(keycode: u8, physically_held: bool) -> [KeyStroke; 2] {
    if physically_held {
        [KeyStroke::Release(keycode), KeyStroke::Press(keycode)]
    } else {
        [KeyStroke::Press(keycode), KeyStroke::Release(keycode)]
    }
}

/// Parsed crash-recovery state stored in `$RUNTIME/keymap`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryState {
    pub repeat_saved: Option<[u8; 32]>,
    pub scratch_keycodes: Vec<u8>,
}

/// Formats `repeat_saved` and `SAFE_SCRATCH` keycodes for crash-recovery persistence.
pub fn format_recovery_state(repeat_saved: &[u8; 32], scratch_keycodes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for &b in repeat_saved {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    let mut sorted: Vec<u8> = scratch_keycodes
        .iter()
        .copied()
        .filter(|kc| SAFE_SCRATCH.contains(kc))
        .collect();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.is_empty() {
        format!("repeat {hex}\n")
    } else {
        let codes: Vec<String> = sorted.into_iter().map(|k| k.to_string()).collect();
        format!("repeat {hex}\nscratch {}\n", codes.join(" "))
    }
}

/// Parses a crash-recovery file (both new `repeat`/`scratch` format and legacy whitespace
/// keycode lists), strictly validating every scratch keycode against [`SAFE_SCRATCH`].
pub fn parse_recovery_state(contents: &str) -> RecoveryState {
    let mut out = RecoveryState::default();
    let mut seen = HashSet::new();
    for line in contents.lines() {
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        if first == "repeat" {
            if let Some(hex) = parts.next() {
                out.repeat_saved = parse_hex_32(hex);
            }
            continue;
        }
        let tokens = if first == "scratch" {
            parts.collect::<Vec<_>>()
        } else {
            // Backwards-compatible legacy format: bare space-separated keycodes.
            std::iter::once(first).chain(parts).collect::<Vec<_>>()
        };
        for word in tokens {
            if let Ok(kc) = word.parse::<u8>() {
                if SAFE_SCRATCH.contains(&kc) && seen.insert(kc) {
                    out.scratch_keycodes.push(kc);
                }
            }
        }
    }
    out
}

fn parse_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let pair = std::str::from_utf8(&bytes[i * 2..i * 2 + 2]).ok()?;
        *slot = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(out)
}

/// Shift state required to produce a keysym from its native X11 keycode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShiftNeed {
    /// Keycode produces the same keysym with or without Shift (and is uncased).
    Either,
    /// Keycode produces the keysym at level 0 (Shift must be up).
    Unshifted,
    /// Keycode produces the keysym at level 1 (Shift must be down).
    Shifted,
}

/// How the active X11 keyboard mapping can produce a keysym.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeysymSlot {
    /// Present directly on a native layout keycode at level 0 or 1.
    Native { keycode: u8, shift: ShiftNeed },
    /// Currently mapped onto a spare scratch keycode across every shift level.
    Scratch(u8),
    /// Absent from both native layout and active scratch cache; requires a scratch remap.
    Unmapped(u32),
}

/// One synchronous batch of optional scratch remaps followed by XTEST keystrokes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextWave {
    pub remaps: Vec<(u8, u32)>,
    pub strokes: Vec<KeyStroke>,
    /// True if applying `remaps` overwrites a scratch keycode that was previously mapped
    /// and may still have in-flight keystrokes queued in the X server / clients.
    pub needs_pre_sync: bool,
}

/// Complete wave-planned execution IR for one `TextCommit`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPlan {
    pub waves: Vec<TextWave>,
    /// True if any native shifted/unshifted character OR cased Unicode scratch keysym is
    /// typed, so active CapsLock (`ModMask::LOCK`) must be temporarily cleared during execution.
    pub needs_unmasked_shift: bool,
    /// True if at least one scratch keycode was remapped for the first time since startup.
    pub newly_used_scratch: bool,
}

/// Virtual Shift state during planning of one wave so illegal double-press / unbalanced-release
/// transitions cannot be expressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VirtualShift {
    Physical,
    ReleasedPhysical,
    SyntheticPressed,
}

impl VirtualShift {
    fn transition(
        &mut self,
        need: ShiftNeed,
        shift_kc: u8,
        held_shifts: &[u8],
        strokes: &mut Vec<KeyStroke>,
    ) {
        match (need, *self) {
            (ShiftNeed::Either, VirtualShift::Physical)
            | (ShiftNeed::Either, VirtualShift::ReleasedPhysical)
            | (ShiftNeed::Either, VirtualShift::SyntheticPressed) => {}

            (ShiftNeed::Unshifted, VirtualShift::Physical) => {
                if !held_shifts.is_empty() {
                    for &s in held_shifts {
                        strokes.push(KeyStroke::Release(s));
                    }
                    *self = VirtualShift::ReleasedPhysical;
                }
            }
            (ShiftNeed::Unshifted, VirtualShift::ReleasedPhysical) => {}
            (ShiftNeed::Unshifted, VirtualShift::SyntheticPressed) => {
                strokes.push(KeyStroke::Release(shift_kc));
                *self = VirtualShift::Physical;
            }

            (ShiftNeed::Shifted, VirtualShift::Physical) => {
                if held_shifts.is_empty() {
                    strokes.push(KeyStroke::Press(shift_kc));
                    *self = VirtualShift::SyntheticPressed;
                }
            }
            (ShiftNeed::Shifted, VirtualShift::ReleasedPhysical) => {
                for &s in held_shifts {
                    strokes.push(KeyStroke::Press(s));
                }
                *self = VirtualShift::Physical;
            }
            (ShiftNeed::Shifted, VirtualShift::SyntheticPressed) => {}
        }
    }

    fn restore(&mut self, shift_kc: u8, held_shifts: &[u8], strokes: &mut Vec<KeyStroke>) {
        match *self {
            VirtualShift::Physical => {}
            VirtualShift::ReleasedPhysical => {
                for &s in held_shifts {
                    strokes.push(KeyStroke::Press(s));
                }
                *self = VirtualShift::Physical;
            }
            VirtualShift::SyntheticPressed => {
                strokes.push(KeyStroke::Release(shift_kc));
                *self = VirtualShift::Physical;
            }
        }
    }
}

/// Pure, platform-independent X11 keymap & wave planner for `TextCommit`.
#[derive(Clone, Debug)]
pub struct TextKeymap {
    native: HashMap<u32, (u8, ShiftNeed)>,
    shift_kc: u8,
    scratch_pool: Vec<u8>,
    /// Active scratch mappings: `keysym -> (keycode, last_used_tick)`.
    mapped: HashMap<u32, (u8, u64)>,
    /// Every scratch keycode remapped at least once since startup.
    ever_remapped: HashSet<u8>,
    tick: u64,
}

impl TextKeymap {
    pub fn new() -> Self {
        Self {
            native: HashMap::new(),
            shift_kc: x_keycode(KeyUsage::ShiftLeft),
            scratch_pool: Vec::new(),
            mapped: HashMap::new(),
            ever_remapped: HashSet::new(),
            tick: 0,
        }
    }

    /// Rebuilds the native keysym lookup table and scratch keycode pool from a raw X11
    /// `GetKeyboardMapping` table (`count = keysyms.len() / per` rows starting at `min_kc`).
    pub fn load_from_mapping(&mut self, min_kc: u8, per: usize, keysyms: &[u32]) {
        self.native.clear();
        let prev_mapped = std::mem::take(&mut self.mapped);
        let mut prev_by_kc: HashMap<u8, (u32, u64)> = HashMap::with_capacity(prev_mapped.len());
        for (ks, (kc, tick)) in prev_mapped {
            prev_by_kc.insert(kc, (ks, tick));
        }
        self.scratch_pool.clear();

        if let Some(count) = keysyms.len().checked_div(per) {
            for i in 0..count {
                let kc_usize = usize::from(min_kc) + i;
                if kc_usize > usize::from(u8::MAX) {
                    break;
                }
                let kc = kc_usize as u8;
                let row = &keysyms[i * per..(i + 1) * per];

                if let Some(&(ks, tick)) = prev_by_kc.get(&kc) {
                    if SAFE_SCRATCH.contains(&kc) && row.iter().all(|&s| s == ks) {
                        self.scratch_pool.push(kc);
                        self.mapped.insert(ks, (kc, tick));
                        continue;
                    }
                }

                if row.iter().all(|&s| s == 0) {
                    if SAFE_SCRATCH.contains(&kc) {
                        self.scratch_pool.push(kc);
                    }
                    continue;
                }

                let (l0, l1) = match row {
                    [l0, l1, ..] => (*l0, *l1),
                    [l0] => (*l0, 0),
                    [] => (0, 0),
                };

                // X11 `XConvertCase` rule: a single-keysym row `[sym, 0]` for an alphabetic
                // keysym expands implicitly to `[lower(sym), upper(sym)]`!
                if l0 != 0 && l1 == 0 {
                    let (lo, hi) = x_convert_case(l0);
                    if lo != hi {
                        self.native.entry(lo).or_insert((kc, ShiftNeed::Unshifted));
                        self.native.entry(hi).or_insert((kc, ShiftNeed::Shifted));
                    } else {
                        self.native.entry(l0).or_insert((kc, ShiftNeed::Either));
                    }
                    continue;
                }

                let shift_neutral = l0 == l1 && !is_cased_keysym(l0);
                for (lvl, &sym) in row.iter().take(2).enumerate() {
                    if sym == 0 {
                        continue;
                    }
                    let need = if shift_neutral {
                        ShiftNeed::Either
                    } else if lvl == 0 {
                        ShiftNeed::Unshifted
                    } else {
                        ShiftNeed::Shifted
                    };
                    self.native.entry(sym).or_insert((kc, need));
                }
            }
            self.scratch_pool.reverse();
        }

        let pool_set: HashSet<u8> = self.scratch_pool.iter().copied().collect();
        self.ever_remapped.retain(|kc| pool_set.contains(kc));

        self.shift_kc = self
            .native
            .get(&XK_SHIFT_L)
            .map(|&(kc, _)| kc)
            .unwrap_or_else(|| x_keycode(KeyUsage::ShiftLeft));
    }

    pub fn slot(&self, keysym: u32) -> KeysymSlot {
        if let Some(&(keycode, shift)) = self.native.get(&keysym) {
            return KeysymSlot::Native { keycode, shift };
        }
        if let Some(&(keycode, _)) = self.mapped.get(&keysym) {
            return KeysymSlot::Scratch(keycode);
        }
        KeysymSlot::Unmapped(keysym)
    }

    pub const fn shift_keycode(&self) -> u8 {
        self.shift_kc
    }

    pub fn native_len(&self) -> usize {
        self.native.len()
    }

    pub fn scratch_pool_len(&self) -> usize {
        self.scratch_pool.len()
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn is_scratch_keycode(&self, kc: u8) -> bool {
        self.scratch_pool.contains(&kc)
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn ever_remapped_keycodes(&self) -> impl Iterator<Item = u8> + '_ {
        self.ever_remapped.iter().copied()
    }

    #[cfg(any(target_os = "linux", test))]
    pub fn take_remapped_keycodes(&mut self) -> Vec<u8> {
        self.mapped.clear();
        self.ever_remapped.drain().collect()
    }

    /// Plans a `TextCommit` into minimal synchronous `TextWave`s before touching X11,
    /// temporarily masking any physically held `Ctrl`/`Alt`/`Meta` modifiers in
    /// `held_non_shift_mods` across the commit.
    pub fn plan(
        &mut self,
        text: &str,
        held_keycodes: &HashSet<u8>,
        held_shifts: &[u8],
        held_non_shift_mods: &[u8],
    ) -> TextPlan {
        let steps = plan_text_commit(text);
        let mut waves = Vec::new();
        let mut current = TextWave::default();
        let mut pinned: HashSet<u8> = HashSet::new();
        let mut vshift = VirtualShift::Physical;
        let mut needs_unmasked_shift = false;
        let mut newly_used_scratch = false;

        let enter_kc = x_keycode(KeyUsage::Enter);
        let tab_kc = x_keycode(KeyUsage::Tab);

        for step in steps {
            match step {
                TextStep::Return => {
                    vshift.transition(
                        ShiftNeed::Unshifted,
                        self.shift_kc,
                        held_shifts,
                        &mut current.strokes,
                    );
                    current
                        .strokes
                        .extend(tap_strokes(enter_kc, held_keycodes.contains(&enter_kc)));
                }
                TextStep::Tab => {
                    vshift.transition(
                        ShiftNeed::Unshifted,
                        self.shift_kc,
                        held_shifts,
                        &mut current.strokes,
                    );
                    current
                        .strokes
                        .extend(tap_strokes(tab_kc, held_keycodes.contains(&tab_kc)));
                }
                TextStep::Char(c) => {
                    let ks = unicode_to_keysym(c);
                    match self.slot(ks) {
                        KeysymSlot::Native { keycode, shift } => {
                            if matches!(shift, ShiftNeed::Unshifted | ShiftNeed::Shifted) {
                                needs_unmasked_shift = true;
                            }
                            vshift.transition(
                                shift,
                                self.shift_kc,
                                held_shifts,
                                &mut current.strokes,
                            );
                            current
                                .strokes
                                .extend(tap_strokes(keycode, held_keycodes.contains(&keycode)));
                        }
                        KeysymSlot::Scratch(kc) => {
                            if is_cased_keysym(ks) {
                                needs_unmasked_shift = true;
                            }
                            self.tick += 1;
                            if let Some((_, t)) = self.mapped.get_mut(&ks) {
                                *t = self.tick;
                            }
                            pinned.insert(kc);
                            current
                                .strokes
                                .extend(tap_strokes(kc, held_keycodes.contains(&kc)));
                        }
                        KeysymSlot::Unmapped(unmapped_ks) => {
                            let Some((kc, evicted)) = self.allocate_scratch(
                                unmapped_ks,
                                &mut pinned,
                                &mut waves,
                                &mut current,
                                &mut vshift,
                                held_shifts,
                            ) else {
                                continue;
                            };
                            if is_cased_keysym(unmapped_ks) {
                                needs_unmasked_shift = true;
                            }
                            if self.ever_remapped.insert(kc) {
                                newly_used_scratch = true;
                            }
                            if evicted {
                                current.needs_pre_sync = true;
                            }
                            pinned.insert(kc);
                            current.remaps.push((kc, unmapped_ks));
                            current
                                .strokes
                                .extend(tap_strokes(kc, held_keycodes.contains(&kc)));
                        }
                    }
                }
            }
        }

        vshift.restore(self.shift_kc, held_shifts, &mut current.strokes);
        if !current.remaps.is_empty() || !current.strokes.is_empty() {
            waves.push(current);
        }

        // Temporarily mask held Ctrl/Alt/Meta around the entire commit so TextCommit
        // never triggers unintended shortcuts (e.g. Ctrl+C / Ctrl+H).
        if !waves.is_empty() && !held_non_shift_mods.is_empty() {
            let mut prefix: Vec<KeyStroke> = held_non_shift_mods
                .iter()
                .map(|&kc| KeyStroke::Release(kc))
                .collect();
            prefix.append(&mut waves[0].strokes);
            waves[0].strokes = prefix;

            if let Some(last) = waves.last_mut() {
                for &kc in held_non_shift_mods {
                    last.strokes.push(KeyStroke::Press(kc));
                }
            }
        }

        TextPlan {
            waves,
            needs_unmasked_shift,
            newly_used_scratch,
        }
    }

    /// Allocates a scratch keycode for `keysym`, returning `(keycode, evicted_existing)`.
    fn allocate_scratch(
        &mut self,
        keysym: u32,
        pinned: &mut HashSet<u8>,
        waves: &mut Vec<TextWave>,
        current: &mut TextWave,
        vshift: &mut VirtualShift,
        held_shifts: &[u8],
    ) -> Option<(u8, bool)> {
        if self.scratch_pool.is_empty() {
            return None;
        }
        // Prefer an unallocated slot in `scratch_pool`.
        if let Some(free_kc) = self
            .scratch_pool
            .iter()
            .copied()
            .find(|kc| !self.mapped.values().any(|&(used, _)| used == *kc))
        {
            self.tick += 1;
            self.mapped.insert(keysym, (free_kc, self.tick));
            return Some((free_kc, false));
        }

        // Otherwise evict the least-recently-used slot not already pinned by `current`.
        let evict = self
            .mapped
            .iter()
            .filter(|(_, &(kc, _))| !pinned.contains(&kc))
            .min_by_key(|(_, &(_, t))| t)
            .map(|(&old_ks, &(kc, _))| (old_ks, kc));

        let (old_ks, kc) = match evict {
            Some(pair) => pair,
            None => {
                // Every scratch slot is pinned by `current`: close this wave cleanly and start a
                // fresh wave before evicting the globally least-recently-used slot.
                vshift.restore(self.shift_kc, held_shifts, &mut current.strokes);
                waves.push(std::mem::take(current));
                pinned.clear();
                self.mapped
                    .iter()
                    .min_by_key(|(_, &(_, t))| t)
                    .map(|(&old_ks, &(kc, _))| (old_ks, kc))?
            }
        };

        self.mapped.remove(&old_ks);
        self.tick += 1;
        self.mapped.insert(keysym, (kc, self.tick));
        Some((kc, true))
    }
}

/// Live X11 keyboard mapping owner: pairs [`TextKeymap`] with `GetKeyboardMapping`,
/// external `MappingNotify` refresh, batched `ChangeKeyboardMapping`, and crash-recovery
/// persistence (`repeat_saved` + `SAFE_SCRATCH` keycodes) in `$RUNTIME/keymap`.
#[cfg(target_os = "linux")]
pub(crate) struct ScratchKeymap {
    min_kc: u8,
    max_kc: u8,
    per: usize,
    keymap: TextKeymap,
    path: PathBuf,
    repeat_saved: [u8; 32],
}

#[cfg(target_os = "linux")]
impl ScratchKeymap {
    /// Opens the keymap manager, recovers any scratch keycodes (strictly within `SAFE_SCRATCH`)
    /// and persisted `repeat_saved` mask from a previous unclean shutdown, disables core
    /// autorepeat, and immediately persists `repeat_saved` for future crash recovery.
    pub(crate) fn open(
        conn: &RustConnection,
        path: PathBuf,
        current_repeat: [u8; 32],
    ) -> Result<Self, String> {
        let min_kc = conn.setup().min_keycode;
        let max_kc = conn.setup().max_keycode;
        let mut recovered = RecoveryState::default();
        match std::fs::read_to_string(&path) {
            Ok(old) => {
                recovered = parse_recovery_state(&old);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }

        let repeat_saved = recovered.repeat_saved.unwrap_or(current_repeat);
        let mut me = Self {
            min_kc,
            max_kc,
            per: 0,
            keymap: TextKeymap::new(),
            path,
            repeat_saved,
        };

        if !recovered.scratch_keycodes.is_empty() {
            me.load(conn)?;
            if me.per > 0 {
                let empty = vec![0u32; me.per];
                for kc in recovered.scratch_keycodes {
                    if SAFE_SCRATCH.contains(&kc) && (min_kc..=max_kc).contains(&kc) {
                        sent(conn.change_keyboard_mapping(1, kc, me.per as u8, &empty));
                    }
                }
                conn.sync().map_err(|e| format!("recovering keymap: {e}"))?;
            }
        }
        me.load(conn)?;
        // Persist `repeat_saved` immediately so even a crash before the first Unicode commit
        // preserves the user's original autorepeat mask.
        me.persist_used();
        Ok(me)
    }

    pub(crate) fn repeat_saved(&self) -> &[u8; 32] {
        &self.repeat_saved
    }

    pub(crate) fn load(&mut self, conn: &RustConnection) -> Result<(), String> {
        if self.max_kc < self.min_kc {
            return Err(format!(
                "invalid X11 keycode range {}..={}",
                self.min_kc, self.max_kc
            ));
        }
        // Compute total count in `usize` to avoid `u8` overflow when `min_kc == 0 && max_kc == 255`.
        let total = usize::from(self.max_kc) - usize::from(self.min_kc) + 1;
        let mut keysyms = Vec::new();
        let mut per = 0usize;
        let mut offset = 0usize;
        while offset < total {
            let chunk = (total - offset).min(usize::from(u8::MAX)) as u8;
            let first = (usize::from(self.min_kc) + offset) as u8;
            let reply = conn
                .get_keyboard_mapping(first, chunk)
                .map_err(|e| e.to_string())?
                .reply()
                .map_err(|e| e.to_string())?;
            let chunk_per = usize::from(reply.keysyms_per_keycode);
            if offset == 0 {
                per = chunk_per;
                keysyms = reply.keysyms;
            } else if chunk_per == per {
                keysyms.extend_from_slice(&reply.keysyms);
            } else {
                break;
            }
            offset += usize::from(chunk);
        }
        self.per = per;
        self.keymap
            .load_from_mapping(self.min_kc, self.per, &keysyms);
        log::info!(
            "text keymap: {} native keysyms, {} spare keycodes, shift_kc={}",
            self.keymap.native_len(),
            self.keymap.scratch_pool_len(),
            self.keymap.shift_keycode(),
        );
        Ok(())
    }

    pub(crate) fn is_scratch_keycode(&self, kc: u8) -> bool {
        self.keymap.is_scratch_keycode(kc)
    }

    pub(crate) fn shift_keycode(&self) -> u8 {
        self.keymap.shift_keycode()
    }

    pub(crate) fn plan_text_commit(
        &mut self,
        text: &str,
        held_keycodes: &HashSet<u8>,
        held_shifts: &[u8],
        held_non_shift_mods: &[u8],
    ) -> TextPlan {
        self.keymap
            .plan(text, held_keycodes, held_shifts, held_non_shift_mods)
    }

    /// Sends all scratch remaps for one wave back-to-back, followed by ONE `conn.sync()` and
    /// ONE `MAPPING_SETTLE` sleep.
    pub(crate) fn apply_remaps(&self, conn: &RustConnection, remaps: &[(u8, u32)]) {
        if remaps.is_empty() || self.per == 0 {
            return;
        }
        let mut row = vec![0u32; self.per];
        for &(kc, keysym) in remaps {
            row.fill(keysym);
            sent(conn.change_keyboard_mapping(1, kc, self.per as u8, &row));
        }
        if let Err(e) = conn.sync() {
            log::error!("scratch keymap sync failed: {e}");
            return;
        }
        std::thread::sleep(MAPPING_SETTLE);
    }

    /// Persists `repeat_saved` and all scratch keycodes remapped since startup for crash recovery.
    pub(crate) fn persist_used(&self) {
        let used: Vec<u8> = self.keymap.ever_remapped_keycodes().collect();
        let text = format_recovery_state(&self.repeat_saved, &used);
        if let Err(e) = crate::session::private_file(&self.path, text.as_bytes()) {
            log::warn!("{}: {e}", self.path.display());
        }
    }

    /// Restores every remapped spare keycode to empty and removes the recovery file.
    pub(crate) fn restore(&mut self, conn: &RustConnection) {
        if self.per > 0 {
            let empty = vec![0u32; self.per];
            for kc in self.keymap.take_remapped_keycodes() {
                if SAFE_SCRATCH.contains(&kc) {
                    sent(conn.change_keyboard_mapping(1, kc, self.per as u8, &empty));
                }
            }
        }
        if let Err(e) = conn.sync() {
            log::error!("scratch keymap restore failed: {e}");
        }
        if let Err(e) = std::fs::remove_file(&self.path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::error!("{}: {e}", self.path.display());
            }
        }
    }
}
