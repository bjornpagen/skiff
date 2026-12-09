//! X11 non-physical text injection (`TextCommit`, `TextDelete`) via native keymap lookup
//! and batched wave-planned spare keycodes for out-of-layout Unicode keysyms.
//!
//! Normalizes `\r\n` -> `\n` (stripping lone `\r`), maps `\n` -> Return and `\t` -> Tab
//! while preserving physically held Return/Tab/Backspace/Delete and character/Shift state,
//! and isolates spare-keycode remapping, `MAPPING_SETTLE`, and crash-recovery `keymap`
//! strictly inside `src/x11/`.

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
use x11rb::protocol::xproto::{self, ConnectionExt as _};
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
///
/// @limitKind provisional
/// @owner voxl X11 text injector (src/x11/text.rs, ScratchKeymap::apply_remaps)
/// @unit milliseconds
/// @scope one batch of scratch keycode remaps in a TextWave
/// @guards without a settle window, X11 clients can translate the following XTEST KeyPress using
///   their stale pre-MappingNotify keymap and drop or mis-type the out-of-layout Unicode character
/// @measure inject out-of-layout Unicode symbols into terminal, browser, and GTK/Qt apps on
///   metis-box at 0, 1, 2, 4, and 8 ms settle windows until zero mis-translations occur
/// @origin carried from 5991891:src/input.rs (upstream unmeasured settle delay)
/// @recorded 2026-12-09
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

/// Produces a tap on `keycode` that preserves its physical held state:
/// if already physically held, emits `[Release, Press]`; otherwise `[Press, Release]`.
pub const fn tap_strokes(keycode: u8, physically_held: bool) -> [KeyStroke; 2] {
    if physically_held {
        [KeyStroke::Release(keycode), KeyStroke::Press(keycode)]
    } else {
        [KeyStroke::Press(keycode), KeyStroke::Release(keycode)]
    }
}

/// Shift state required to produce a keysym from its native X11 keycode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShiftNeed {
    /// Keycode produces the same keysym with or without Shift (`l1 == 0 || l0 == l1`).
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
}

/// Complete wave-planned execution IR for one `TextCommit`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPlan {
    pub waves: Vec<TextWave>,
    /// True if any native character used `ShiftNeed::Unshifted` or `ShiftNeed::Shifted`,
    /// so active CapsLock (`ModMask::LOCK`) must be temporarily cleared during execution.
    pub needs_unmasked_shift: bool,
    /// True if at least one scratch keycode was remapped for the first time since startup.
    pub newly_used_scratch: bool,
}

/// Virtual Shift state during planning of one wave so illegal double-press / unbalanced-release
/// transitions cannot be expressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VirtualShift {
    /// Server Shift state matches the physically `held_shifts` slice.
    Physical,
    /// All physically held Shift keys have been temporarily released (only valid when
    /// `!held_shifts.is_empty()`).
    ReleasedPhysical,
    /// No physical Shift keys were held, and synthetic `shift_kc` is currently pressed.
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
///
/// Uses a monotonic logical `tick` counter (never wall-clock time) for LRU scratch eviction,
/// resolves printable keysyms against the native layout first, and batches out-of-layout
/// Unicode remaps into minimal waves without ever evicting a keycode pinned in the same wave.
#[derive(Clone, Debug)]
pub struct TextKeymap {
    native: HashMap<u32, (u8, ShiftNeed)>,
    shift_kc: u8,
    scratch_pool: Vec<u8>,
    /// Active scratch mappings: `keysym -> (keycode, last_used_tick)`.
    mapped: HashMap<u32, (u8, u64)>,
    /// Every scratch keycode remapped at least once since startup (for crash-recovery persistence
    /// and clean shutdown restoration).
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
    ///
    /// Preserves any previously mapped scratch slot whose row is still uniformly mapped to its
    /// keysym (e.g. after a targeted `xmodmap` edit), while cleanly dropping slots cleared or
    /// reassigned by a full layout reload (`setxkbmap`).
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
                let kc = min_kc.wrapping_add(i as u8);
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
                let shift_neutral = l1 == 0 || l0 == l1;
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

    /// Plans a `TextCommit` into minimal synchronous `TextWave`s before touching X11.
    pub fn plan(
        &mut self,
        text: &str,
        held_keycodes: &HashSet<u8>,
        held_shifts: &[u8],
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
                            let Some(kc) = self.allocate_scratch(
                                unmapped_ks,
                                &mut pinned,
                                &mut waves,
                                &mut current,
                                &mut vshift,
                                held_shifts,
                            ) else {
                                continue;
                            };
                            if self.ever_remapped.insert(kc) {
                                newly_used_scratch = true;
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

        TextPlan {
            waves,
            needs_unmasked_shift,
            newly_used_scratch,
        }
    }

    fn allocate_scratch(
        &mut self,
        keysym: u32,
        pinned: &mut HashSet<u8>,
        waves: &mut Vec<TextWave>,
        current: &mut TextWave,
        vshift: &mut VirtualShift,
        held_shifts: &[u8],
    ) -> Option<u8> {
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
            return Some(free_kc);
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
        Some(kc)
    }
}

/// Live X11 keyboard mapping owner: pairs [`TextKeymap`] with `GetKeyboardMapping`,
/// non-blocking external `MappingNotify` refresh, batched `ChangeKeyboardMapping`, and
/// crash-recovery persistence in `/run/voxl/keymap`.
#[cfg(target_os = "linux")]
pub(crate) struct ScratchKeymap {
    min_kc: u8,
    max_kc: u8,
    per: usize,
    keymap: TextKeymap,
    path: PathBuf,
}

#[cfg(target_os = "linux")]
impl ScratchKeymap {
    pub(crate) fn open(conn: &RustConnection, path: PathBuf) -> Result<Self, String> {
        let min_kc = conn.setup().min_keycode;
        let max_kc = conn.setup().max_keycode;
        let mut me = Self {
            min_kc,
            max_kc,
            per: 0,
            keymap: TextKeymap::new(),
            path,
        };
        // Undo scratch remaps left behind by an unclean previous shutdown.
        match std::fs::read_to_string(&me.path) {
            Ok(old) => {
                me.load(conn)?;
                if me.per > 0 {
                    let empty = vec![0u32; me.per];
                    for word in old.split_whitespace() {
                        if let Ok(kc) = word.parse::<u8>() {
                            if (min_kc..=max_kc).contains(&kc) {
                                sent(conn.change_keyboard_mapping(1, kc, me.per as u8, &empty));
                            }
                        }
                    }
                    conn.sync().map_err(|e| format!("recovering keymap: {e}"))?;
                }
                let _ = std::fs::remove_file(&me.path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", me.path.display())),
        }
        me.load(conn)?;
        Ok(me)
    }

    fn load(&mut self, conn: &RustConnection) -> Result<(), String> {
        let count = self.max_kc - self.min_kc + 1;
        let reply = conn
            .get_keyboard_mapping(self.min_kc, count)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        self.per = usize::from(reply.keysyms_per_keycode);
        self.keymap
            .load_from_mapping(self.min_kc, self.per, &reply.keysyms);
        log::info!(
            "text keymap: {} native keysyms, {} spare keycodes, shift_kc={}",
            self.keymap.native_len(),
            self.keymap.scratch_pool_len(),
            self.keymap.shift_keycode(),
        );
        Ok(())
    }

    /// Drains queued X11 events without blocking and reloads the native keymap if an external
    /// `MappingNotify(Keyboard)` occurred (ignoring single-keycode remaps on our scratch pool).
    pub(crate) fn refresh_if_changed(&mut self, conn: &RustConnection) {
        let mut external_keyboard_change = false;
        loop {
            match conn.poll_for_event() {
                Ok(Some(event)) => {
                    if let x11rb::protocol::Event::MappingNotify(ev) = event {
                        let is_self_scratch = ev.request == xproto::Mapping::KEYBOARD
                            && ev.count == 1
                            && self.keymap.is_scratch_keycode(ev.first_keycode);
                        if ev.request == xproto::Mapping::KEYBOARD && !is_self_scratch {
                            external_keyboard_change = true;
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    log::warn!("polling X11 events for MappingNotify failed: {e}");
                    break;
                }
            }
        }
        if external_keyboard_change {
            if let Err(e) = self.load(conn) {
                log::warn!("reloading X11 keyboard mapping failed: {e}");
            }
        }
    }

    pub(crate) fn shift_keycode(&self) -> u8 {
        self.keymap.shift_keycode()
    }

    pub(crate) fn plan_text_commit(
        &mut self,
        text: &str,
        held_keycodes: &HashSet<u8>,
        held_shifts: &[u8],
    ) -> TextPlan {
        self.keymap.plan(text, held_keycodes, held_shifts)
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

    /// Persists the set of scratch keycodes remapped since startup for crash recovery.
    pub(crate) fn persist_used(&self) {
        let mut used: Vec<u8> = self.keymap.ever_remapped_keycodes().collect();
        used.sort_unstable();
        let text: Vec<String> = used.into_iter().map(|k| k.to_string()).collect();
        if let Err(e) = crate::session::private_file(&self.path, text.join(" ").as_bytes()) {
            log::warn!("{}: {e}", self.path.display());
        }
    }

    /// Restores every remapped spare keycode to empty and removes the scratch file.
    pub(crate) fn restore(&mut self, conn: &RustConnection) {
        if self.per > 0 {
            let empty = vec![0u32; self.per];
            for kc in self.keymap.take_remapped_keycodes() {
                sent(conn.change_keyboard_mapping(1, kc, self.per as u8, &empty));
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
