//! Native Wayland input injector implementing [`crate::event::Inject`].
//!
//! - **Apple Pencil Pro / Stylus**: uses shared [`crate::uinput::VirtualTablet`] so
//!   `libinput` delivers native `wp_tablet_tool_v2` pressure, tilt X/Y, barrel roll (`ABS_Z`),
//!   hover (`ABS_DISTANCE`), pen/eraser switching, and all 3 barrel buttons (falling back to
//!   pointer motion + primary/secondary buttons if `/dev/uinput` is inaccessible).
//! - **Pointer / Keyboard / Scroll**: uses `reis::ei` when `LIBEI_SOCKET` is available, or
//!   shared [`crate::uinput::VirtualPointer`] (`REL_WHEEL_HI_RES` / `REL_HWHEEL_HI_RES`) +
//!   [`crate::uinput::VirtualKeyboard`] (`KeyUsage::evdev()`) so headless Sway, Labwc,
//!   Weston, KWin, and Mutter all work out of the box.

use crate::keys::KeyUsage;
use crate::protocol::Point;

/// Converts a normalized Wayland `TextCommit` character (printable ASCII, `\n`, or `\t`)
/// to its US-QWERTY `(KeyUsage, needs_shift)` chord when `ei::Text` is unavailable.
pub fn ascii_char_to_key(c: char) -> Option<(KeyUsage, bool)> {
    let pair = match c {
        '\n' => (KeyUsage::Enter, false),
        '\t' => (KeyUsage::Tab, false),
        ' ' => (KeyUsage::Space, false),
        'a' => (KeyUsage::KeyA, false),
        'b' => (KeyUsage::KeyB, false),
        'c' => (KeyUsage::KeyC, false),
        'd' => (KeyUsage::KeyD, false),
        'e' => (KeyUsage::KeyE, false),
        'f' => (KeyUsage::KeyF, false),
        'g' => (KeyUsage::KeyG, false),
        'h' => (KeyUsage::KeyH, false),
        'i' => (KeyUsage::KeyI, false),
        'j' => (KeyUsage::KeyJ, false),
        'k' => (KeyUsage::KeyK, false),
        'l' => (KeyUsage::KeyL, false),
        'm' => (KeyUsage::KeyM, false),
        'n' => (KeyUsage::KeyN, false),
        'o' => (KeyUsage::KeyO, false),
        'p' => (KeyUsage::KeyP, false),
        'q' => (KeyUsage::KeyQ, false),
        'r' => (KeyUsage::KeyR, false),
        's' => (KeyUsage::KeyS, false),
        't' => (KeyUsage::KeyT, false),
        'u' => (KeyUsage::KeyU, false),
        'v' => (KeyUsage::KeyV, false),
        'w' => (KeyUsage::KeyW, false),
        'x' => (KeyUsage::KeyX, false),
        'y' => (KeyUsage::KeyY, false),
        'z' => (KeyUsage::KeyZ, false),
        'A' => (KeyUsage::KeyA, true),
        'B' => (KeyUsage::KeyB, true),
        'C' => (KeyUsage::KeyC, true),
        'D' => (KeyUsage::KeyD, true),
        'E' => (KeyUsage::KeyE, true),
        'F' => (KeyUsage::KeyF, true),
        'G' => (KeyUsage::KeyG, true),
        'H' => (KeyUsage::KeyH, true),
        'I' => (KeyUsage::KeyI, true),
        'J' => (KeyUsage::KeyJ, true),
        'K' => (KeyUsage::KeyK, true),
        'L' => (KeyUsage::KeyL, true),
        'M' => (KeyUsage::KeyM, true),
        'N' => (KeyUsage::KeyN, true),
        'O' => (KeyUsage::KeyO, true),
        'P' => (KeyUsage::KeyP, true),
        'Q' => (KeyUsage::KeyQ, true),
        'R' => (KeyUsage::KeyR, true),
        'S' => (KeyUsage::KeyS, true),
        'T' => (KeyUsage::KeyT, true),
        'U' => (KeyUsage::KeyU, true),
        'V' => (KeyUsage::KeyV, true),
        'W' => (KeyUsage::KeyW, true),
        'X' => (KeyUsage::KeyX, true),
        'Y' => (KeyUsage::KeyY, true),
        'Z' => (KeyUsage::KeyZ, true),
        '0' => (KeyUsage::Digit0, false),
        '1' => (KeyUsage::Digit1, false),
        '2' => (KeyUsage::Digit2, false),
        '3' => (KeyUsage::Digit3, false),
        '4' => (KeyUsage::Digit4, false),
        '5' => (KeyUsage::Digit5, false),
        '6' => (KeyUsage::Digit6, false),
        '7' => (KeyUsage::Digit7, false),
        '8' => (KeyUsage::Digit8, false),
        '9' => (KeyUsage::Digit9, false),
        ')' => (KeyUsage::Digit0, true),
        '!' => (KeyUsage::Digit1, true),
        '@' => (KeyUsage::Digit2, true),
        '#' => (KeyUsage::Digit3, true),
        '$' => (KeyUsage::Digit4, true),
        '%' => (KeyUsage::Digit5, true),
        '^' => (KeyUsage::Digit6, true),
        '&' => (KeyUsage::Digit7, true),
        '*' => (KeyUsage::Digit8, true),
        '(' => (KeyUsage::Digit9, true),
        '-' => (KeyUsage::Minus, false),
        '_' => (KeyUsage::Minus, true),
        '=' => (KeyUsage::Equal, false),
        '+' => (KeyUsage::Equal, true),
        '[' => (KeyUsage::BracketLeft, false),
        '{' => (KeyUsage::BracketLeft, true),
        ']' => (KeyUsage::BracketRight, false),
        '}' => (KeyUsage::BracketRight, true),
        '\\' => (KeyUsage::Backslash, false),
        '|' => (KeyUsage::Backslash, true),
        ';' => (KeyUsage::Semicolon, false),
        ':' => (KeyUsage::Semicolon, true),
        '\'' => (KeyUsage::Quote, false),
        '"' => (KeyUsage::Quote, true),
        '`' => (KeyUsage::Backquote, false),
        '~' => (KeyUsage::Backquote, true),
        ',' => (KeyUsage::Comma, false),
        '<' => (KeyUsage::Comma, true),
        '.' => (KeyUsage::Period, false),
        '>' => (KeyUsage::Period, true),
        '/' => (KeyUsage::Slash, false),
        '?' => (KeyUsage::Slash, true),
        _ => return None,
    };
    Some(pair)
}

/// Maps a Skiff 1/256th picture-pixel [`Point`] onto a `libei` logical region `(x, y, w, h)`
/// with fractional scale, clamping cleanly to region bounds.
pub fn scale_point_for_ei(
    pt: Point,
    region_x: u32,
    region_y: u32,
    region_w: u32,
    region_h: u32,
    screen_w: u32,
    screen_h: u32,
) -> (f32, f32) {
    let sw = f64::from(screen_w.max(1));
    let sh = f64::from(screen_h.max(1));
    let nx = (f64::from(pt.x()) / (sw * 256.0)).clamp(0.0, 1.0);
    let ny = (f64::from(pt.y()) / (sh * 256.0)).clamp(0.0, 1.0);
    let lx = f64::from(region_x) + nx * f64::from(region_w.max(1));
    let ly = f64::from(region_y) + ny * f64::from(region_h.max(1));
    (lx as f32, ly as f32)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::backend::{
        plan_paste_chord, plan_submit_enter, ChordStep, DeliveryOutcome, FallbackPointerOp,
        PasteChord, ScrollAccumulator, TabletPointerFallback, DELIVER_CONSUME_TIMEOUT,
        DELIVER_FALLBACK_REMAINING, DELIVER_FALLBACK_WAIT, DELIVER_SUBMIT_SETTLE,
        NON_SHIFT_MODIFIERS,
    };
    use crate::event::{DesktopInput, Inject, Input};
    use crate::protocol::{
        Button, ButtonState, ContinuousScroll, Deliver, Key, KeyState, KeyboardEnter, PointerEvent,
        Scroll, ScrollStop, TabletFrame, TextCommit, TextDelete,
    };
    use crate::uinput::{pointer_button_code, VirtualKeyboard, VirtualPointer, VirtualTablet};
    use crate::wayland::clipboard::WaylandDeliveryBridge;
    use crate::wayland::unpack_size;
    use nix::poll::{poll, PollFd, PollFlags, PollTimeout};
    use reis::ei;
    use reis::event::{Device, DeviceCapability, EiEvent, EiEventConverter};
    use reis::handshake::ei_handshake_blocking;
    use reis::PendingRequestResult;
    use std::collections::HashSet;
    use std::os::fd::AsFd;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn now_micros() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_micros() as u64)
            .unwrap_or(0)
    }

    struct EiSession {
        ctx: ei::Context,
        converter: EiEventConverter,
        sequence: u32,
        pointer_dev: Option<Device>,
        pointer_abs: Option<ei::PointerAbsolute>,
        pointer_btn: Option<ei::Button>,
        pointer_scroll: Option<ei::Scroll>,
        pointer_emulating: bool,
        kbd_dev: Option<Device>,
        keyboard: Option<ei::Keyboard>,
        text: Option<ei::Text>,
        kbd_emulating: bool,
        held_keys: HashSet<KeyUsage>,
        held_buttons: [bool; 5],
    }

    struct EiPending {
        ctx: ei::Context,
        resp: reis::handshake::HandshakeResp,
    }

    impl EiPending {
        fn connect() -> Result<Option<Self>, String> {
            let Some(ctx) =
                ei::Context::connect_to_env().map_err(|e| format!("LIBEI_SOCKET connect: {e}"))?
            else {
                return Ok(None);
            };
            let resp = ei_handshake_blocking(&ctx, "skiff", ei::handshake::ContextType::Sender)
                .map_err(|e| format!("libei handshake: {e}"))?;
            Ok(Some(Self { ctx, resp }))
        }

        fn into_session(self) -> EiSession {
            let converter = EiEventConverter::new(&self.ctx, self.resp);
            let mut session = EiSession {
                ctx: self.ctx,
                converter,
                sequence: 0,
                pointer_dev: None,
                pointer_abs: None,
                pointer_btn: None,
                pointer_scroll: None,
                pointer_emulating: false,
                kbd_dev: None,
                keyboard: None,
                text: None,
                kbd_emulating: false,
                held_keys: HashSet::new(),
                held_buttons: [false; 5],
            };
            // Wait briefly for initial seat advertisement and device resume events.
            let deadline = Instant::now() + Duration::from_millis(250);
            while Instant::now() < deadline {
                session.drain_events();
                if session.pointer_emulating && session.kbd_emulating {
                    break;
                }
                let rem = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(25));
                let mut fds = [PollFd::new(session.ctx.as_fd(), PollFlags::POLLIN)];
                let _ = poll(
                    &mut fds,
                    PollTimeout::try_from(rem).unwrap_or(PollTimeout::ZERO),
                );
            }
            session.drain_events();
            session
        }
    }

    impl EiSession {
        fn drain_events(&mut self) {
            loop {
                match self.ctx.read() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        log::warn!("libei read failed: {e}");
                        break;
                    }
                }
            }
            while let Some(res) = self.ctx.pending_event() {
                match res {
                    PendingRequestResult::Request(ev) => {
                        if let Err(e) = self.converter.handle_event(ev) {
                            log::warn!("libei protocol event error: {e}");
                        }
                    }
                    PendingRequestResult::ParseError(e) => {
                        log::warn!("libei parse error: {e}");
                        break;
                    }
                    PendingRequestResult::InvalidObject(_) => {}
                }
            }
            while let Some(ev) = self.converter.next_event() {
                self.handle_ei_event(ev);
            }
        }

        fn handle_ei_event(&mut self, ev: EiEvent) {
            match ev {
                EiEvent::SeatAdded(added) => {
                    added.seat.bind_capabilities(
                        DeviceCapability::PointerAbsolute
                            | DeviceCapability::Button
                            | DeviceCapability::Scroll
                            | DeviceCapability::Keyboard
                            | DeviceCapability::Text,
                    );
                    let _ = self.converter.connection().flush();
                }
                EiEvent::DeviceAdded(added) => {
                    let dev = added.device;
                    if dev.has_capability(DeviceCapability::PointerAbsolute)
                        || dev.has_capability(DeviceCapability::Button)
                        || dev.has_capability(DeviceCapability::Scroll)
                    {
                        self.pointer_abs = dev.interface::<ei::PointerAbsolute>();
                        self.pointer_btn = dev.interface::<ei::Button>();
                        self.pointer_scroll = dev.interface::<ei::Scroll>();
                        self.pointer_dev = Some(dev.clone());
                    }
                    if dev.has_capability(DeviceCapability::Keyboard)
                        || dev.has_capability(DeviceCapability::Text)
                    {
                        self.keyboard = dev.interface::<ei::Keyboard>();
                        self.text = dev.interface::<ei::Text>();
                        self.kbd_dev = Some(dev);
                    }
                }
                EiEvent::DeviceResumed(resumed) => {
                    self.sequence = self.sequence.wrapping_add(1);
                    if self.pointer_dev.as_ref() == Some(&resumed.device) {
                        resumed
                            .device
                            .device()
                            .start_emulating(resumed.serial, self.sequence);
                        self.pointer_emulating = true;
                    }
                    if self.kbd_dev.as_ref() == Some(&resumed.device) {
                        resumed
                            .device
                            .device()
                            .start_emulating(resumed.serial, self.sequence);
                        self.kbd_emulating = true;
                    }
                    let _ = self.converter.connection().flush();
                }
                EiEvent::DevicePaused(paused) => {
                    if self.pointer_dev.as_ref() == Some(&paused.device) {
                        self.pointer_emulating = false;
                    }
                    if self.kbd_dev.as_ref() == Some(&paused.device) {
                        self.kbd_emulating = false;
                    }
                }
                EiEvent::DeviceRemoved(removed) => {
                    if self.pointer_dev.as_ref() == Some(&removed.device) {
                        self.pointer_dev = None;
                        self.pointer_abs = None;
                        self.pointer_btn = None;
                        self.pointer_scroll = None;
                        self.pointer_emulating = false;
                    }
                    if self.kbd_dev.as_ref() == Some(&removed.device) {
                        self.kbd_dev = None;
                        self.keyboard = None;
                        self.text = None;
                        self.kbd_emulating = false;
                    }
                }
                EiEvent::Disconnected(_)
                | EiEvent::SeatRemoved(_)
                | EiEvent::KeyboardModifiers(_)
                | EiEvent::Frame(_)
                | EiEvent::DeviceStartEmulating(_)
                | EiEvent::DeviceStopEmulating(_)
                | EiEvent::PointerMotion(_)
                | EiEvent::PointerMotionAbsolute(_)
                | EiEvent::Button(_)
                | EiEvent::ScrollDelta(_)
                | EiEvent::ScrollStop(_)
                | EiEvent::ScrollCancel(_)
                | EiEvent::ScrollDiscrete(_)
                | EiEvent::KeyboardKey(_)
                | EiEvent::TouchDown(_)
                | EiEvent::TouchUp(_)
                | EiEvent::TouchMotion(_)
                | EiEvent::TouchCancel(_)
                | EiEvent::TextKeysym(_)
                | EiEvent::TextUtf8(_) => {}
            }
        }

        fn pointer_motion(&self, pt: Point, screen_w: u32, screen_h: u32) {
            if !self.pointer_emulating {
                return;
            }
            let (Some(dev), Some(abs)) = (&self.pointer_dev, &self.pointer_abs) else {
                return;
            };
            let (x, y) = if let Some(region) = dev.regions().first() {
                scale_point_for_ei(
                    pt,
                    region.x,
                    region.y,
                    region.width,
                    region.height,
                    screen_w,
                    screen_h,
                )
            } else {
                (pt.x() as f32 / 256.0, pt.y() as f32 / 256.0)
            };
            abs.motion_absolute(x, y);
        }

        fn pointer_button(&mut self, button: Button, state: ButtonState) {
            if !self.pointer_emulating {
                return;
            }
            let Some(btn) = &self.pointer_btn else {
                return;
            };
            let idx = match button {
                Button::Primary => 0,
                Button::Secondary => 1,
                Button::Tertiary => 2,
                Button::Back => 3,
                Button::Forward => 4,
            };
            let want = match state {
                ButtonState::Pressed => true,
                ButtonState::Released => false,
            };
            if self.held_buttons[idx] == want {
                return;
            }
            self.held_buttons[idx] = want;
            let ei_state = if want {
                ei::button::ButtonState::Press
            } else {
                ei::button::ButtonState::Released
            };
            btn.button(u32::from(pointer_button_code(button)), ei_state);
        }

        fn pointer_scroll(&self, scroll: &Scroll) {
            if !self.pointer_emulating {
                return;
            }
            let Some(sc) = &self.pointer_scroll else {
                return;
            };
            match scroll {
                Scroll::Continuous(ContinuousScroll::Move(m)) => {
                    sc.scroll(m.dx() as f32 / 256.0, m.dy() as f32 / 256.0);
                }
                Scroll::Continuous(ContinuousScroll::Stop(stop)) => match stop {
                    ScrollStop::Ended => sc.scroll_stop(1, 1, 0),
                    ScrollStop::Cancelled => sc.scroll_stop(1, 1, 1),
                },
                Scroll::Discrete(d) => {
                    sc.scroll_discrete(d.dx_120(), d.dy_120());
                }
            }
        }

        fn pointer_frame(&self) {
            if self.pointer_emulating {
                if let Some(dev) = &self.pointer_dev {
                    dev.device()
                        .frame(self.converter.connection().serial(), now_micros());
                }
            }
        }

        fn key(&mut self, usage: KeyUsage, state: KeyState) {
            if !self.kbd_emulating {
                return;
            }
            let (Some(dev), Some(kbd)) = (&self.kbd_dev, &self.keyboard) else {
                return;
            };
            let ei_state = match state {
                KeyState::Pressed => {
                    if !self.held_keys.insert(usage) {
                        return;
                    }
                    ei::keyboard::KeyState::Press
                }
                KeyState::Released => {
                    if !self.held_keys.remove(&usage) {
                        return;
                    }
                    ei::keyboard::KeyState::Released
                }
                KeyState::Repeated => return,
            };
            kbd.key(u32::from(usage.evdev()), ei_state);
            dev.device()
                .frame(self.converter.connection().serial(), now_micros());
        }

        fn tap(&self, usage: KeyUsage) {
            if !self.kbd_emulating {
                return;
            }
            let (Some(dev), Some(kbd)) = (&self.kbd_dev, &self.keyboard) else {
                return;
            };
            let code = u32::from(usage.evdev());
            let held = self.held_keys.contains(&usage);
            let serial = self.converter.connection().serial();
            if held {
                kbd.key(code, ei::keyboard::KeyState::Released);
                dev.device().frame(serial, now_micros());
                kbd.key(code, ei::keyboard::KeyState::Press);
                dev.device().frame(serial, now_micros());
            } else {
                kbd.key(code, ei::keyboard::KeyState::Press);
                dev.device().frame(serial, now_micros());
                kbd.key(code, ei::keyboard::KeyState::Released);
                dev.device().frame(serial, now_micros());
            }
        }

        fn raw_key(&self, usage: KeyUsage, pressed: bool) {
            if !self.kbd_emulating {
                return;
            }
            let (Some(dev), Some(kbd)) = (&self.kbd_dev, &self.keyboard) else {
                return;
            };
            kbd.key(
                u32::from(usage.evdev()),
                if pressed {
                    ei::keyboard::KeyState::Press
                } else {
                    ei::keyboard::KeyState::Released
                },
            );
            dev.device()
                .frame(self.converter.connection().serial(), now_micros());
        }

        fn text_commit(&self, text: &str) {
            if !self.kbd_emulating {
                return;
            }
            if let (Some(dev), Some(ei_text)) = (&self.kbd_dev, &self.text) {
                ei_text.utf8(text);
                dev.device()
                    .frame(self.converter.connection().serial(), now_micros());
                return;
            }
            inject_ascii_text(
                text,
                &self.held_keys,
                |u, p| self.raw_key(u, p),
                |u| self.tap(u),
            );
        }

        fn release_all(&mut self) {
            let serial = self.converter.connection().serial();
            if self.kbd_emulating {
                if let (Some(dev), Some(kbd)) = (&self.kbd_dev, &self.keyboard) {
                    if !self.held_keys.is_empty() {
                        for usage in self.held_keys.drain() {
                            kbd.key(u32::from(usage.evdev()), ei::keyboard::KeyState::Released);
                        }
                        dev.device().frame(serial, now_micros());
                    }
                }
            } else {
                self.held_keys.clear();
            }
            if self.pointer_emulating {
                if let (Some(dev), Some(btn)) = (&self.pointer_dev, &self.pointer_btn) {
                    let buttons = [
                        Button::Primary,
                        Button::Secondary,
                        Button::Tertiary,
                        Button::Back,
                        Button::Forward,
                    ];
                    let mut released_any = false;
                    for (idx, b) in buttons.into_iter().enumerate() {
                        if self.held_buttons[idx] {
                            self.held_buttons[idx] = false;
                            btn.button(
                                u32::from(pointer_button_code(b)),
                                ei::button::ButtonState::Released,
                            );
                            released_any = true;
                        }
                    }
                    if released_any {
                        dev.device().frame(serial, now_micros());
                    }
                }
            } else {
                self.held_buttons = [false; 5];
            }
        }

        fn flush(&self) {
            let _ = self.converter.connection().flush();
        }

        fn finish(&mut self) {
            self.release_all();
            let serial = self.converter.connection().serial();
            if self.pointer_emulating {
                if let Some(dev) = &self.pointer_dev {
                    dev.device().stop_emulating(serial);
                }
                self.pointer_emulating = false;
            }
            if self.kbd_emulating {
                if let Some(dev) = &self.kbd_dev {
                    dev.device().stop_emulating(serial);
                }
                self.kbd_emulating = false;
            }
            self.converter.connection().connection().disconnect();
            self.flush();
        }
    }

    fn inject_ascii_text(
        text: &str,
        held_keys: &HashSet<KeyUsage>,
        mut raw_key: impl FnMut(KeyUsage, bool),
        mut tap: impl FnMut(KeyUsage),
    ) {
        let mut masked_mods = Vec::new();
        for m in NON_SHIFT_MODIFIERS {
            if held_keys.contains(&m) {
                raw_key(m, false);
                masked_mods.push(m);
            }
        }
        let mut held_shifts = Vec::new();
        for s in [KeyUsage::ShiftLeft, KeyUsage::ShiftRight] {
            if held_keys.contains(&s) {
                held_shifts.push(s);
            }
        }
        let mut shift_active = !held_shifts.is_empty();
        let mut synthetic_shift = false;

        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let normalized = match c {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                        '\n'
                    } else {
                        continue;
                    }
                }
                other => other,
            };
            let Some((usage, need_shift)) = ascii_char_to_key(normalized) else {
                continue;
            };
            if need_shift && !shift_active {
                if !held_shifts.is_empty() {
                    for &s in &held_shifts {
                        raw_key(s, true);
                    }
                } else {
                    raw_key(KeyUsage::ShiftLeft, true);
                    synthetic_shift = true;
                }
                shift_active = true;
            } else if !need_shift && shift_active {
                if synthetic_shift {
                    raw_key(KeyUsage::ShiftLeft, false);
                    synthetic_shift = false;
                } else {
                    for &s in &held_shifts {
                        raw_key(s, false);
                    }
                }
                shift_active = false;
            }
            tap(usage);
        }

        if synthetic_shift {
            raw_key(KeyUsage::ShiftLeft, false);
        } else if !held_shifts.is_empty() && !shift_active {
            for &s in &held_shifts {
                raw_key(s, true);
            }
        }
        for m in masked_mods {
            raw_key(m, true);
        }
    }

    enum PointerKeyboardBackend {
        Ei(Box<EiSession>),
        Uinput {
            pointer: VirtualPointer,
            keyboard: VirtualKeyboard,
            scroll: ScrollAccumulator,
        },
    }

    enum TabletBackend {
        Uinput(VirtualTablet),
        PointerFallback(TabletPointerFallback),
    }

    enum PreparedBackend {
        Ei(EiPending),
        Uinput {
            pointer: VirtualPointer,
            keyboard: VirtualKeyboard,
        },
    }

    struct PreparedInjector {
        backend: PreparedBackend,
        tablet: TabletBackend,
        shared_size: Arc<AtomicU64>,
        delivery: WaylandDeliveryBridge,
    }

    impl PreparedInjector {
        fn open(
            shared_size: Arc<AtomicU64>,
            delivery: WaylandDeliveryBridge,
        ) -> Result<Self, String> {
            let backend = match EiPending::connect() {
                Ok(Some(ei)) => {
                    log::info!("Wayland pointer/keyboard injection via libei (LIBEI_SOCKET)");
                    PreparedBackend::Ei(ei)
                }
                Ok(None) => Self::open_uinput_pk()?,
                Err(e) => {
                    log::warn!("Wayland libei init failed ({e}); falling back to /dev/uinput");
                    Self::open_uinput_pk()?
                }
            };

            let tablet = match VirtualTablet::open() {
                Ok(vt) => {
                    log::info!("Wayland Apple Pencil / stylus injection via /dev/uinput");
                    TabletBackend::Uinput(vt)
                }
                Err(e) => {
                    log::info!(
                        "Wayland /dev/uinput tablet unavailable ({e}); mapping stylus to pointer"
                    );
                    TabletBackend::PointerFallback(TabletPointerFallback::new())
                }
            };

            Ok(Self {
                backend,
                tablet,
                shared_size,
                delivery,
            })
        }

        fn open_uinput_pk() -> Result<PreparedBackend, String> {
            let pointer = VirtualPointer::open()?;
            let keyboard = VirtualKeyboard::open()?;
            log::info!(
                "Wayland pointer/keyboard injection via shared /dev/uinput (REL_WHEEL_HI_RES)"
            );
            Ok(PreparedBackend::Uinput { pointer, keyboard })
        }

        fn start(self) -> WaylandInjector {
            let backend = match self.backend {
                PreparedBackend::Ei(pending) => {
                    PointerKeyboardBackend::Ei(Box::new(pending.into_session()))
                }
                PreparedBackend::Uinput { pointer, keyboard } => PointerKeyboardBackend::Uinput {
                    pointer,
                    keyboard,
                    scroll: ScrollAccumulator::new(),
                },
            };
            WaylandInjector {
                backend,
                tablet: self.tablet,
                shared_size: self.shared_size,
                delivery: self.delivery,
            }
        }
    }

    struct WaylandInjector {
        backend: PointerKeyboardBackend,
        tablet: TabletBackend,
        shared_size: Arc<AtomicU64>,
        delivery: WaylandDeliveryBridge,
    }

    impl WaylandInjector {
        fn screen_size(&self) -> (u32, u32) {
            let (w, h) = unpack_size(self.shared_size.load(Ordering::Relaxed));
            (w.max(1), h.max(1))
        }

        fn handle_pointer(&mut self, event: PointerEvent) {
            let (w, h) = self.screen_size();
            match &mut self.backend {
                PointerKeyboardBackend::Ei(ei) => {
                    ei.drain_events();
                    if let Some(pt) = event.at() {
                        ei.pointer_motion(pt, w, h);
                    }
                    for ch in event.buttons() {
                        ei.pointer_button(ch.button, ch.state);
                    }
                    if let Some(scroll) = event.scroll() {
                        ei.pointer_scroll(scroll);
                    }
                    ei.pointer_frame();
                }
                PointerKeyboardBackend::Uinput {
                    pointer, scroll, ..
                } => {
                    if let Some(pt) = event.at() {
                        pointer.motion(pt, w, h);
                    }
                    for ch in event.buttons() {
                        pointer.button(ch.button, ch.state);
                    }
                    if let Some(sc) = event.scroll() {
                        if let Some((hx, vy)) = scroll.step(sc) {
                            pointer.scroll_v120(hx, vy);
                        }
                    }
                }
            }
        }

        fn handle_tablet(&mut self, frame: TabletFrame) {
            let (w, h) = self.screen_size();
            let ops = match &mut self.tablet {
                TabletBackend::Uinput(vt) => {
                    vt.inject(&frame, w, h);
                    return;
                }
                TabletBackend::PointerFallback(fb) => fb.apply(&frame),
            };
            for op in ops {
                match op {
                    FallbackPointerOp::Move(pt) => self.emit_fallback_motion(pt, w, h),
                    FallbackPointerOp::Button(btn, down) => self.emit_fallback_button(btn, down),
                }
            }
        }

        fn emit_fallback_motion(&mut self, pt: Point, w: u32, h: u32) {
            match &mut self.backend {
                PointerKeyboardBackend::Ei(ei) => {
                    ei.pointer_motion(pt, w, h);
                    ei.pointer_frame();
                }
                PointerKeyboardBackend::Uinput { pointer, .. } => pointer.motion(pt, w, h),
            }
        }

        fn emit_fallback_button(&mut self, button: Button, pressed: bool) {
            let state = if pressed {
                ButtonState::Pressed
            } else {
                ButtonState::Released
            };
            match &mut self.backend {
                PointerKeyboardBackend::Ei(ei) => {
                    ei.pointer_button(button, state);
                    ei.pointer_frame();
                }
                PointerKeyboardBackend::Uinput { pointer, .. } => pointer.button(button, state),
            }
        }

        fn handle_keyboard_enter(&mut self, enter: KeyboardEnter) {
            for &usage in enter.pressed() {
                self.handle_key(Key {
                    usage,
                    state: KeyState::Pressed,
                });
            }
        }

        fn handle_key(&mut self, key: Key) {
            match &mut self.backend {
                PointerKeyboardBackend::Ei(ei) => {
                    ei.drain_events();
                    ei.key(key.usage, key.state);
                }
                PointerKeyboardBackend::Uinput { keyboard, .. } => {
                    keyboard.key(key.usage, key.state);
                }
            }
        }

        fn handle_text_commit(&mut self, commit: TextCommit) {
            match &mut self.backend {
                PointerKeyboardBackend::Ei(ei) => {
                    ei.drain_events();
                    ei.text_commit(commit.as_str());
                }
                PointerKeyboardBackend::Uinput { keyboard, .. } => {
                    inject_ascii_text(
                        commit.as_str(),
                        keyboard.held(),
                        |u, p| keyboard.raw_key(u, p),
                        |u| keyboard.tap(u),
                    );
                }
            }
        }

        fn handle_text_delete(&mut self, delete: TextDelete) {
            for _ in 0..delete.before_count() {
                match &mut self.backend {
                    PointerKeyboardBackend::Ei(ei) => ei.tap(KeyUsage::Backspace),
                    PointerKeyboardBackend::Uinput { keyboard, .. } => {
                        keyboard.tap(KeyUsage::Backspace)
                    }
                }
            }
            for _ in 0..delete.after_count() {
                match &mut self.backend {
                    PointerKeyboardBackend::Ei(ei) => ei.tap(KeyUsage::Delete),
                    PointerKeyboardBackend::Uinput { keyboard, .. } => {
                        keyboard.tap(KeyUsage::Delete)
                    }
                }
            }
        }

        fn held_keys(&self) -> &HashSet<KeyUsage> {
            match &self.backend {
                PointerKeyboardBackend::Ei(ei) => &ei.held_keys,
                PointerKeyboardBackend::Uinput { keyboard, .. } => keyboard.held(),
            }
        }

        fn emit_chord_steps(&mut self, steps: &[ChordStep]) {
            match &mut self.backend {
                PointerKeyboardBackend::Ei(ei) => {
                    ei.drain_events();
                    for &step in steps {
                        ei.raw_key(step.usage, step.pressed);
                    }
                    ei.flush();
                }
                PointerKeyboardBackend::Uinput { keyboard, .. } => {
                    for &step in steps {
                        keyboard.raw_key(step.usage, step.pressed);
                    }
                }
            }
        }

        fn emit_paste_chord(&mut self, chord: PasteChord) {
            let steps = plan_paste_chord(chord, self.held_keys());
            self.emit_chord_steps(&steps);
        }

        fn emit_submit_enter(&mut self) {
            let steps = plan_submit_enter(self.held_keys());
            self.emit_chord_steps(&steps);
        }

        fn handle_deliver(&mut self, deliver: Deliver) {
            let is_text = deliver.is_text();
            let submit = deliver.submit();
            let selection = deliver.into_selection();
            let Some(consumed_rx) = self.delivery.arm_delivery(selection) else {
                log::warn!("Wayland delivery unavailable: clipboard arm failed");
                return;
            };

            let outcome = if is_text {
                self.emit_paste_chord(PasteChord::CtrlShiftV);
                match consumed_rx.recv_timeout(DELIVER_FALLBACK_WAIT) {
                    Ok(o) => Some(o),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        log::debug!(
                            "Wayland delivery Ctrl+Shift+V unconsumed after {DELIVER_FALLBACK_WAIT:?}; retrying Ctrl+V"
                        );
                        self.emit_paste_chord(PasteChord::CtrlV);
                        match consumed_rx.recv_timeout(DELIVER_FALLBACK_REMAINING) {
                            Ok(o) => Some(o),
                            Err(
                                mpsc::RecvTimeoutError::Timeout
                                | mpsc::RecvTimeoutError::Disconnected,
                            ) => None,
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => None,
                }
            } else {
                self.emit_paste_chord(PasteChord::CtrlV);
                match consumed_rx.recv_timeout(DELIVER_CONSUME_TIMEOUT) {
                    Ok(o) => Some(o),
                    Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
                        None
                    }
                }
            };

            match outcome {
                Some(DeliveryOutcome::Consumed) => {
                    if submit {
                        std::thread::sleep(DELIVER_SUBMIT_SETTLE);
                        self.emit_submit_enter();
                    }
                }
                Some(DeliveryOutcome::Superseded) => {
                    log::warn!(
                        "Wayland delivery superseded before focused window consumed payload; skipping Return"
                    );
                }
                None => {
                    log::warn!(
                        "Wayland delivery timed out waiting for focused window to consume payload; skipping Return"
                    );
                }
            }
        }

        fn release_all(&mut self) {
            match &mut self.backend {
                PointerKeyboardBackend::Ei(ei) => ei.release_all(),
                PointerKeyboardBackend::Uinput {
                    pointer,
                    keyboard,
                    scroll,
                } => {
                    keyboard.release_all();
                    pointer.release_all();
                    scroll.reset();
                }
            }
            match &mut self.tablet {
                TabletBackend::Uinput(vt) => vt.release_all(),
                TabletBackend::PointerFallback(fb) => fb.reset(),
            }
        }
    }

    impl Inject for WaylandInjector {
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
            if let PointerKeyboardBackend::Ei(ei) = &self.backend {
                ei.flush();
            }
        }

        fn finish(&mut self) {
            self.release_all();
            if let PointerKeyboardBackend::Ei(ei) = &mut self.backend {
                ei.finish();
            }
        }
    }

    /// Spawns the Wayland input thread.
    pub fn spawn(
        shared_size: Arc<AtomicU64>,
        delivery: WaylandDeliveryBridge,
    ) -> Result<Input, String> {
        let prepared = PreparedInjector::open(shared_size, delivery)?;
        crate::event::spawn(move || prepared.start())
    }
}

#[cfg(target_os = "linux")]
pub use linux::spawn;
