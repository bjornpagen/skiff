//! X11 input injector implementing [`crate::event::Inject`] over XTEST, XKB, multi-tier
//! scrolling (XI2 / uinput hi-res / discrete buttons 4–7), and shared `/dev/uinput` Apple
//! Pencil Pro tablet support (with core-pointer fallback when `/dev/uinput` is unavailable).

use super::connection::{intern_atom, sent};
use super::desktop::X11DeliveryBridge;
use super::keys::{
    caps_lock_active, plan_key, repeat_off, set_caps_lock, set_repeat, sync_locks, x_keycode,
    KeyStroke,
};
use super::pointer::{point_to_x11, x11_button, DiscreteWheelAccumulator, SmoothScroll};
use super::text::{tap_strokes, ScratchKeymap};
use crate::backend::{
    classify_wm_class, plan_paste_chord, plan_submit_enter, x11_paste_chord, ChordStep,
    DeliveryOutcome, FallbackPointerOp, FocusKind, PasteChord, ScrollAccumulator,
    SurfaceTargetRegistry, TabletPointerFallback, DELIVER_CONSUME_TIMEOUT,
    DELIVER_FALLBACK_REMAINING, DELIVER_FALLBACK_WAIT, DELIVER_FOCUS_SETTLE, DELIVER_SUBMIT_SETTLE,
    NON_SHIFT_MODIFIERS,
};
use crate::event::{DesktopInput, Inject, Input};
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ButtonState, Deliver, Key, KeyState, KeyboardEnter, PointerEvent, TabletFrame,
    TextCommit, TextDelete,
};
use crate::uinput::{VirtualPointer, VirtualTablet};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    self, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Algebraic X11 scroll strategy: uses the best mechanism available without requiring
/// any patched Xorg server.
enum ScrollMethod {
    Xi2Smooth(SmoothScroll),
    UinputHiRes(VirtualPointer),
    DiscreteButtons(DiscreteWheelAccumulator),
}

/// Algebraic X11 stylus injection strategy: native kernel `/dev/uinput` tablet when
/// accessible, or clean core-pointer motion + primary/secondary button mapping otherwise.
enum TabletInjector {
    Uinput(VirtualTablet),
    CorePointer(TabletPointerFallback),
}

/// Polling interval while waiting for EWMH workspace switch or target window focus.
const DELIVER_FOCUS_POLL: Duration = Duration::from_millis(10);

/// Upper bound waiting for the window manager to finish switching `_NET_CURRENT_DESKTOP`
/// before sending `_NET_ACTIVE_WINDOW` (prevents `xfwm4` `activate_action=bring` from
/// pulling the target window off its own workspace).
const DELIVER_DESKTOP_TIMEOUT: Duration = Duration::from_millis(250);

/// Upper bound waiting for the target X11 window to acquire input focus after `_NET_ACTIVE_WINDOW`.
const DELIVER_FOCUS_TIMEOUT: Duration = Duration::from_millis(400);

/// EWMH sentinel indicating a sticky window visible on all workspaces.
const EWMH_ALL_DESKTOPS: u32 = 0xFFFF_FFFF;

struct EwmhAtoms {
    wm_desktop: u32,
    current_desktop: u32,
    active_window: u32,
}

impl EwmhAtoms {
    fn intern(conn: &RustConnection) -> Result<Self, String> {
        Ok(Self {
            wm_desktop: intern_atom(conn, "_NET_WM_DESKTOP")?,
            current_desktop: intern_atom(conn, "_NET_CURRENT_DESKTOP")?,
            active_window: intern_atom(conn, "_NET_ACTIVE_WINDOW")?,
        })
    }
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
    delivery: X11DeliveryBridge,
    ewmh: EwmhAtoms,
    targets: Arc<Mutex<SurfaceTargetRegistry>>,
}

impl Injector {
    fn open(
        display: &str,
        keymap: PathBuf,
        delivery: X11DeliveryBridge,
        targets: Arc<Mutex<SurfaceTargetRegistry>>,
    ) -> Result<Self, String> {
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
        let ewmh = EwmhAtoms::intern(&conn)?;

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
                TabletInjector::CorePointer(TabletPointerFallback::new())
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
            delivery,
            ewmh,
            targets,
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

    fn handle_pointer(&mut self, event: PointerEvent) {
        self.drain_x11_events();
        if let Some(pt) = event.at() {
            if (pt.x() >> 8) >= self.screen_w || (pt.y() >> 8) >= self.screen_h {
                self.refresh_bounds();
            }
            let (x, y) = point_to_x11(pt, self.screen_w, self.screen_h);
            self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y);
        }
        for ch in event.buttons() {
            let want = match ch.state {
                ButtonState::Pressed => true,
                ButtonState::Released => false,
            };
            self.set_core_button(ch.button, want);
        }
        if let Some(scroll) = event.scroll() {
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
        let ops = match &mut self.tablet {
            TabletInjector::Uinput(vt) => {
                vt.inject(&frame, w, h);
                return;
            }
            TabletInjector::CorePointer(fb) => fb.apply(&frame),
        };
        for op in ops {
            match op {
                FallbackPointerOp::Move(pt) => {
                    if (pt.x() >> 8) >= self.screen_w || (pt.y() >> 8) >= self.screen_h {
                        self.refresh_bounds();
                    }
                    let (x, y) = point_to_x11(pt, self.screen_w, self.screen_h);
                    self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x, y);
                }
                FallbackPointerOp::Button(btn, down) => {
                    self.set_core_button(btn, down);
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
        for _ in 0..delete.before_count() {
            self.tap_usage(KeyUsage::Backspace);
        }
        for _ in 0..delete.after_count() {
            self.tap_usage(KeyUsage::Delete);
        }
    }

    /// Reads ICCCM `WM_CLASS` from the focused X11 window, walking up at most 8 ancestors
    /// (stopping at root) until a non-empty `WM_CLASS` property is found.
    fn focused_wm_class(&self) -> Vec<u8> {
        let Ok(cookie) = self.conn.get_input_focus() else {
            return Vec::new();
        };
        let Ok(reply) = cookie.reply() else {
            return Vec::new();
        };
        let mut win = reply.focus;
        for _ in 0..8 {
            if win == x11rb::NONE
                || win == u32::from(xproto::InputFocus::POINTER_ROOT)
                || win == self.root
            {
                break;
            }
            if let Ok(prop_cookie) = self.conn.get_property(
                false,
                win,
                AtomEnum::WM_CLASS,
                AtomEnum::ANY,
                0,
                1024,
            ) {
                if let Ok(prop) = prop_cookie.reply() {
                    if !prop.value.is_empty() {
                        return prop.value;
                    }
                }
            }
            let Ok(tree_cookie) = self.conn.query_tree(win) else {
                break;
            };
            let Ok(tree) = tree_cookie.reply() else {
                break;
            };
            if tree.parent == x11rb::NONE || tree.parent == win {
                break;
            }
            win = tree.parent;
        }
        Vec::new()
    }

    fn apply_chord_steps(&self, steps: &[ChordStep]) {
        for &step in steps {
            let kc = x_keycode(step.usage);
            self.stroke(if step.pressed {
                KeyStroke::Press(kc)
            } else {
                KeyStroke::Release(kc)
            });
        }
    }

    fn emit_paste_chord(&self, chord: PasteChord) {
        let restore_caps = match caps_lock_active(&self.conn) {
            Ok(true) => match set_caps_lock(&self.conn, false) {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("clearing CapsLock before Deliver paste chord failed: {e}");
                    false
                }
            },
            Ok(false) => false,
            Err(e) => {
                log::warn!("querying XKB CapsLock state before Deliver failed: {e}");
                false
            }
        };
        let steps = plan_paste_chord(chord, &self.held_keys);
        self.apply_chord_steps(&steps);
        if restore_caps {
            if let Err(e) = set_caps_lock(&self.conn, true) {
                log::warn!("restoring CapsLock after Deliver paste chord failed: {e}");
            }
        }
        sent(self.conn.flush());
    }

    fn emit_submit_enter(&self) {
        let steps = plan_submit_enter(&self.held_keys);
        self.apply_chord_steps(&steps);
        sent(self.conn.flush());
    }

    fn read_u32_property(&self, win: u32, prop: u32, ty: AtomEnum) -> Option<u32> {
        let reply = self
            .conn
            .get_property(false, win, prop, ty, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let val = reply.value32()?.next();
        val
    }

    /// Returns `true` iff the currently focused X11 window or any of its up-to-8 ancestors
    /// (stopping at root) equals `target_wid`.
    fn focused_window_matches(&self, target_wid: u32) -> bool {
        let Ok(cookie) = self.conn.get_input_focus() else {
            return false;
        };
        let Ok(reply) = cookie.reply() else {
            return false;
        };
        let mut win = reply.focus;
        for _ in 0..8 {
            if win == x11rb::NONE
                || win == u32::from(xproto::InputFocus::POINTER_ROOT)
                || win == self.root
            {
                break;
            }
            if win == target_wid {
                return true;
            }
            let Ok(tree_cookie) = self.conn.query_tree(win) else {
                break;
            };
            let Ok(tree) = tree_cookie.reply() else {
                break;
            };
            if tree.parent == x11rb::NONE || tree.parent == win {
                break;
            }
            win = tree.parent;
        }
        false
    }

    /// Workspace-safely activates and focuses `target_wid` before targeted `Up::Deliver`:
    /// switches `_NET_CURRENT_DESKTOP` and waits for completion BEFORE sending
    /// `_NET_ACTIVE_WINDOW` so `xfwm4` with `activate_action=bring` never pulls the window
    /// off its own workspace, then confirms focus arrival and waits [`DELIVER_FOCUS_SETTLE`].
    fn activate_target_window(&self, target_wid: u32) -> bool {
        let alive = self
            .conn
            .get_window_attributes(target_wid)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        if !alive {
            log::warn!(
                "X11 target window 0x{target_wid:x} is gone; aborting delivery to prevent misrouting"
            );
            return false;
        }
        if self.focused_window_matches(target_wid) {
            return true;
        }

        let target_desk =
            self.read_u32_property(target_wid, self.ewmh.wm_desktop, AtomEnum::CARDINAL);
        let cur_desk =
            self.read_u32_property(self.root, self.ewmh.current_desktop, AtomEnum::CARDINAL);
        let root_mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;

        if let Some((target_desk, cur_desk)) = target_desk
            .zip(cur_desk)
            .filter(|&(t, c)| t != c && t != EWMH_ALL_DESKTOPS)
        {
            let switch_msg = xproto::ClientMessageEvent::new(
                32,
                self.root,
                self.ewmh.current_desktop,
                [target_desk, x11rb::CURRENT_TIME, 0, 0, 0],
            );
            sent(
                self.conn
                    .send_event(false, self.root, root_mask, switch_msg),
            );
            sent(self.conn.flush());

            let deadline = Instant::now() + DELIVER_DESKTOP_TIMEOUT;
            let mut switched = false;
            loop {
                if self.read_u32_property(
                    self.root,
                    self.ewmh.current_desktop,
                    AtomEnum::CARDINAL,
                ) == Some(target_desk)
                {
                    switched = true;
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(DELIVER_FOCUS_POLL);
            }
            if !switched {
                log::warn!(
                    "X11 timed out switching workspace {cur_desk} -> {target_desk} for window 0x{target_wid:x}; aborting delivery"
                );
                return false;
            }
        }

        let cur_active = self
            .read_u32_property(self.root, self.ewmh.active_window, AtomEnum::WINDOW)
            .unwrap_or(0);
        let activate_msg = xproto::ClientMessageEvent::new(
            32,
            target_wid,
            self.ewmh.active_window,
            [2, x11rb::CURRENT_TIME, cur_active, 0, 0],
        );
        sent(
            self.conn
                .send_event(false, self.root, root_mask, activate_msg),
        );
        sent(self.conn.flush());

        let deadline = Instant::now() + DELIVER_FOCUS_TIMEOUT;
        loop {
            if self.focused_window_matches(target_wid) {
                std::thread::sleep(DELIVER_FOCUS_SETTLE);
                return true;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(DELIVER_FOCUS_POLL);
        }

        log::warn!(
            "X11 failed to focus target window 0x{target_wid:x}; aborting delivery to prevent misrouting"
        );
        false
    }

    fn handle_deliver(&self, deliver: Deliver) {
        let is_text = deliver.is_text();
        let payload_kind = if is_text { "text" } else { "png" };
        let byte_len = deliver.byte_len();
        let submit = deliver.submit();
        let target_token = deliver.target();

        let mut focused_wid: Option<u32> = None;
        if let Some(token) = target_token {
            let native_id = self.targets.lock().lookup(token);
            let Some(target_wid) = native_id
                .and_then(|id| u32::try_from(id).ok())
                .filter(|&wid| wid != x11rb::NONE)
            else {
                log::warn!(
                    "X11 delivery target token {token} is unknown or evicted; aborting delivery to prevent misrouting"
                );
                return;
            };
            if !self.activate_target_window(target_wid) {
                return;
            }
            focused_wid = Some(target_wid);
        } else if let Some(reply) = self.conn.get_input_focus().ok().and_then(|c| c.reply().ok()) {
            let focus_win = reply.focus;
            if focus_win != x11rb::NONE
                && focus_win != u32::from(xproto::InputFocus::POINTER_ROOT)
                && focus_win != self.root
            {
                focused_wid = Some(focus_win);
            }
        }

        let expected_client = if is_text { focused_wid } else { None };
        let selection = deliver.into_selection();
        let Some(consumed_rx) = self.delivery.arm_delivery(selection, expected_client) else {
            return;
        };

        let wm_class = self.focused_wm_class();
        let focus = classify_wm_class(&wm_class);
        let chord = x11_paste_chord(is_text, focus);
        self.emit_paste_chord(chord);

        let outcome = if is_text && focus == FocusKind::Gui {
            match consumed_rx.recv_timeout(DELIVER_FALLBACK_WAIT) {
                Ok(o) => Some(o),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    log::debug!(
                        "X11 delivery Ctrl+V unconsumed after {DELIVER_FALLBACK_WAIT:?}; retrying Ctrl+Shift+V"
                    );
                    self.emit_paste_chord(PasteChord::CtrlShiftV);
                    consumed_rx.recv_timeout(DELIVER_FALLBACK_REMAINING).ok()
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
            }
        } else {
            consumed_rx.recv_timeout(DELIVER_CONSUME_TIMEOUT).ok()
        };

        match outcome {
            Some(DeliveryOutcome::Consumed) => {
                if submit {
                    std::thread::sleep(DELIVER_SUBMIT_SETTLE);
                    self.emit_submit_enter();
                }
                log::info!(
                    "X11 delivered {payload_kind} payload ({byte_len} bytes, submit={submit}, target={target_token:?})"
                );
            }
            Some(DeliveryOutcome::Superseded) => {
                log::warn!(
                    "X11 delivery superseded before focused window consumed payload; skipping Return"
                );
            }
            None => {
                log::warn!(
                    "X11 delivery timed out waiting for focused window to consume payload; skipping Return"
                );
            }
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
            TabletInjector::CorePointer(fb) => fb.reset(),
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
            DesktopInput::Deliver(deliver) => self.handle_deliver(deliver),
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
pub fn spawn(
    display: &str,
    keymap: PathBuf,
    delivery: X11DeliveryBridge,
    targets: Arc<Mutex<SurfaceTargetRegistry>>,
) -> Result<Input, String> {
    let inj = Injector::open(display, keymap, delivery, targets)?;
    crate::event::spawn(move || inj)
}
