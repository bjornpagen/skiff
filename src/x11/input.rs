//! X11 input injector implementing `crate::event::Inject` over XTEST, XKB, and XI2 scroll.

use super::connection::sent;
use super::desktop::ClipboardHandle;
use super::keys::{
    caps_lock_active, plan_key, repeat_off, set_caps_lock, set_repeat, sync_locks, x_keycode,
    KeyStroke,
};
use super::pointer::{point_to_x11, x11_button, ScrollAccumulator, SmoothScroll};
use super::text::{tap_strokes, ScratchKeymap};
use crate::event::{DesktopInput, Inject, Input};
use crate::keys::KeyUsage;
use crate::protocol::{
    ButtonState, Key, KeyState, KeyboardEnter, PointerFrame, TextCommit, TextDelete,
};
use std::collections::HashSet;
use std::path::PathBuf;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

struct Injector {
    conn: RustConnection,
    root: u32,
    screen_w: u32,
    screen_h: u32,
    repeat_saved: [u8; 32],
    held_keys: HashSet<KeyUsage>,
    held_buttons: [bool; 16],
    scroll: ScrollAccumulator,
    smooth: SmoothScroll,
    scratch: ScratchKeymap,
    clipboard: ClipboardHandle,
}

impl Injector {
    fn open(display: &str, clipboard: ClipboardHandle, keymap: PathBuf) -> Result<Self, String> {
        let (conn, n) = RustConnection::connect(Some(display)).map_err(|e| e.to_string())?;
        let (root, screen_w, screen_h) = {
            let s = &conn.setup().roots[n];
            (
                s.root,
                u32::from(s.width_in_pixels),
                u32::from(s.height_in_pixels),
            )
        };
        let repeat_saved = repeat_off(&conn)?;
        let smooth = SmoothScroll::detect(&conn)?;
        log::info!(
            "X11 smooth scrolling via XTEST device {} (axes {}/{})",
            smooth.device,
            smooth.vaxis,
            smooth.haxis
        );
        let scratch = ScratchKeymap::open(&conn, keymap)?;
        Ok(Self {
            conn,
            root,
            screen_w,
            screen_h,
            repeat_saved,
            held_keys: HashSet::new(),
            held_buttons: [false; 16],
            scroll: ScrollAccumulator::new(),
            smooth,
            scratch,
            clipboard,
        })
    }

    fn fake(&self, ty: u8, detail: u8, x: i16, y: i16) {
        sent(
            self.conn
                .xtest_fake_input(ty, detail, x11rb::CURRENT_TIME, self.root, x, y, 0),
        );
    }

    fn stroke(&self, s: KeyStroke) {
        match s {
            KeyStroke::Press(kc) => self.fake(xproto::KEY_PRESS_EVENT, kc, 0, 0),
            KeyStroke::Release(kc) => self.fake(xproto::KEY_RELEASE_EVENT, kc, 0, 0),
        }
    }

    fn refresh_bounds(&mut self) {
        if let Ok(cookie) = self.conn.get_geometry(self.root) {
            if let Ok(geom) = cookie.reply() {
                self.screen_w = u32::from(geom.width);
                self.screen_h = u32::from(geom.height);
            }
        }
    }

    fn handle_pointer(&mut self, frame: PointerFrame) {
        if let Some(pt) = frame.at() {
            if (pt.x() >> 8) >= self.screen_w || (pt.y() >> 8) >= self.screen_h {
                self.refresh_bounds();
            }
            let (x, y) = point_to_x11(pt, self.screen_w, self.screen_h);
            self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y);
        }
        for ch in frame.buttons() {
            let num = x11_button(ch.button);
            let want = ch.state == ButtonState::Pressed;
            if self.held_buttons[usize::from(num)] == want {
                continue;
            }
            self.held_buttons[usize::from(num)] = want;
            let ty = if want {
                xproto::BUTTON_PRESS_EVENT
            } else {
                xproto::BUTTON_RELEASE_EVENT
            };
            self.fake(ty, num, 0, 0);
        }
        if let Some(scroll) = frame.scroll() {
            if let Some((hx, vy)) = self.scroll.step(scroll) {
                self.smooth.send(&self.conn, vy, hx);
            }
        }
    }

    fn handle_keyboard_enter(&mut self, enter: KeyboardEnter) {
        for &usage in enter.pressed() {
            if self.held_keys.insert(usage) {
                self.stroke(KeyStroke::Press(x_keycode(usage)));
            }
        }
        if let Err(e) = sync_locks(&self.conn, enter.locked()) {
            log::warn!("XKB lock sync failed: {e}");
        }
    }

    fn handle_key(&mut self, key: Key) {
        match key.state {
            KeyState::Pressed => {
                if !self.held_keys.insert(key.usage) {
                    return;
                }
            }
            KeyState::Repeated => {
                if !self.held_keys.contains(&key.usage) {
                    return;
                }
            }
            KeyState::Released => {
                if !self.held_keys.remove(&key.usage) {
                    return;
                }
            }
        }
        for s in plan_key(key) {
            self.stroke(s);
        }
    }

    fn tap_usage(&self, usage: KeyUsage) {
        let kc = x_keycode(usage);
        let held = self.held_keys.contains(&usage);
        for s in tap_strokes(kc, held) {
            self.stroke(s);
        }
    }

    fn handle_text_commit(&mut self, commit: TextCommit) {
        self.scratch.refresh_if_changed(&self.conn);

        let held_keycodes: HashSet<u8> = self.held_keys.iter().map(|&u| x_keycode(u)).collect();
        let mut held_shifts = Vec::with_capacity(2);
        for usage in [KeyUsage::ShiftLeft, KeyUsage::ShiftRight] {
            if self.held_keys.contains(&usage) {
                held_shifts.push(x_keycode(usage));
            }
        }
        let shift_kc = self.scratch.shift_keycode();
        if held_keycodes.contains(&shift_kc) && !held_shifts.contains(&shift_kc) {
            held_shifts.push(shift_kc);
        }

        let plan = self
            .scratch
            .plan_text_commit(commit.as_str(), &held_keycodes, &held_shifts);
        if plan.waves.is_empty() {
            return;
        }

        let restore_caps_lock = if plan.needs_unmasked_shift {
            match caps_lock_active(&self.conn) {
                Ok(true) => {
                    if let Err(e) = set_caps_lock(&self.conn, false) {
                        log::warn!("clearing CapsLock before TextCommit failed: {e}");
                        false
                    } else {
                        true
                    }
                }
                Ok(false) => false,
                Err(e) => {
                    log::warn!("querying XKB CapsLock state failed: {e}");
                    false
                }
            }
        } else {
            false
        };

        let mut persisted = false;
        for (idx, wave) in plan.waves.iter().enumerate() {
            if !wave.remaps.is_empty() {
                if idx > 0 {
                    // Close the async eviction race: ensure the X server has processed the
                    // previous wave's keystrokes before remapping any scratch keycode.
                    if let Err(e) = self.conn.sync() {
                        log::error!("text wave sync before remap failed: {e}");
                    }
                }
                if plan.newly_used_scratch && !persisted {
                    self.scratch.persist_used();
                    persisted = true;
                }
                self.scratch.apply_remaps(&self.conn, &wave.remaps);
            }
            for &stroke in &wave.strokes {
                self.stroke(stroke);
            }
        }

        if restore_caps_lock {
            if let Err(e) = set_caps_lock(&self.conn, true) {
                log::warn!("restoring CapsLock after TextCommit failed: {e}");
            }
        }
    }

    fn handle_text_delete(&self, delete: TextDelete) {
        for _ in 0..delete.before() {
            self.tap_usage(KeyUsage::Backspace);
        }
        for _ in 0..delete.after() {
            self.tap_usage(KeyUsage::Delete);
        }
    }

    fn release_all(&mut self) {
        for usage in std::mem::take(&mut self.held_keys) {
            self.stroke(KeyStroke::Release(x_keycode(usage)));
        }
        for b in 1..self.held_buttons.len() {
            if self.held_buttons[b] {
                self.held_buttons[b] = false;
                self.fake(xproto::BUTTON_RELEASE_EVENT, b as u8, 0, 0);
            }
        }
        self.scroll.reset();
    }
}

impl Inject for Injector {
    fn inject(&mut self, ev: DesktopInput) {
        match ev {
            DesktopInput::Pointer(frame) => self.handle_pointer(frame),
            DesktopInput::KeyboardEnter(enter) => self.handle_keyboard_enter(enter),
            DesktopInput::Key(key) => self.handle_key(key),
            DesktopInput::TextCommit(commit) => self.handle_text_commit(commit),
            DesktopInput::TextDelete(delete) => self.handle_text_delete(delete),
            DesktopInput::Selection(sel) => self.clipboard.set_blocking(sel),
            DesktopInput::ReleaseAll => self.release_all(),
        }
    }

    fn flush(&mut self) {
        sent(self.conn.flush());
    }

    fn finish(&mut self) {
        self.release_all();
        self.scratch.restore(&self.conn);
        if let Err(e) = set_repeat(&self.conn, &self.repeat_saved) {
            log::error!("key repeat restore failed: {e}");
        }
        if let Err(e) = self.conn.sync() {
            log::error!("final X11 input sync failed: {e}");
        }
    }
}

/// Spawns the X11 input injection thread.
pub fn spawn(display: &str, clipboard: ClipboardHandle, keymap: PathBuf) -> Result<Input, String> {
    let inj = Injector::open(display, clipboard, keymap)?;
    crate::event::spawn(move || inj)
}
