//! X11 non-physical text injection (`TextCommit`, `TextDelete`) via LRU spare keycodes.
//!
//! Normalizes `\r\n` -> `\n` (stripping lone `\r`), maps `\n` -> Return and `\t` -> Tab
//! while preserving physically held Return/Tab/Backspace/Delete state, and isolates
//! spare-keycode remapping, `MAPPING_SETTLE`, and crash-recovery `keymap` strictly inside
//! `src/x11/`.

#[cfg(target_os = "linux")]
use super::connection::sent;
use super::keys::KeyStroke;
#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};
#[cfg(target_os = "linux")]
use x11rb::connection::Connection;
#[cfg(target_os = "linux")]
use x11rb::protocol::xproto::ConnectionExt as _;
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;
#[cfg(target_os = "linux")]
use x11rb::wrapper::ConnectionExt as _;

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

/// X11 keycodes (`evdev + 8`) outside Chromium's DOM code table, safe for temporary remapping.
#[cfg(target_os = "linux")]
const SAFE_SCRATCH: &[u8] = &[
    92, 109, 120, 126, 138, 147, 149, 153, 154, 155, 156, 157, 159, 161, 162, 165, 168, 170, 178,
    183, 184, 185, 186, 203, 204, 205, 206, 207, 208, 210, 211, 213, 219, 220, 221, 222, 223, 224,
    226, 227, 228, 229, 230, 231, 234, 235, 244, 245, 246, 247, 248, 249, 250, 251, 253, 254, 255,
];

/// Time for X11 clients to process `MappingNotify` after remapping a spare keycode.
#[cfg(target_os = "linux")]
const MAPPING_SETTLE: Duration = Duration::from_millis(8);

/// LRU pool of spare X11 keycodes used exclusively for `TextCommit` characters.
#[cfg(target_os = "linux")]
pub(crate) struct ScratchKeymap {
    min_kc: u8,
    per: usize,
    scratch: Vec<u8>,
    mapped: HashMap<u32, (u8, Instant)>,
    path: PathBuf,
}

#[cfg(target_os = "linux")]
impl ScratchKeymap {
    pub(crate) fn open(conn: &RustConnection, path: PathBuf) -> Result<Self, String> {
        let min_kc = conn.setup().min_keycode;
        let max_kc = conn.setup().max_keycode;
        let mut me = Self {
            min_kc,
            per: 0,
            scratch: Vec::new(),
            mapped: HashMap::new(),
            path,
        };
        // Undo scratch remaps left behind by an unclean previous shutdown.
        match std::fs::read_to_string(&me.path) {
            Ok(old) => {
                me.load(conn, max_kc)?;
                for word in old.split_whitespace() {
                    if let Ok(kc) = word.parse::<u8>() {
                        if (min_kc..=max_kc).contains(&kc) {
                            sent(conn.change_keyboard_mapping(
                                1,
                                kc,
                                me.per as u8,
                                &vec![0; me.per],
                            ));
                        }
                    }
                }
                conn.sync().map_err(|e| format!("recovering keymap: {e}"))?;
                let _ = std::fs::remove_file(&me.path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", me.path.display())),
        }
        me.load(conn, max_kc)?;
        Ok(me)
    }

    fn load(&mut self, conn: &RustConnection, max_kc: u8) -> Result<(), String> {
        let count = max_kc - self.min_kc + 1;
        let reply = conn
            .get_keyboard_mapping(self.min_kc, count)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        self.per = usize::from(reply.keysyms_per_keycode);
        self.scratch.clear();
        for i in 0..usize::from(count) {
            let kc = self.min_kc + i as u8;
            let row = &reply.keysyms[i * self.per..(i + 1) * self.per];
            if row.iter().all(|&s| s == 0) && SAFE_SCRATCH.contains(&kc) {
                self.scratch.push(kc);
            }
        }
        self.scratch.reverse();
        log::info!("text scratch pool: {} spare keycodes", self.scratch.len());
        Ok(())
    }

    /// Returns a spare keycode whose every shift level is mapped to `keysym`.
    pub(crate) fn keycode_for(&mut self, conn: &RustConnection, keysym: u32) -> Option<u8> {
        if let Some((kc, t)) = self.mapped.get_mut(&keysym) {
            *t = Instant::now();
            return Some(*kc);
        }
        if self.scratch.is_empty() || self.per == 0 {
            return None;
        }
        let kc = match self.scratch.get(self.mapped.len()) {
            Some(&free) => free,
            None => {
                let (&old, &(kc, _)) = self.mapped.iter().min_by_key(|(_, (_, t))| *t)?;
                self.mapped.remove(&old);
                kc
            }
        };
        let row = vec![keysym; self.per];
        let res = conn
            .change_keyboard_mapping(1, kc, self.per as u8, &row)
            .map_err(x11rb::errors::ReplyError::from)
            .and_then(|_| conn.sync());
        if let Err(e) = res {
            log::error!("scratch keysym {keysym:#x} not mapped: {e}");
            return None;
        }
        std::thread::sleep(MAPPING_SETTLE);
        self.mapped.insert(keysym, (kc, Instant::now()));
        let used: Vec<String> = self.mapped.values().map(|(k, _)| k.to_string()).collect();
        if let Err(e) = crate::session::private_file(&self.path, used.join(" ").as_bytes()) {
            log::warn!("{}: {e}", self.path.display());
        }
        Some(kc)
    }

    /// Restores every remapped spare keycode to empty and removes the scratch file.
    pub(crate) fn restore(&mut self, conn: &RustConnection) {
        for (_, (kc, _)) in std::mem::take(&mut self.mapped) {
            sent(conn.change_keyboard_mapping(1, kc, self.per as u8, &vec![0; self.per]));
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
