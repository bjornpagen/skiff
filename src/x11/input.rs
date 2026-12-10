//! X11 input injector implementing [`crate::event::Inject`] over XTEST, XKB, multi-tier
//! scrolling (XI2 / uinput hi-res / discrete buttons 4–7), and shared `/dev/uinput` Apple
//! Pencil Pro tablet support (with core-pointer fallback when `/dev/uinput` is unavailable).

use super::connection::sent;
use super::keys::{
    caps_lock_active, plan_key, repeat_off, set_caps_lock, set_repeat, sync_locks, x_keycode,
    KeyStroke,
};
use super::pointer::{
    point_to_x11, x11_button, DiscreteWheelAccumulator, ScrollAccumulator, SmoothScroll,
};
use super::text::{tap_strokes, ScratchKeymap};
use crate::event::{DesktopInput, Inject, Input};
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ButtonState, Key, KeyState, KeyboardEnter, PointerFrame, TabletButton, TabletFrame,
    TabletTip, TextCommit, TextDelete,
};
use crate::uinput::{VirtualPointer, VirtualTablet};
use std::collections::HashSet;
use std::path::PathBuf;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ChangeWindowAttributesAux, ConnectionExt as _, EventMask};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Non-Shift modifier keys temporarily masked during `TextCommit`.
const NON_SHIFT_MODIFIERS: [KeyUsage; 6] = [
    KeyUsage::ControlLeft,
    KeyUsage::ControlRight,
    KeyUsage::AltLeft,
    KeyUsage::AltRight,
    KeyUsage::MetaLeft,
    KeyUsage::MetaRight,
];

/// Algebraic X11 scroll strategy: uses the best mechanism available without requiring
/// any patched Xorg server.
enum ScrollMethod {
    Xi2Smooth(SmoothScroll),
    UinputHiRes(VirtualPointer),
    DiscreteButtons(DiscreteWheelAccumulator),
}

/// Core-pointer fallback state when `/dev/uinput` is unavailable (e.g. unprivileged container).
#[derive(Default)]
struct CorePointerTablet {
    tip_down: bool,
    stylus_down: [bool; 3],
}

/// Algebraic X11 stylus injection strategy: native kernel `/dev/uinput` tablet when
/// accessible, or clean core-pointer motion + primary/secondary button mapping otherwise.
enum TabletInjector {
    Uinput(VirtualTablet),
    CorePointer(CorePointerTablet),
}

struct Injector {
    conn: RustConnection,
    root: u32,
    screen_w: u32,
    screen_h: u32,
    held_keys: HashSet<KeyUsage>,
    held_buttons: [bool; 16],
    scroll: ScrollAccumulator,
    scroll_method: ScrollMethod,
    tablet: TabletInjector,
    scratch: ScratchKeymap,
    keymap_dirty: bool,
}

impl Injector {
    fn open(display: &str, keymap: PathBuf) -> Result<Self, String> {
        let (conn, n) = RustConnection::connect(Some(display)).map_err(|e| e.to_string())?;
        let (root, screen_w, screen_h) = {
            let s = &conn.setup().roots[n];
            (
                s.root,
                u32::from(s.width_in_pixels),
                u32::from(s.height_in_pixels),
            )
        };
        // Subscribe to root StructureNotify so `screen_w`/`screen_h` update immediately on
        // BOTH grow and shrink without extra round-trips.
        if let Err(e) = conn
            .change_window_attributes(
                root,
                &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
            )
            .map_err(x11rb::errors::ReplyError::from)
            .and_then(|ck| ck.check())
        {
            log::warn!("X11 input StructureNotify subscription failed: {e}");
        }

        let current_repeat = repeat_off(&conn)?;
        let scratch = ScratchKeymap::open(&conn, keymap, current_repeat)?;

        let scroll_method = match SmoothScroll::detect(&conn) {
            Ok(smooth) => {
                log::info!(
                    "X11 smooth scrolling via XI2 XTEST device {} (axes {}/{})",
                    smooth.device,
                    smooth.vaxis,
                    smooth.haxis
                );
                ScrollMethod::Xi2Smooth(smooth)
            }
            Err(_) => match VirtualPointer::open_hires_scroll() {
                Ok(vp) => {
                    log::info!("X11 smooth scrolling via /dev/uinput REL_WHEEL_HI_RES");
                    ScrollMethod::UinputHiRes(vp)
                }
                Err(e) => {
                    log::info!(
                        "X11 smooth scrolling unavailable ({e}); using discrete wheel buttons 4-7"
                    );
                    ScrollMethod::DiscreteButtons(DiscreteWheelAccumulator::new())
                }
            },
        };

        let tablet = match VirtualTablet::open() {
            Ok(vt) => {
                log::info!("X11 Apple Pencil / stylus injection via /dev/uinput");
                TabletInjector::Uinput(vt)
            }
            Err(e) => {
                log::info!(
                    "X11 /dev/uinput tablet unavailable ({e}); mapping stylus to core pointer"
                );
                TabletInjector::CorePointer(CorePointerTablet::default())
            }
        };

        Ok(Self {
            conn,
            root,
            screen_w,
            screen_h,
            held_keys: HashSet::new(),
            held_buttons: [false; 16],
            scroll: ScrollAccumulator::new(),
            scroll_method,
            tablet,
            scratch,
            keymap_dirty: false,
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

    fn set_core_button(&mut self, button: Button, want: bool) {
        let num = x11_button(button);
        if self.held_buttons[usize::from(num)] == want {
            return;
        }
        self.held_buttons[usize::from(num)] = want;
        let ty = if want {
            xproto::BUTTON_PRESS_EVENT
        } else {
            xproto::BUTTON_RELEASE_EVENT
        };
        self.fake(ty, num, 0, 0);
    }

    fn refresh_bounds(&mut self) {
        if let Ok(cookie) = self.conn.get_geometry(self.root) {
            if let Ok(geom) = cookie.reply() {
                self.screen_w = u32::from(geom.width);
                self.screen_h = u32::from(geom.height);
            }
        }
    }

    /// Non-blockingly drains root `ConfigureNotify` (updates `screen_w`/`screen_h` on both
    /// grow and shrink) and external `MappingNotify` events.
    fn drain_x11_events(&mut self) {
        loop {
            match self.conn.poll_for_event() {
                Ok(Some(event)) => {
                    if let Event::ConfigureNotify(ev) = event {
                        if ev.window == self.root {
                            self.screen_w = u32::from(ev.width);
                            self.screen_h = u32::from(ev.height);
                        }
                    } else if let Event::MappingNotify(ev) = event {
                        let is_self_scratch = ev.request == xproto::Mapping::KEYBOARD
                            && ev.count == 1
                            && self.scratch.is_scratch_keycode(ev.first_keycode);
                        if ev.request == xproto::Mapping::KEYBOARD && !is_self_scratch {
                            self.keymap_dirty = true;
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    log::warn!("polling X11 input events failed: {e}");
                    break;
                }
            }
        }
    }

    fn handle_pointer(&mut self, frame: PointerFrame) {
        self.drain_x11_events();
        if let Some(pt) = frame.at() {
            if (pt.x() >> 8) >= self.screen_w || (pt.y() >> 8) >= self.screen_h {
                self.refresh_bounds();
            }
            let (x, y) = point_to_x11(pt, self.screen_w, self.screen_h);
            self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y);
        }
        for ch in frame.buttons() {
            let want = ch.state == ButtonState::Pressed;
            self.set_core_button(ch.button, want);
        }
        if let Some(scroll) = frame.scroll() {
            if let Some((hx, vy)) = self.scroll.step(scroll) {
                match &mut self.scroll_method {
                    ScrollMethod::Xi2Smooth(smooth) => {
                        smooth.send(&self.conn, vy, hx);
                    }
                    ScrollMethod::UinputHiRes(vp) => {
                        vp.scroll_v120(hx, vy);
                    }
                    ScrollMethod::DiscreteButtons(acc) => {
                        let clicks = acc.step(hx, vy);
                        for (btn, count) in clicks {
                            for _ in 0..count {
                                self.fake(xproto::BUTTON_PRESS_EVENT, btn, 0, 0);
                                self.fake(xproto::BUTTON_RELEASE_EVENT, btn, 0, 0);
                            }
                        }
                    }
                }
            }
        }
    }

    fn handle_tablet(&mut self, frame: TabletFrame) {
        self.drain_x11_events();
        let (w, h) = (self.screen_w, self.screen_h);
        match &mut self.tablet {
            TabletInjector::Uinput(vt) => {
                vt.inject(&frame, w, h);
            }
            TabletInjector::CorePointer(_) => {
                self.handle_tablet_core_pointer(frame);
            }
        }
    }

    fn handle_tablet_core_pointer(&mut self, frame: TabletFrame) {
        match frame {
            TabletFrame::ProximityIn(prox) => {
                let pt = prox.pose.at();
                if (pt.x() >> 8) >= self.screen_w || (pt.y() >> 8) >= self.screen_h {
                    self.refresh_bounds();
                }
                let (x, y) = point_to_x11(pt, self.screen_w, self.screen_h);
                self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y);
            }
            TabletFrame::Motion(motion) => {
                let samples = motion.samples();
                if let Some((last, leading)) = samples.split_last() {
                    for s in leading {
                        let (x, y) = point_to_x11(s.at(), self.screen_w, self.screen_h);
                        self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y);
                    }
                    let (x, y) = point_to_x11(last.at(), self.screen_w, self.screen_h);
                    self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y);
                }
                if let Some(tip) = motion.tip() {
                    let down = match tip {
                        TabletTip::Down => true,
                        TabletTip::Up => false,
                    };
                    if let TabletInjector::CorePointer(state) = &mut self.tablet {
                        state.tip_down = down;
                    }
                    self.set_core_button(Button::Primary, down);
                }
                for ch in motion.buttons() {
                    let down = match ch.state {
                        ButtonState::Pressed => true,
                        ButtonState::Released => false,
                    };
                    let (idx, mapped) = match ch.button {
                        TabletButton::Stylus => (0, Some(Button::Secondary)),
                        TabletButton::Stylus2 => (1, Some(Button::Tertiary)),
                        TabletButton::Stylus3 => (2, None),
                    };
                    if let TabletInjector::CorePointer(state) = &mut self.tablet {
                        state.stylus_down[idx] = down;
                    }
                    if let Some(btn) = mapped {
                        self.set_core_button(btn, down);
                    }
                }
            }
            TabletFrame::ProximityOut => {
                let (release_tip, release_stylus, release_stylus2) =
                    if let TabletInjector::CorePointer(state) = &mut self.tablet {
                        let t = std::mem::take(&mut state.tip_down);
                        let s0 = std::mem::take(&mut state.stylus_down[0]);
                        let s1 = std::mem::take(&mut state.stylus_down[1]);
                        state.stylus_down[2] = false;
                        (t, s0, s1)
                    } else {
                        (false, false, false)
                    };
                if release_tip {
                    self.set_core_button(Button::Primary, false);
                }
                if release_stylus {
                    self.set_core_button(Button::Secondary, false);
                }
                if release_stylus2 {
                    self.set_core_button(Button::Tertiary, false);
                }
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
        self.drain_x11_events();
        if self.keymap_dirty {
            self.keymap_dirty = false;
            if let Err(e) = self.scratch.load(&self.conn) {
                log::warn!("reloading X11 keyboard mapping failed: {e}");
            }
        }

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

        let mut held_non_shift_mods = Vec::with_capacity(NON_SHIFT_MODIFIERS.len());
        for usage in NON_SHIFT_MODIFIERS {
            if self.held_keys.contains(&usage) {
                held_non_shift_mods.push(x_keycode(usage));
            }
        }

        let plan = self.scratch.plan_text_commit(
            commit.as_str(),
            &held_keycodes,
            &held_shifts,
            &held_non_shift_mods,
        );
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
                if idx > 0 || wave.needs_pre_sync {
                    // Close both intra-commit and cross-commit eviction races: ensure X11 has
                    // processed prior keystrokes before remapping any reused scratch keycode.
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
        match &mut self.scroll_method {
            ScrollMethod::Xi2Smooth(_) => {}
            ScrollMethod::UinputHiRes(vp) => vp.release_all(),
            ScrollMethod::DiscreteButtons(acc) => acc.reset(),
        }
        match &mut self.tablet {
            TabletInjector::Uinput(vt) => vt.release_all(),
            TabletInjector::CorePointer(state) => {
                state.tip_down = false;
                state.stylus_down = [false; 3];
            }
        }
    }
}

impl Inject for Injector {
    fn inject(&mut self, ev: DesktopInput) {
        match ev {
            DesktopInput::Pointer(frame) => self.handle_pointer(frame),
            DesktopInput::Tablet(frame) => self.handle_tablet(frame),
            DesktopInput::KeyboardEnter(enter) => self.handle_keyboard_enter(enter),
            DesktopInput::Key(key) => self.handle_key(key),
            DesktopInput::TextCommit(commit) => self.handle_text_commit(commit),
            DesktopInput::TextDelete(delete) => self.handle_text_delete(delete),
            DesktopInput::ReleaseAll => self.release_all(),
        }
    }

    fn flush(&mut self) {
        sent(self.conn.flush());
    }

    fn finish(&mut self) {
        self.release_all();
        self.scratch.restore(&self.conn);
        if let Err(e) = set_repeat(&self.conn, self.scratch.repeat_saved()) {
            log::error!("key repeat restore failed: {e}");
        }
        if let Err(e) = self.conn.sync() {
            log::error!("final X11 input sync failed: {e}");
        }
    }
}

/// Spawns the X11 input injection thread.
pub fn spawn(display: &str, keymap: PathBuf) -> Result<Input, String> {
    let inj = Injector::open(display, keymap)?;
    crate::event::spawn(move || inj)
}
