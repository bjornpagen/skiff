//! Low-latency macOS input injection implementing [`crate::event::Inject`] over
//! `CGEventPost(kCGHIDEventTap, ...)` and [`super::tablet::QuartzTablet`].
//!
//! Handles pointer motion/drags, 5 HID mouse buttons with click-count tracking,
//! continuous pixel scrolling with native `CGScrollPhase`, discrete line scrolling,
//! physical USB HID keys via [`KeyUsage::mac_virtual_key`] with device-side modifier
//! masks, UTF-16 chunked `TextCommit` (preserving emoji surrogate pairs), `TextDelete`,
//! and full Apple Pencil Pro stylus injection.

use super::ffi::*;
use super::tablet::QuartzTablet;
use super::DisplayGeometry;
use super::QuartzError;
use crate::backend::BackendError;
use crate::backend::{
    plan_paste_chord, plan_submit_enter, ChordStep, ClipboardSink, DetentAccumulator, PasteChord,
    DELIVER_SUBMIT_SETTLE,
};
use crate::event::{self, DesktopInput, Inject, Input};
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ButtonState, ContinuousScroll, Deliver, DiscreteScroll, Key, KeyState, KeyboardEnter,
    Lock, PointerEvent, Scroll, ScrollMovePhase, ScrollStop, TextCommit, TextDelete,
};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Maximum UTF-16 code units per `CGEventKeyboardSetUnicodeString` event.
pub const MAX_UTF16_CHUNK: usize = 20;

/// Lines scrolled per 120-unit discrete mouse wheel detent (`40` units = 1 line).
const DISCRETE_UNITS_PER_LINE: i32 = 40;

/// Splits UTF-8 `text` into UTF-16 code-unit chunks of length `<= 20` without ever
/// splitting a UTF-16 surrogate pair (e.g. emoji) across chunk boundaries.
pub fn utf16_chunks(text: &str) -> Vec<Vec<u16>> {
    let mut chunks = Vec::new();
    let mut current = Vec::with_capacity(MAX_UTF16_CHUNK);
    let mut buf = [0u16; 2];

    for ch in text.chars() {
        let encoded = ch.encode_utf16(&mut buf);
        if current.len() + encoded.len() > MAX_UTF16_CHUNK {
            chunks.push(std::mem::replace(
                &mut current,
                Vec::with_capacity(MAX_UTF16_CHUNK),
            ));
        }
        current.extend_from_slice(encoded);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Returns `(mac_virtual_key, modifier_and_device_mask)` for a physical modifier key.
pub const fn modifier_spec(usage: KeyUsage) -> Option<(u16, u64)> {
    match usage.hid() {
        0xE1 => Some((0x38, kCGEventFlagMaskShift | NX_DEVICELSHIFTKEYMASK)),
        0xE5 => Some((0x3C, kCGEventFlagMaskShift | NX_DEVICERSHIFTKEYMASK)),
        0xE0 => Some((0x3B, kCGEventFlagMaskControl | NX_DEVICELCTLKEYMASK)),
        0xE4 => Some((0x3E, kCGEventFlagMaskControl | NX_DEVICERCTLKEYMASK)),
        0xE2 => Some((0x3A, kCGEventFlagMaskAlternate | NX_DEVICELALTKEYMASK)),
        0xE6 => Some((0x3D, kCGEventFlagMaskAlternate | NX_DEVICERALTKEYMASK)),
        0xE3 => Some((0x37, kCGEventFlagMaskCommand | NX_DEVICELCMDKEYMASK)),
        0xE7 => Some((0x36, kCGEventFlagMaskCommand | NX_DEVICERCMDKEYMASK)),
        _ => None,
    }
}

/// Extra macOS hardware key flags (numeric pad / secondary fn) matching Apple HID keyboards.
const fn extra_key_flags(usage: KeyUsage) -> u64 {
    match usage.hid() {
        // ArrowRight..=ArrowUp (0x4F..=0x52)
        0x4F..=0x52 => kCGEventFlagMaskNumericPad | kCGEventFlagMaskSecondaryFn,
        // NumLock..=NumpadDecimal (0x53..=0x63), NumpadEqual (0x67), NumpadComma (0x85)
        0x53..=0x63 | 0x67 | 0x85 => kCGEventFlagMaskNumericPad,
        // F1..=F12 (0x3A..=0x45), Insert..=PageDown (0x49..=0x4E), F13..=F20 (0x68..=0x6F)
        0x3A..=0x45 | 0x49..=0x4E | 0x68..=0x6F => kCGEventFlagMaskSecondaryFn,
        _ => 0,
    }
}

/// Maps protocol [`ScrollMovePhase`] to CoreGraphics `CGScrollPhase`.
pub const fn cg_scroll_move_phase(phase: ScrollMovePhase) -> i64 {
    match phase {
        ScrollMovePhase::Began => kCGScrollPhaseBegan,
        ScrollMovePhase::Changed => kCGScrollPhaseChanged,
    }
}

/// Maps protocol [`ScrollStop`] to CoreGraphics `CGScrollPhase`.
pub const fn cg_scroll_stop_phase(stop: ScrollStop) -> i64 {
    match stop {
        ScrollStop::Ended => kCGScrollPhaseEnded,
        ScrollStop::Cancelled => kCGScrollPhaseCancelled,
    }
}

/// Maps protocol [`Button`] to `(CGMouseButton, down_type, up_type, held_index)`.
pub const fn mouse_button_spec(button: Button) -> (u32, u32, u32, usize) {
    match button {
        Button::Primary => (
            kCGMouseButtonLeft,
            kCGEventLeftMouseDown,
            kCGEventLeftMouseUp,
            0,
        ),
        Button::Secondary => (
            kCGMouseButtonRight,
            kCGEventRightMouseDown,
            kCGEventRightMouseUp,
            1,
        ),
        Button::Tertiary => (
            kCGMouseButtonCenter,
            kCGEventOtherMouseDown,
            kCGEventOtherMouseUp,
            2,
        ),
        Button::Back => (3, kCGEventOtherMouseDown, kCGEventOtherMouseUp, 3),
        Button::Forward => (4, kCGEventOtherMouseDown, kCGEventOtherMouseUp, 4),
    }
}

struct QuartzInjector {
    geometry: Arc<Mutex<DisplayGeometry>>,
    clipboard: Arc<dyn ClipboardSink>,
    // Declared BEFORE `src` so `tablet` drops while `src` is still retained.
    tablet: QuartzTablet,
    src: CGEventSourceRef,
    pos: CGPoint,
    held_buttons: [bool; 5],
    last_click: (Instant, CGPoint, usize),
    click_count: i64,
    scroll_px_acc: (f64, f64),
    scroll_discrete_acc: DetentAccumulator,
    held_modifiers: HashMap<KeyUsage, (u16, u64)>,
    held_keys: HashSet<KeyUsage>,
    caps_lock: bool,
}

// SAFETY: `QuartzInjector` is created and run exclusively on the single input thread.
unsafe impl Send for QuartzInjector {}

impl QuartzInjector {
    fn open(
        geometry: Arc<Mutex<DisplayGeometry>>,
        clipboard: Arc<dyn ClipboardSink>,
    ) -> Result<Self, QuartzError> {
        // SAFETY: creates a HID-state CoreGraphics event source owned until `Drop`.
        let src = unsafe { CGEventSourceCreate(kCGEventSourceStateHIDSystemState) };
        if src.is_null() {
            return Err(QuartzError::EventSource);
        }
        let geom = *geometry.lock();
        let initial_pos = CGPoint {
            x: geom.bounds.origin.x + geom.bounds.size.width * 0.5,
            y: geom.bounds.origin.y + geom.bounds.size.height * 0.5,
        };
        let tablet = QuartzTablet::open(src);
        Ok(Self {
            geometry,
            clipboard,
            tablet,
            src,
            pos: initial_pos,
            held_buttons: [false; 5],
            last_click: (Instant::now() - Duration::from_secs(10), initial_pos, 0),
            click_count: 1,
            scroll_px_acc: (0.0, 0.0),
            scroll_discrete_acc: DetentAccumulator::new(),
            held_modifiers: HashMap::new(),
            held_keys: HashSet::new(),
            caps_lock: false,
        })
    }

    fn geom(&self) -> DisplayGeometry {
        *self.geometry.lock()
    }

    fn modifier_flags(&self) -> u64 {
        let mut flags = self
            .held_modifiers
            .values()
            .fold(0u64, |acc, &(_, mask)| acc | mask);
        if self.caps_lock {
            flags |= kCGEventFlagMaskAlphaShift;
        }
        flags
    }

    fn post(&self, ev: CGEventRef) {
        if !ev.is_null() {
            // SAFETY: `ev` is a non-null +1 owned `CGEventRef`; posted and then released.
            unsafe {
                CGEventPost(kCGHIDEventTap, ev);
                CFRelease(ev.cast());
            }
        }
    }

    fn post_mouse(&self, ev_type: u32, button: u32, click_state: Option<i64>) {
        // SAFETY: creates a CoreGraphics mouse event at `self.pos` and posts it.
        unsafe {
            let ev = CGEventCreateMouseEvent(self.src, ev_type, self.pos, button);
            if ev.is_null() {
                return;
            }
            CGEventSetFlags(ev, self.modifier_flags() | kCGEventFlagMaskNonCoalesced);
            if let Some(clicks) = click_state {
                CGEventSetIntegerValueField(ev, kCGMouseEventClickState, clicks);
            }
            self.post(ev);
        }
    }

    fn handle_pointer(&mut self, event: PointerEvent) {
        let geom = self.geom();
        if let Some(pt) = event.at() {
            self.pos = geom.fixed_to_cg_point(pt.x(), pt.y());
            let (ev_type, btn) = if self.held_buttons[0] {
                (kCGEventLeftMouseDragged, kCGMouseButtonLeft)
            } else if self.held_buttons[1] {
                (kCGEventRightMouseDragged, kCGMouseButtonRight)
            } else if let Some(idx) = (2..5).find(|&i| self.held_buttons[i]) {
                (kCGEventOtherMouseDragged, idx as u32)
            } else {
                (kCGEventMouseMoved, kCGMouseButtonLeft)
            };
            self.post_mouse(ev_type, btn, None);
        }

        for ch in event.buttons() {
            let (cg_btn, dn_ty, up_ty, idx) = mouse_button_spec(ch.button);
            let want = match ch.state {
                ButtonState::Pressed => true,
                ButtonState::Released => false,
            };
            if self.held_buttons[idx] == want {
                continue;
            }
            self.held_buttons[idx] = want;
            if want {
                let (prev_t, prev_p, prev_idx) = self.last_click;
                let near =
                    (prev_p.x - self.pos.x).abs() < 5.0 && (prev_p.y - self.pos.y).abs() < 5.0;
                self.click_count =
                    if prev_idx == idx && near && prev_t.elapsed() < Duration::from_millis(500) {
                        (self.click_count % 3) + 1
                    } else {
                        1
                    };
                self.last_click = (Instant::now(), self.pos, idx);
                self.post_mouse(dn_ty, cg_btn, Some(self.click_count));
            } else {
                self.post_mouse(up_ty, cg_btn, Some(self.click_count));
            }
        }

        if let Some(scroll) = event.scroll() {
            match scroll {
                Scroll::Continuous(c) => self.handle_continuous_scroll(c, geom),
                Scroll::Discrete(d) => self.handle_discrete_scroll(d),
            }
        }
    }

    fn post_continuous_scroll(
        &self,
        ix: i32,
        iy: i32,
        pts_x: f64,
        pts_y: f64,
        cg_phase: Option<i64>,
    ) {
        // SAFETY: creates a pixel-unit continuous scroll wheel event and sets phase/fixed-pt fields.
        unsafe {
            let ev =
                CGEventCreateScrollWheelEvent2(self.src, kCGScrollEventUnitPixel, 2, iy, ix, 0);
            if ev.is_null() {
                return;
            }
            CGEventSetFlags(ev, self.modifier_flags());
            CGEventSetIntegerValueField(ev, kCGScrollWheelEventIsContinuous, 1);
            CGEventSetIntegerValueField(ev, kCGScrollWheelEventPointDeltaAxis1, i64::from(iy));
            CGEventSetIntegerValueField(ev, kCGScrollWheelEventPointDeltaAxis2, i64::from(ix));
            CGEventSetDoubleValueField(ev, kCGScrollWheelEventFixedPtDeltaAxis1, pts_y);
            CGEventSetDoubleValueField(ev, kCGScrollWheelEventFixedPtDeltaAxis2, pts_x);
            if let Some(phase) = cg_phase {
                CGEventSetIntegerValueField(ev, kCGScrollWheelEventScrollPhase, phase);
            }
            self.post(ev);
        }
    }

    fn handle_continuous_scroll(&mut self, c: &ContinuousScroll, geom: DisplayGeometry) {
        match c {
            ContinuousScroll::Move(m) => {
                let scale = geom.scale_x().max(1.0);
                // Protocol positive dy/dx scrolls viewport down/right; CoreGraphics uses opposite sign.
                let pts_x = -(f64::from(m.dx())) / (256.0 * scale);
                let pts_y = -(f64::from(m.dy())) / (256.0 * scale);

                self.scroll_px_acc.0 += pts_x;
                self.scroll_px_acc.1 += pts_y;
                let ix = self.scroll_px_acc.0.trunc() as i32;
                let iy = self.scroll_px_acc.1.trunc() as i32;
                self.scroll_px_acc.0 -= f64::from(ix);
                self.scroll_px_acc.1 -= f64::from(iy);

                let phase = m.phase().map(cg_scroll_move_phase);
                if ix == 0 && iy == 0 && phase.is_none() {
                    return;
                }
                self.post_continuous_scroll(ix, iy, pts_x, pts_y, phase);
            }
            ContinuousScroll::Stop(stop) => {
                self.scroll_px_acc = (0.0, 0.0);
                self.post_continuous_scroll(0, 0, 0.0, 0.0, Some(cg_scroll_stop_phase(*stop)));
            }
        }
    }

    fn handle_discrete_scroll(&mut self, d: &DiscreteScroll) {
        let (lines_x, lines_y) =
            self.scroll_discrete_acc
                .step(d.dx_120(), d.dy_120(), DISCRETE_UNITS_PER_LINE);

        if lines_x == 0 && lines_y == 0 {
            return;
        }

        // SAFETY: creates a line-unit discrete scroll wheel event.
        unsafe {
            let ev = CGEventCreateScrollWheelEvent2(
                self.src,
                kCGScrollEventUnitLine,
                2,
                -lines_y,
                -lines_x,
                0,
            );
            if ev.is_null() {
                return;
            }
            CGEventSetFlags(ev, self.modifier_flags());
            CGEventSetIntegerValueField(ev, kCGScrollWheelEventIsContinuous, 0);
            self.post(ev);
        }
    }

    fn post_flags_changed(&self, vk: u16) {
        // SAFETY: creates a `kCGEventFlagsChanged` keyboard event reflecting current modifiers.
        unsafe {
            let ev = CGEventCreateKeyboardEvent(self.src, vk, true);
            if ev.is_null() {
                return;
            }
            CGEventSetType(ev, kCGEventFlagsChanged);
            CGEventSetFlags(ev, self.modifier_flags() | kCGEventFlagMaskNonCoalesced);
            self.post(ev);
        }
    }

    fn post_key(&self, vk: u16, down: bool, flags: u64, repeat: bool) {
        // SAFETY: creates a CoreGraphics key-down / key-up event with explicit flags & repeat bit.
        unsafe {
            let ev = CGEventCreateKeyboardEvent(self.src, vk, down);
            if ev.is_null() {
                return;
            }
            CGEventSetFlags(ev, flags | kCGEventFlagMaskNonCoalesced);
            CGEventSetIntegerValueField(ev, kCGKeyboardEventAutorepeat, if repeat { 1 } else { 0 });
            self.post(ev);
        }
    }

    fn handle_keyboard_enter(&mut self, enter: KeyboardEnter) {
        let want_caps = enter.locked().iter().any(|l| match l {
            Lock::Caps => true,
            Lock::Num => false,
        });
        if want_caps != self.caps_lock {
            self.caps_lock = want_caps;
            self.post_flags_changed(0x39);
        }

        // Press modifiers first so subsequent pressed regular keys carry the right flags.
        for &usage in enter.pressed() {
            if modifier_spec(usage).is_some() {
                self.handle_key(Key {
                    usage,
                    state: KeyState::Pressed,
                });
            }
        }
        for &usage in enter.pressed() {
            if modifier_spec(usage).is_none() && usage != KeyUsage::CapsLock {
                self.handle_key(Key {
                    usage,
                    state: KeyState::Pressed,
                });
            }
        }
    }

    fn handle_key(&mut self, key: Key) {
        if key.usage == KeyUsage::CapsLock {
            match key.state {
                KeyState::Pressed => {
                    self.caps_lock = !self.caps_lock;
                    self.post_flags_changed(0x39);
                }
                KeyState::Repeated | KeyState::Released => {}
            }
            return;
        }

        if let Some((vk, mask)) = modifier_spec(key.usage) {
            match key.state {
                KeyState::Pressed => {
                    if self.held_modifiers.insert(key.usage, (vk, mask)).is_none() {
                        self.post_flags_changed(vk);
                    }
                }
                KeyState::Released => {
                    if self.held_modifiers.remove(&key.usage).is_some() {
                        self.post_flags_changed(vk);
                    }
                }
                KeyState::Repeated => {}
            }
            return;
        }

        let Some(vk) = key.usage.mac_virtual_key() else {
            log::debug!("no macOS virtual key code for {:?}", key.usage);
            return;
        };
        let flags = self.modifier_flags() | extra_key_flags(key.usage);
        match key.state {
            KeyState::Pressed => {
                if self.held_keys.insert(key.usage) {
                    self.post_key(vk, true, flags, false);
                }
            }
            KeyState::Repeated => {
                if self.held_keys.contains(&key.usage) {
                    self.post_key(vk, true, flags, true);
                }
            }
            KeyState::Released => {
                if self.held_keys.remove(&key.usage) {
                    self.post_key(vk, false, flags, false);
                }
            }
        }
    }

    fn handle_text_commit(&self, commit: TextCommit) {
        for chunk in utf16_chunks(commit.as_str()) {
            // SAFETY: `chunk` is valid UTF-16 of length `1..=20` for `CGEventKeyboardSetUnicodeString`.
            unsafe {
                for down in [true, false] {
                    let ev = CGEventCreateKeyboardEvent(self.src, 0, down);
                    if ev.is_null() {
                        continue;
                    }
                    CGEventSetFlags(ev, kCGEventFlagMaskNonCoalesced);
                    CGEventKeyboardSetUnicodeString(ev, chunk.len(), chunk.as_ptr());
                    self.post(ev);
                }
            }
        }
    }

    fn handle_text_delete(&self, delete: TextDelete) {
        for _ in 0..delete.before_count() {
            self.post_key(kVK_Delete, true, 0, false);
            self.post_key(kVK_Delete, false, 0, false);
        }
        for _ in 0..delete.after_count() {
            self.post_key(kVK_ForwardDelete, true, kCGEventFlagMaskSecondaryFn, false);
            self.post_key(kVK_ForwardDelete, false, kCGEventFlagMaskSecondaryFn, false);
        }
    }

    fn all_held_usages(&self) -> HashSet<KeyUsage> {
        let mut held = self.held_keys.clone();
        held.extend(self.held_modifiers.keys().copied());
        held
    }

    fn apply_chord_steps(&mut self, steps: &[ChordStep]) {
        for &step in steps {
            if let Some((vk, mask)) = modifier_spec(step.usage) {
                if step.pressed {
                    self.held_modifiers.insert(step.usage, (vk, mask));
                } else {
                    self.held_modifiers.remove(&step.usage);
                }
                self.post_flags_changed(vk);
            } else if let Some(vk) = step.usage.mac_virtual_key() {
                let flags = (self.modifier_flags() & !kCGEventFlagMaskAlphaShift)
                    | extra_key_flags(step.usage);
                self.post_key(vk, step.pressed, flags, false);
            }
        }
    }

    fn handle_deliver(&mut self, deliver: Deliver) {
        if let Some(token) = deliver.target() {
            log::warn!(
                "Quartz delivery cannot target window token {token} (window targeting unsupported); aborting delivery to prevent misrouting"
            );
            return;
        }
        let submit = deliver.submit();
        self.clipboard.set_selection(deliver.into_selection());
        let paste_steps = plan_paste_chord(PasteChord::CmdV, &self.all_held_usages());
        self.apply_chord_steps(&paste_steps);
        if submit {
            std::thread::sleep(DELIVER_SUBMIT_SETTLE);
            let enter_steps = plan_submit_enter(&self.all_held_usages());
            self.apply_chord_steps(&enter_steps);
        }
    }

    fn release_all(&mut self) {
        let geom = self.geom();
        self.tablet.release_all(geom, 0);

        for usage in std::mem::take(&mut self.held_keys) {
            if let Some(vk) = usage.mac_virtual_key() {
                self.post_key(
                    vk,
                    false,
                    self.modifier_flags() | extra_key_flags(usage),
                    false,
                );
            }
        }

        let mods: Vec<(KeyUsage, u16)> = self
            .held_modifiers
            .iter()
            .map(|(&u, &(vk, _))| (u, vk))
            .collect();
        for (usage, vk) in mods {
            self.held_modifiers.remove(&usage);
            self.post_flags_changed(vk);
        }

        for button in [
            Button::Primary,
            Button::Secondary,
            Button::Tertiary,
            Button::Back,
            Button::Forward,
        ] {
            let (cg_btn, _dn, up_ty, idx) = mouse_button_spec(button);
            if self.held_buttons[idx] {
                self.held_buttons[idx] = false;
                self.post_mouse(up_ty, cg_btn, Some(1));
            }
        }

        self.scroll_px_acc = (0.0, 0.0);
        self.scroll_discrete_acc.reset();
    }
}

impl Inject for QuartzInjector {
    fn inject(&mut self, ev: DesktopInput) {
        match ev {
            DesktopInput::Pointer(frame) => self.handle_pointer(frame),
            DesktopInput::Tablet(frame) => {
                let geom = self.geom();
                let flags = self.modifier_flags();
                self.tablet.inject(&frame, geom, flags);
            }
            DesktopInput::KeyboardEnter(enter) => self.handle_keyboard_enter(enter),
            DesktopInput::Key(key) => self.handle_key(key),
            DesktopInput::TextCommit(commit) => self.handle_text_commit(commit),
            DesktopInput::TextDelete(delete) => self.handle_text_delete(delete),
            DesktopInput::Deliver(deliver) => self.handle_deliver(deliver),
            DesktopInput::ReleaseAll => self.release_all(),
        }
    }

    fn flush(&mut self) {}

    fn finish(&mut self) {
        self.release_all();
    }
}

impl Drop for QuartzInjector {
    fn drop(&mut self) {
        if !self.src.is_null() {
            // SAFETY: `self.tablet` has already dropped (field order) and `self.src` is +1 owned.
            unsafe { CFRelease(self.src.cast()) };
        }
    }
}

/// Spawns the macOS Quartz input injection thread.
pub fn spawn(
    geometry: Arc<Mutex<DisplayGeometry>>,
    clipboard: Arc<dyn ClipboardSink>,
) -> Result<Input, BackendError> {
    let inj = QuartzInjector::open(geometry, clipboard)?;
    event::spawn(move || inj)
}
