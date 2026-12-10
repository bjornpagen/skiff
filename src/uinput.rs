//! Shared Linux `/dev/uinput` virtual input devices (pure-Rust `libc::ioctl`, zero C
//! library dependencies) used identically by both the X11 and native Wayland backends.
//!
//! Provides:
//! - [`VirtualTablet`] (`"Skiff Virtual Pen"`): full Apple Pencil Pro stylus device with
//!   `ABS_X`/`ABS_Y` (`0..=65535`, non-zero resolution), `ABS_PRESSURE`, `ABS_DISTANCE`,
//!   `ABS_TILT_X`/`ABS_TILT_Y`, `ABS_Z` (barrel roll), `BTN_TOOL_PEN`, `BTN_TOOL_RUBBER`,
//!   `BTN_TOUCH`, and `BTN_STYLUS`/`BTN_STYLUS2`/`BTN_STYLUS3`.
//! - [`VirtualPointer`] (`"Skiff Virtual Pointer"`): absolute pointer and hi-res smooth
//!   scrolling (`REL_WHEEL_HI_RES` / `REL_HWHEEL_HI_RES` in exact 1/120th detent units).
//! - [`VirtualKeyboard`] (`"Skiff Virtual Keyboard"`): direct USB HID -> `evdev` keyboard
//!   for Wayland compositors without `LIBEI_SOCKET`.
//!
//! Event encoding ([`TabletEncoder`], [`PointerEncoder`], [`encode_tablet_events`]) is pure
//! and platform-independent so full unit tests run on macOS and CI without `/dev/uinput`.

#[cfg(target_os = "linux")]
use crate::keys::KeyUsage;
#[cfg(target_os = "linux")]
use crate::protocol::KeyState;
use crate::protocol::{
    Button, ButtonState, Point, TabletButton, TabletFrame, TabletMotion, TabletProximityIn,
    TabletSample, TabletTip, TabletTool,
};
#[cfg(target_os = "linux")]
use std::collections::HashSet;

// ---------------------------------------------------------------------------
// Linux evdev / uinput ABI constants (from `<linux/input-event-codes.h>`).

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;

pub const SYN_REPORT: u16 = 0x00;

pub const INPUT_PROP_DIRECT: u16 = 0x01;
pub const BUS_VIRTUAL: u16 = 0x06;

pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
pub const BTN_SIDE: u16 = 0x113;
pub const BTN_EXTRA: u16 = 0x114;

pub const BTN_TOOL_PEN: u16 = 0x140;
pub const BTN_TOOL_RUBBER: u16 = 0x141;
pub const BTN_STYLUS3: u16 = 0x149;
pub const BTN_TOUCH: u16 = 0x14a;
pub const BTN_STYLUS: u16 = 0x14b;
pub const BTN_STYLUS2: u16 = 0x14c;

pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_HWHEEL: u16 = 0x06;
pub const REL_WHEEL: u16 = 0x08;
pub const REL_WHEEL_HI_RES: u16 = 0x0b;
pub const REL_HWHEEL_HI_RES: u16 = 0x0c;

pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
pub const ABS_Z: u16 = 0x02;
pub const ABS_PRESSURE: u16 = 0x18;
pub const ABS_DISTANCE: u16 = 0x19;
pub const ABS_TILT_X: u16 = 0x1a;
pub const ABS_TILT_Y: u16 = 0x1b;

/// Maximum coordinate value advertised on `ABS_X` and `ABS_Y`.
pub const ABS_COORD_MAX: i32 = 65_535;
/// Non-zero physical resolution (units/mm) required by `libinput` `tablet_reject_device()`.
pub const ABS_COORD_RESOLUTION: i32 = 200;
/// Maximum `ABS_PRESSURE` and `ABS_DISTANCE` value (matches protocol 16-bit range).
pub const ABS_PRESSURE_MAX: i32 = 65_535;
pub const ABS_DISTANCE_MAX: i32 = 65_535;
/// Tilt range in degrees (`-90..=90`) with rad-compatible resolution (`180 / pi ~= 57`).
pub const ABS_TILT_MIN: i32 = -90;
pub const ABS_TILT_MAX: i32 = 90;
pub const ABS_TILT_RESOLUTION: i32 = 57;
/// Barrel roll (`ABS_Z`) in 0.1-degree steps (`0..=3599` -> `[0, 360)` deg).
pub const ABS_ROTATION_MAX: i32 = 3_599;
pub const ABS_ROTATION_RESOLUTION: i32 = 10;

/// Platform-neutral kernel `input_event` payload (`type`, `code`, `value`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputEvent {
    pub ty: u16,
    pub code: u16,
    pub value: i32,
}

impl InputEvent {
    pub const fn new(ty: u16, code: u16, value: i32) -> Self {
        Self { ty, code, value }
    }

    pub const fn syn_report() -> Self {
        Self::new(EV_SYN, SYN_REPORT, 0)
    }

    pub const fn key(code: u16, pressed: bool) -> Self {
        Self::new(EV_KEY, code, if pressed { 1 } else { 0 })
    }

    pub const fn abs(code: u16, value: i32) -> Self {
        Self::new(EV_ABS, code, value)
    }

    pub const fn rel(code: u16, value: i32) -> Self {
        Self::new(EV_REL, code, value)
    }
}

// ---------------------------------------------------------------------------
// Kernel ABI structs (verified by layout unit tests on every platform).

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
const UINPUT_MAX_NAME_SIZE: usize = 80;

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputId {
    pub bustype: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct UinputSetup {
    pub id: InputId,
    pub name: [u8; UINPUT_MAX_NAME_SIZE],
    pub ff_effects_max: u32,
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputAbsInfo {
    pub value: i32,
    pub minimum: i32,
    pub maximum: i32,
    pub fuzz: i32,
    pub flat: i32,
    pub resolution: i32,
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct UinputAbsSetup {
    pub code: u16,
    pub absinfo: InputAbsInfo,
}

// ---------------------------------------------------------------------------
// Pure coordinate, axis, and button conversions.

/// Maps a 1/256th picture-pixel [`Point`] in `[0..screen_w*256, 0..screen_h*256]` into
/// `0..=65535` for `ABS_X` / `ABS_Y`.
pub fn point_to_abs(pt: Point, screen_w: u32, screen_h: u32) -> (i32, i32) {
    let scale = |coord: u32, extent: u32| -> i32 {
        let denom = u64::from(extent.max(1)) * 256;
        let clamped = u64::from(coord).min(denom);
        ((clamped * (ABS_COORD_MAX as u64) + denom / 2) / denom).min(ABS_COORD_MAX as u64) as i32
    };
    (scale(pt.x(), screen_w), scale(pt.y(), screen_h))
}

/// Converts a 1/256th-degree tilt value (`-23040..=23040`) to rounded integer degrees (`-90..=90`).
pub const fn tilt_256_to_deg(tilt_256: i32) -> i32 {
    let rounded = if tilt_256 >= 0 {
        (tilt_256 + 128) / 256
    } else {
        (tilt_256 - 128) / 256
    };
    if rounded < ABS_TILT_MIN {
        ABS_TILT_MIN
    } else if rounded > ABS_TILT_MAX {
        ABS_TILT_MAX
    } else {
        rounded
    }
}

/// Converts a 1/256th-degree barrel roll angle (`0..=92159`) to 0.1-degree `ABS_Z` (`0..=3599`).
pub const fn rotation_256_to_abs_z(rotation_256: u32) -> i32 {
    let clamped = if rotation_256 > 92_159 {
        92_159
    } else {
        rotation_256
    };
    let val = (clamped as u64 * 3_600) / 92_160;
    if val > ABS_ROTATION_MAX as u64 {
        ABS_ROTATION_MAX
    } else {
        val as i32
    }
}

/// Maps a [`TabletTool`] to its Linux evdev `BTN_TOOL_*` code.
pub const fn tablet_tool_code(tool: TabletTool) -> u16 {
    match tool {
        TabletTool::Pen => BTN_TOOL_PEN,
        TabletTool::Eraser => BTN_TOOL_RUBBER,
    }
}

/// Maps a [`TabletButton`] to its Linux evdev `BTN_STYLUS*` code.
pub const fn tablet_button_code(button: TabletButton) -> u16 {
    match button {
        TabletButton::Stylus => BTN_STYLUS,
        TabletButton::Stylus2 => BTN_STYLUS2,
        TabletButton::Stylus3 => BTN_STYLUS3,
    }
}

const fn tablet_button_idx(button: TabletButton) -> usize {
    match button {
        TabletButton::Stylus => 0,
        TabletButton::Stylus2 => 1,
        TabletButton::Stylus3 => 2,
    }
}

/// Maps a USB HID pointer [`Button`] to its Linux evdev `BTN_*` code.
pub const fn pointer_button_code(button: Button) -> u16 {
    match button {
        Button::Primary => BTN_LEFT,
        Button::Secondary => BTN_RIGHT,
        Button::Tertiary => BTN_MIDDLE,
        Button::Back => BTN_SIDE,
        Button::Forward => BTN_EXTRA,
    }
}

const fn pointer_button_idx(button: Button) -> usize {
    match button {
        Button::Primary => 0,
        Button::Secondary => 1,
        Button::Tertiary => 2,
        Button::Back => 3,
        Button::Forward => 4,
    }
}

const POINTER_BUTTONS: [Button; 5] = [
    Button::Primary,
    Button::Secondary,
    Button::Tertiary,
    Button::Back,
    Button::Forward,
];

const TABLET_BUTTONS: [TabletButton; 3] = [
    TabletButton::Stylus,
    TabletButton::Stylus2,
    TabletButton::Stylus3,
];

// ---------------------------------------------------------------------------
// Pure stateful encoders (testable without `/dev/uinput`).

/// Pure state machine translating [`TabletFrame`]s into exact `libinput`-compliant
/// `EV_KEY` / `EV_ABS` / `EV_SYN` kernel event sequences.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabletEncoder {
    active_tool: Option<TabletTool>,
    tip_down: bool,
    held_buttons: [bool; 3],
}

impl TabletEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_tool(&self) -> Option<TabletTool> {
        self.active_tool
    }

    pub fn tip_down(&self) -> bool {
        self.tip_down
    }

    /// Encodes one [`TabletFrame`] into Linux `input_event` packets, preserving every
    /// coalesced sample with its own `SYN_REPORT`.
    pub fn encode(&mut self, frame: &TabletFrame, screen_w: u32, screen_h: u32) -> Vec<InputEvent> {
        let mut out = Vec::new();
        match frame {
            TabletFrame::ProximityIn(prox) => {
                self.encode_proximity_in(*prox, screen_w, screen_h, &mut out);
            }
            TabletFrame::Motion(motion) => {
                self.encode_motion(motion, screen_w, screen_h, &mut out);
            }
            TabletFrame::ProximityOut => {
                self.encode_proximity_out(&mut out);
            }
        }
        out
    }

    /// Releases tip contact, all held barrel buttons, and active proximity tool cleanly.
    pub fn release_all(&mut self) -> Vec<InputEvent> {
        let mut out = Vec::new();
        self.encode_proximity_out(&mut out);
        out
    }

    fn emit_pose(
        &self,
        sample: TabletSample,
        screen_w: u32,
        screen_h: u32,
        out: &mut Vec<InputEvent>,
    ) {
        let (ax, ay) = point_to_abs(sample.at(), screen_w, screen_h);
        out.push(InputEvent::abs(ABS_X, ax));
        out.push(InputEvent::abs(ABS_Y, ay));
        if self.tip_down {
            out.push(InputEvent::abs(ABS_PRESSURE, i32::from(sample.pressure())));
        } else {
            out.push(InputEvent::abs(ABS_PRESSURE, 0));
            out.push(InputEvent::abs(ABS_DISTANCE, i32::from(sample.distance())));
        }
        out.push(InputEvent::abs(
            ABS_TILT_X,
            tilt_256_to_deg(sample.tilt_x_256()),
        ));
        out.push(InputEvent::abs(
            ABS_TILT_Y,
            tilt_256_to_deg(sample.tilt_y_256()),
        ));
        out.push(InputEvent::abs(
            ABS_Z,
            rotation_256_to_abs_z(sample.rotation_256()),
        ));
    }

    fn encode_proximity_in(
        &mut self,
        prox: TabletProximityIn,
        screen_w: u32,
        screen_h: u32,
        out: &mut Vec<InputEvent>,
    ) {
        if let Some(prev) = self.active_tool {
            if prev != prox.tool {
                self.encode_proximity_out(out);
            }
        }
        if self.active_tool != Some(prox.tool) {
            self.active_tool = Some(prox.tool);
            out.push(InputEvent::key(tablet_tool_code(prox.tool), true));
        }
        self.emit_pose(prox.pose, screen_w, screen_h, out);
        out.push(InputEvent::syn_report());
    }

    fn encode_motion(
        &mut self,
        motion: &TabletMotion,
        screen_w: u32,
        screen_h: u32,
        out: &mut Vec<InputEvent>,
    ) {
        // Ensure a tool is in proximity before emitting motion/tip/button events so libinput
        // never observes orphan ABS/BTN_TOUCH packets.
        if self.active_tool.is_none() {
            self.active_tool = Some(TabletTool::Pen);
            out.push(InputEvent::key(BTN_TOOL_PEN, true));
        }

        let samples = motion.samples();
        if let Some((last, leading)) = samples.split_last() {
            // Intermediate coalesced samples (0..N-1) each get their own SYN_REPORT packet
            // without dropping any telemetry sample.
            for &sample in leading {
                self.emit_pose(sample, screen_w, screen_h, out);
                out.push(InputEvent::syn_report());
            }

            // Final sample + optional tip transition + barrel button changes in one atomic packet.
            self.apply_tip_and_buttons(motion, out);
            self.emit_pose(*last, screen_w, screen_h, out);
            out.push(InputEvent::syn_report());
        } else {
            let before = out.len();
            self.apply_tip_and_buttons(motion, out);
            if out.len() > before {
                out.push(InputEvent::syn_report());
            }
        }
    }

    fn apply_tip_and_buttons(&mut self, motion: &TabletMotion, out: &mut Vec<InputEvent>) {
        if let Some(tip) = motion.tip() {
            let want_down = match tip {
                TabletTip::Down => true,
                TabletTip::Up => false,
            };
            if self.tip_down != want_down {
                self.tip_down = want_down;
                out.push(InputEvent::key(BTN_TOUCH, want_down));
                if want_down {
                    // Force ABS_DISTANCE to 0 when tip touches down (`libinput` requires
                    // zero distance during contact).
                    out.push(InputEvent::abs(ABS_DISTANCE, 0));
                } else {
                    out.push(InputEvent::abs(ABS_PRESSURE, 0));
                }
            }
        }
        for ch in motion.buttons() {
            let idx = tablet_button_idx(ch.button);
            let want = match ch.state {
                ButtonState::Pressed => true,
                ButtonState::Released => false,
            };
            if self.held_buttons[idx] != want {
                self.held_buttons[idx] = want;
                out.push(InputEvent::key(tablet_button_code(ch.button), want));
            }
        }
    }

    fn encode_proximity_out(&mut self, out: &mut Vec<InputEvent>) {
        let mut emitted = false;
        if self.tip_down {
            self.tip_down = false;
            out.push(InputEvent::key(BTN_TOUCH, false));
            out.push(InputEvent::abs(ABS_PRESSURE, 0));
            emitted = true;
        }
        for btn in TABLET_BUTTONS {
            let idx = tablet_button_idx(btn);
            if self.held_buttons[idx] {
                self.held_buttons[idx] = false;
                out.push(InputEvent::key(tablet_button_code(btn), false));
                emitted = true;
            }
        }
        if let Some(tool) = self.active_tool.take() {
            out.push(InputEvent::key(tablet_tool_code(tool), false));
            emitted = true;
        }
        if emitted {
            out.push(InputEvent::syn_report());
        }
    }
}

/// Pure testable entry point encoding one [`TabletFrame`] against `state`.
pub fn encode_tablet_events(
    state: &mut TabletEncoder,
    frame: &TabletFrame,
    screen_w: u32,
    screen_h: u32,
) -> Vec<InputEvent> {
    state.encode(frame, screen_w, screen_h)
}

/// Pure encoder for absolute pointer motion, mouse buttons, and hi-res smooth scrolling
/// (`REL_WHEEL_HI_RES` / `REL_HWHEEL_HI_RES` + coarse detent `REL_WHEEL` / `REL_HWHEEL`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PointerEncoder {
    held_buttons: [bool; 5],
    wheel_rem_x: i32,
    wheel_rem_y: i32,
}

impl PointerEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn encode_motion(&self, pt: Point, screen_w: u32, screen_h: u32) -> Vec<InputEvent> {
        let (ax, ay) = point_to_abs(pt, screen_w, screen_h);
        vec![
            InputEvent::abs(ABS_X, ax),
            InputEvent::abs(ABS_Y, ay),
            InputEvent::syn_report(),
        ]
    }

    pub fn encode_button(&mut self, button: Button, state: ButtonState) -> Vec<InputEvent> {
        let idx = pointer_button_idx(button);
        let want = match state {
            ButtonState::Pressed => true,
            ButtonState::Released => false,
        };
        if self.held_buttons[idx] == want {
            return Vec::new();
        }
        self.held_buttons[idx] = want;
        vec![
            InputEvent::key(pointer_button_code(button), want),
            InputEvent::syn_report(),
        ]
    }

    /// Encodes Skiff scroll deltas in 1/120th detent units (`+dx_120` = right, `+dy_120` = down)
    /// into Linux evdev `REL_WHEEL_HI_RES` (`+` = up, so negated!) and `REL_HWHEEL_HI_RES`
    /// (`+` = right), alongside coarse `REL_WHEEL` / `REL_HWHEEL` whenever accumulated detents
    /// cross multiples of 120.
    pub fn encode_scroll_v120(&mut self, dx_120: i32, dy_120: i32) -> Vec<InputEvent> {
        let mut out = Vec::with_capacity(5);
        if dy_120 != 0 {
            let evdev_y = dy_120.saturating_neg();
            out.push(InputEvent::rel(REL_WHEEL_HI_RES, evdev_y));
            let total_y = self.wheel_rem_y.saturating_add(evdev_y);
            let notches_y = total_y / 120;
            self.wheel_rem_y = total_y % 120;
            if notches_y != 0 {
                out.push(InputEvent::rel(REL_WHEEL, notches_y));
            }
        }
        if dx_120 != 0 {
            out.push(InputEvent::rel(REL_HWHEEL_HI_RES, dx_120));
            let total_x = self.wheel_rem_x.saturating_add(dx_120);
            let notches_x = total_x / 120;
            self.wheel_rem_x = total_x % 120;
            if notches_x != 0 {
                out.push(InputEvent::rel(REL_HWHEEL, notches_x));
            }
        }
        if !out.is_empty() {
            out.push(InputEvent::syn_report());
        }
        out
    }

    pub fn release_all(&mut self) -> Vec<InputEvent> {
        let mut out = Vec::new();
        for btn in POINTER_BUTTONS {
            let idx = pointer_button_idx(btn);
            if self.held_buttons[idx] {
                self.held_buttons[idx] = false;
                out.push(InputEvent::key(pointer_button_code(btn), false));
            }
        }
        self.wheel_rem_x = 0;
        self.wheel_rem_y = 0;
        if !out.is_empty() {
            out.push(InputEvent::syn_report());
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Linux `/dev/uinput` pure-Rust `libc::ioctl` device wrappers.

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::ffi::c_int;
    use std::mem::size_of;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    const IOC_NONE: u32 = 0;
    const IOC_WRITE: u32 = 1;

    const fn ioc(dir: u32, ty: u8, nr: u8, size: usize) -> libc::Ioctl {
        ((dir << 30) | ((size as u32) << 16) | ((ty as u32) << 8) | (nr as u32)) as libc::Ioctl
    }

    const UI_DEV_CREATE: libc::Ioctl = ioc(IOC_NONE, b'U', 1, 0);
    const UI_DEV_DESTROY: libc::Ioctl = ioc(IOC_NONE, b'U', 2, 0);
    const UI_DEV_SETUP: libc::Ioctl = ioc(IOC_WRITE, b'U', 3, size_of::<UinputSetup>());
    const UI_ABS_SETUP: libc::Ioctl = ioc(IOC_WRITE, b'U', 4, size_of::<UinputAbsSetup>());
    const UI_SET_EVBIT: libc::Ioctl = ioc(IOC_WRITE, b'U', 100, size_of::<c_int>());
    const UI_SET_KEYBIT: libc::Ioctl = ioc(IOC_WRITE, b'U', 101, size_of::<c_int>());
    const UI_SET_RELBIT: libc::Ioctl = ioc(IOC_WRITE, b'U', 102, size_of::<c_int>());
    const UI_SET_ABSBIT: libc::Ioctl = ioc(IOC_WRITE, b'U', 103, size_of::<c_int>());
    const UI_SET_PROPBIT: libc::Ioctl = ioc(IOC_WRITE, b'U', 110, size_of::<c_int>());

    struct UinputFd {
        fd: OwnedFd,
        created: bool,
    }

    impl UinputFd {
        fn open() -> Result<Self, String> {
            let path = c"/dev/uinput";
            // SAFETY: `path` is a valid NUL-terminated static C string.
            let raw = unsafe {
                libc::open(
                    path.as_ptr(),
                    libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if raw < 0 {
                return Err(format!(
                    "open /dev/uinput: {}",
                    std::io::Error::last_os_error()
                ));
            }
            // SAFETY: `raw` is a freshly opened valid file descriptor owned solely by us.
            let fd = unsafe { OwnedFd::from_raw_fd(raw) };
            Ok(Self { fd, created: false })
        }

        fn ioctl_int(&self, req: libc::Ioctl, val: u16) -> Result<(), String> {
            // SAFETY: valid `/dev/uinput` fd and integer bitmask ioctl (`UI_SET_*BIT`).
            let rc = unsafe { libc::ioctl(self.fd.as_raw_fd(), req, c_int::from(val)) };
            if rc < 0 {
                return Err(format!(
                    "uinput ioctl {req:#x} ({val:#x}): {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        }

        fn set_evbit(&self, bit: u16) -> Result<(), String> {
            self.ioctl_int(UI_SET_EVBIT, bit)
        }

        fn set_keybit(&self, bit: u16) -> Result<(), String> {
            self.ioctl_int(UI_SET_KEYBIT, bit)
        }

        fn set_relbit(&self, bit: u16) -> Result<(), String> {
            self.ioctl_int(UI_SET_RELBIT, bit)
        }

        fn set_absbit(&self, bit: u16) -> Result<(), String> {
            self.ioctl_int(UI_SET_ABSBIT, bit)
        }

        fn set_propbit(&self, bit: u16) -> Result<(), String> {
            self.ioctl_int(UI_SET_PROPBIT, bit)
        }

        fn abs_setup(
            &self,
            code: u16,
            minimum: i32,
            maximum: i32,
            resolution: i32,
        ) -> Result<(), String> {
            self.set_absbit(code)?;
            let setup = UinputAbsSetup {
                code,
                absinfo: InputAbsInfo {
                    value: 0,
                    minimum,
                    maximum,
                    fuzz: 0,
                    flat: 0,
                    resolution,
                },
            };
            // SAFETY: `setup` is properly initialized `#[repr(C)]` `uinput_abs_setup`.
            let rc = unsafe { libc::ioctl(self.fd.as_raw_fd(), UI_ABS_SETUP, &setup) };
            if rc < 0 {
                return Err(format!(
                    "UI_ABS_SETUP ({code:#x}): {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        }

        fn dev_setup_and_create(&mut self, name: &str, product: u16) -> Result<(), String> {
            let mut name_buf = [0u8; UINPUT_MAX_NAME_SIZE];
            let bytes = name.as_bytes();
            let copy_len = bytes.len().min(UINPUT_MAX_NAME_SIZE - 1);
            name_buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
            let setup = UinputSetup {
                id: InputId {
                    bustype: BUS_VIRTUAL,
                    vendor: 0x1d6b,
                    product,
                    version: 1,
                },
                name: name_buf,
                ff_effects_max: 0,
            };
            // SAFETY: `setup` is a valid `#[repr(C)]` `uinput_setup` struct.
            let rc = unsafe { libc::ioctl(self.fd.as_raw_fd(), UI_DEV_SETUP, &setup) };
            if rc < 0 {
                return Err(format!(
                    "UI_DEV_SETUP ({name}): {}",
                    std::io::Error::last_os_error()
                ));
            }
            // SAFETY: `UI_DEV_CREATE` takes no argument.
            let rc = unsafe { libc::ioctl(self.fd.as_raw_fd(), UI_DEV_CREATE) };
            if rc < 0 {
                return Err(format!(
                    "UI_DEV_CREATE ({name}): {}",
                    std::io::Error::last_os_error()
                ));
            }
            self.created = true;
            Ok(())
        }

        fn write_events(&self, events: &[InputEvent]) -> Result<(), String> {
            if events.is_empty() {
                return Ok(());
            }
            let raw: Vec<libc::input_event> = events
                .iter()
                .map(|ev| libc::input_event {
                    time: libc::timeval {
                        tv_sec: 0,
                        tv_usec: 0,
                    },
                    type_: ev.ty,
                    code: ev.code,
                    value: ev.value,
                })
                .collect();
            let bytes_len = raw.len() * size_of::<libc::input_event>();
            let mut ptr = raw.as_ptr().cast::<u8>();
            let mut remaining = bytes_len;
            while remaining > 0 {
                // SAFETY: `ptr` points within `raw` for at least `remaining` bytes.
                let n = unsafe { libc::write(self.fd.as_raw_fd(), ptr.cast(), remaining) };
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(format!("uinput write: {err}"));
                }
                let wrote = n as usize;
                // SAFETY: kernel reported `wrote <= remaining` bytes consumed.
                ptr = unsafe { ptr.add(wrote) };
                remaining -= wrote;
            }
            Ok(())
        }
    }

    impl Drop for UinputFd {
        fn drop(&mut self) {
            if self.created {
                // SAFETY: valid created `/dev/uinput` fd; ignore errors on teardown.
                unsafe {
                    libc::ioctl(self.fd.as_raw_fd(), UI_DEV_DESTROY);
                }
            }
        }
    }

    /// Virtual Linux `/dev/uinput` graphics tablet (`"Skiff Virtual Pen"`) compatible with
    /// `libinput` (`wp_tablet_tool_v2` on Wayland, `xf86-input-libinput` / XInput2 on Xorg).
    pub struct VirtualTablet {
        dev: UinputFd,
        encoder: TabletEncoder,
    }

    impl VirtualTablet {
        pub fn open() -> Result<Self, String> {
            let mut dev = UinputFd::open()?;
            dev.set_evbit(EV_SYN)?;
            dev.set_evbit(EV_KEY)?;
            dev.set_evbit(EV_ABS)?;
            dev.set_propbit(INPUT_PROP_DIRECT)?;

            for btn in [
                BTN_TOOL_PEN,
                BTN_TOOL_RUBBER,
                BTN_TOUCH,
                BTN_STYLUS,
                BTN_STYLUS2,
                BTN_STYLUS3,
            ] {
                dev.set_keybit(btn)?;
            }

            dev.abs_setup(ABS_X, 0, ABS_COORD_MAX, ABS_COORD_RESOLUTION)?;
            dev.abs_setup(ABS_Y, 0, ABS_COORD_MAX, ABS_COORD_RESOLUTION)?;
            dev.abs_setup(ABS_PRESSURE, 0, ABS_PRESSURE_MAX, 0)?;
            dev.abs_setup(ABS_DISTANCE, 0, ABS_DISTANCE_MAX, 0)?;
            dev.abs_setup(ABS_TILT_X, ABS_TILT_MIN, ABS_TILT_MAX, ABS_TILT_RESOLUTION)?;
            dev.abs_setup(ABS_TILT_Y, ABS_TILT_MIN, ABS_TILT_MAX, ABS_TILT_RESOLUTION)?;
            dev.abs_setup(ABS_Z, 0, ABS_ROTATION_MAX, ABS_ROTATION_RESOLUTION)?;

            dev.dev_setup_and_create("Skiff Virtual Pen", 0x0001)?;
            Ok(Self {
                dev,
                encoder: TabletEncoder::new(),
            })
        }

        pub fn inject(&mut self, frame: &TabletFrame, screen_w: u32, screen_h: u32) {
            let events = self.encoder.encode(frame, screen_w, screen_h);
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual tablet write failed: {e}");
            }
        }

        pub fn release_all(&mut self) {
            let events = self.encoder.release_all();
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual tablet release_all failed: {e}");
            }
        }
    }

    /// Virtual Linux `/dev/uinput` pointer supporting absolute positioning, 5 mouse buttons,
    /// and hi-res 1/120th-detent smooth scrolling (`REL_WHEEL_HI_RES` / `REL_HWHEEL_HI_RES`).
    pub struct VirtualPointer {
        dev: UinputFd,
        encoder: PointerEncoder,
    }

    impl VirtualPointer {
        /// Opens a full virtual pointer (absolute motion + buttons + hi-res smooth scroll),
        /// used on Wayland compositors without `LIBEI_SOCKET`.
        pub fn open() -> Result<Self, String> {
            let mut dev = UinputFd::open()?;
            dev.set_evbit(EV_SYN)?;
            dev.set_evbit(EV_KEY)?;
            dev.set_evbit(EV_ABS)?;
            dev.set_evbit(EV_REL)?;

            for btn in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE, BTN_SIDE, BTN_EXTRA] {
                dev.set_keybit(btn)?;
            }
            dev.abs_setup(ABS_X, 0, ABS_COORD_MAX, ABS_COORD_RESOLUTION)?;
            dev.abs_setup(ABS_Y, 0, ABS_COORD_MAX, ABS_COORD_RESOLUTION)?;
            for rel in [REL_WHEEL, REL_HWHEEL, REL_WHEEL_HI_RES, REL_HWHEEL_HI_RES] {
                dev.set_relbit(rel)?;
            }

            dev.dev_setup_and_create("Skiff Virtual Pointer", 0x0002)?;
            Ok(Self {
                dev,
                encoder: PointerEncoder::new(),
            })
        }

        /// Opens a relative scroll-only virtual mouse (no `ABS_X`/`ABS_Y`) for injecting
        /// `REL_WHEEL_HI_RES` / `REL_HWHEEL_HI_RES` smooth scroll on unpatched Xorg servers
        /// while `XTEST` handles absolute pointer motion and buttons.
        pub fn open_hires_scroll() -> Result<Self, String> {
            let mut dev = UinputFd::open()?;
            dev.set_evbit(EV_SYN)?;
            dev.set_evbit(EV_KEY)?;
            dev.set_evbit(EV_REL)?;

            dev.set_keybit(BTN_LEFT)?;
            for rel in [
                REL_X,
                REL_Y,
                REL_WHEEL,
                REL_HWHEEL,
                REL_WHEEL_HI_RES,
                REL_HWHEEL_HI_RES,
            ] {
                dev.set_relbit(rel)?;
            }

            dev.dev_setup_and_create("Skiff Virtual Scroll", 0x0003)?;
            Ok(Self {
                dev,
                encoder: PointerEncoder::new(),
            })
        }

        pub fn motion(&mut self, pt: Point, screen_w: u32, screen_h: u32) {
            let events = self.encoder.encode_motion(pt, screen_w, screen_h);
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual pointer motion write failed: {e}");
            }
        }

        pub fn button(&mut self, button: Button, state: ButtonState) {
            let events = self.encoder.encode_button(button, state);
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual pointer button write failed: {e}");
            }
        }

        pub fn scroll_v120(&mut self, dx_120: i32, dy_120: i32) {
            let events = self.encoder.encode_scroll_v120(dx_120, dy_120);
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual pointer scroll write failed: {e}");
            }
        }

        pub fn release_all(&mut self) {
            let events = self.encoder.release_all();
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual pointer release_all failed: {e}");
            }
        }
    }

    /// Virtual Linux `/dev/uinput` keyboard registering all 144 USB HID -> `evdev` keys,
    /// used on Wayland compositors without `LIBEI_SOCKET`.
    pub struct VirtualKeyboard {
        dev: UinputFd,
        held: HashSet<KeyUsage>,
    }

    impl VirtualKeyboard {
        pub fn open() -> Result<Self, String> {
            let mut dev = UinputFd::open()?;
            dev.set_evbit(EV_SYN)?;
            dev.set_evbit(EV_KEY)?;
            for usage in KeyUsage::ALL {
                dev.set_keybit(usage.evdev())?;
            }
            dev.dev_setup_and_create("Skiff Virtual Keyboard", 0x0004)?;
            Ok(Self {
                dev,
                held: HashSet::new(),
            })
        }

        pub fn key(&mut self, usage: KeyUsage, state: KeyState) {
            let pressed = match state {
                KeyState::Pressed => {
                    if !self.held.insert(usage) {
                        return;
                    }
                    true
                }
                KeyState::Released => {
                    if !self.held.remove(&usage) {
                        return;
                    }
                    false
                }
                // Wayland compositors/clients synthesize key repeat natively while held.
                KeyState::Repeated => return,
            };
            let events = [
                InputEvent::key(usage.evdev(), pressed),
                InputEvent::syn_report(),
            ];
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual keyboard key write failed: {e}");
            }
        }

        /// Taps `usage` while preserving its physical held state.
        pub fn tap(&self, usage: KeyUsage) {
            let code = usage.evdev();
            let events = if self.held.contains(&usage) {
                [
                    InputEvent::key(code, false),
                    InputEvent::syn_report(),
                    InputEvent::key(code, true),
                    InputEvent::syn_report(),
                ]
            } else {
                [
                    InputEvent::key(code, true),
                    InputEvent::syn_report(),
                    InputEvent::key(code, false),
                    InputEvent::syn_report(),
                ]
            };
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual keyboard tap write failed: {e}");
            }
        }

        /// Emits a raw press or release without mutating `held` (used for temporary modifier
        /// masking during `TextCommit`).
        pub fn raw_key(&self, usage: KeyUsage, pressed: bool) {
            let events = [
                InputEvent::key(usage.evdev(), pressed),
                InputEvent::syn_report(),
            ];
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual keyboard raw_key write failed: {e}");
            }
        }

        pub fn held(&self) -> &HashSet<KeyUsage> {
            &self.held
        }

        pub fn release_all(&mut self) {
            if self.held.is_empty() {
                return;
            }
            let mut events = Vec::with_capacity(self.held.len() + 1);
            for usage in self.held.drain() {
                events.push(InputEvent::key(usage.evdev(), false));
            }
            events.push(InputEvent::syn_report());
            if let Err(e) = self.dev.write_events(&events) {
                log::warn!("virtual keyboard release_all failed: {e}");
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{VirtualKeyboard, VirtualPointer, VirtualTablet};

// ---------------------------------------------------------------------------
// Unit tests (run on macOS, Linux, and CI without requiring `/dev/uinput`).

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::TabletButtonChange;
    use std::mem::size_of;

    fn sample(
        x_px: u32,
        y_px: u32,
        pressure: u16,
        distance: u16,
        tilt_x_deg: i32,
        tilt_y_deg: i32,
        rot_deg: u32,
    ) -> TabletSample {
        TabletSample::new(
            Point::new(x_px * 256, y_px * 256).unwrap(),
            pressure,
            distance,
            tilt_x_deg * 256,
            tilt_y_deg * 256,
            rot_deg * 256,
            0,
        )
        .unwrap()
    }

    #[test]
    fn uinput_kernel_struct_sizes_match_linux_abi() {
        assert_eq!(size_of::<InputId>(), 8);
        assert_eq!(size_of::<UinputSetup>(), 92);
        assert_eq!(size_of::<InputAbsInfo>(), 24);
        assert_eq!(size_of::<UinputAbsSetup>(), 28);
    }

    #[test]
    fn axis_scaling_maps_coordinates_tilt_and_barrel_roll_accurately() {
        assert_eq!(point_to_abs(Point::new(0, 0).unwrap(), 1920, 1080), (0, 0));
        assert_eq!(
            point_to_abs(Point::new(1920 * 256, 1080 * 256).unwrap(), 1920, 1080),
            (65_535, 65_535)
        );
        // Center maps to midpoint (~32768).
        assert_eq!(
            point_to_abs(Point::new(960 * 256, 540 * 256).unwrap(), 1920, 1080),
            (32_768, 32_768)
        );
        // Out-of-bounds raced coordinates clamp cleanly; zero screen extent never panics.
        assert_eq!(
            point_to_abs(Point::new(4000 * 256, 4000 * 256).unwrap(), 1920, 1080),
            (65_535, 65_535)
        );
        assert_eq!(
            point_to_abs(Point::new(128, 128).unwrap(), 0, 0),
            (32_768, 32_768)
        );

        assert_eq!(tilt_256_to_deg(0), 0);
        assert_eq!(tilt_256_to_deg(23_040), 90);
        assert_eq!(tilt_256_to_deg(-23_040), -90);
        assert_eq!(tilt_256_to_deg(128), 1);
        assert_eq!(tilt_256_to_deg(-128), -1);

        assert_eq!(rotation_256_to_abs_z(0), 0);
        assert_eq!(rotation_256_to_abs_z(46_080), 1_800);
        assert_eq!(rotation_256_to_abs_z(92_159), 3_599);
    }

    #[test]
    fn tablet_proximity_hover_contact_coalesced_motion_and_out_sequence() {
        let mut enc = TabletEncoder::new();

        // 1. ProximityIn (hovering with distance=20000, pressure forced to 0).
        let prox = TabletFrame::ProximityIn(TabletProximityIn {
            tool: TabletTool::Pen,
            pose: sample(960, 540, 0, 20_000, 15, -30, 90),
        });
        let evs = encode_tablet_events(&mut enc, &prox, 1920, 1080);
        assert_eq!(enc.active_tool(), Some(TabletTool::Pen));
        assert!(!enc.tip_down());
        assert_eq!(evs[0], InputEvent::key(BTN_TOOL_PEN, true));
        assert!(evs.contains(&InputEvent::abs(ABS_X, 32_768)));
        assert!(evs.contains(&InputEvent::abs(ABS_Y, 32_768)));
        assert!(evs.contains(&InputEvent::abs(ABS_DISTANCE, 20_000)));
        assert!(evs.contains(&InputEvent::abs(ABS_PRESSURE, 0)));
        assert!(evs.contains(&InputEvent::abs(ABS_TILT_X, 15)));
        assert!(evs.contains(&InputEvent::abs(ABS_TILT_Y, -30)));
        assert!(evs.contains(&InputEvent::abs(ABS_Z, 900)));
        assert_eq!(evs.last(), Some(&InputEvent::syn_report()));

        // 2. Motion with 2 coalesced samples + tip Down + Stylus button press:
        //    - Sample 0 emits while still hovering (own SYN_REPORT).
        //    - Sample 1 emits with BTN_TOUCH=1, ABS_DISTANCE=0, BTN_STYLUS=1, ABS_PRESSURE=40000.
        let m = TabletFrame::Motion(
            TabletMotion::new(
                vec![
                    sample(100, 100, 0, 10_000, 10, 10, 45),
                    sample(200, 200, 40_000, 5_000, 20, 20, 180),
                ],
                Some(TabletTip::Down),
                vec![TabletButtonChange {
                    button: TabletButton::Stylus,
                    state: ButtonState::Pressed,
                }],
            )
            .unwrap(),
        );
        let evs = encode_tablet_events(&mut enc, &m, 1920, 1080);
        assert!(enc.tip_down());
        let syn_count = evs
            .iter()
            .filter(|&&e| e == InputEvent::syn_report())
            .count();
        assert_eq!(
            syn_count, 2,
            "every coalesced sample gets its own SYN_REPORT"
        );
        let packets: Vec<&[InputEvent]> = evs
            .split(|&e| e == InputEvent::syn_report())
            .filter(|p| !p.is_empty())
            .collect();
        assert_eq!(packets.len(), 2);
        // First packet: hovering sample 0.
        assert!(packets[0].contains(&InputEvent::abs(ABS_DISTANCE, 10_000)));
        // Second packet: tip down forces ABS_DISTANCE=0 and emits pressure=40000 + BTN_STYLUS=1.
        assert!(packets[1].contains(&InputEvent::key(BTN_TOUCH, true)));
        assert!(packets[1].contains(&InputEvent::abs(ABS_DISTANCE, 0)));
        assert!(packets[1].contains(&InputEvent::key(BTN_STYLUS, true)));
        assert!(packets[1].contains(&InputEvent::abs(ABS_PRESSURE, 40_000)));
        assert!(packets[1].contains(&InputEvent::abs(ABS_Z, 1_800)));
        assert!(
            !packets[1]
                .iter()
                .any(|e| e.ty == EV_ABS && e.code == ABS_DISTANCE && e.value != 0),
            "non-zero ABS_DISTANCE must never be emitted while BTN_TOUCH == 1"
        );

        // 3. Switching directly to Eraser cleanly exits Pen first.
        let switch = TabletFrame::ProximityIn(TabletProximityIn {
            tool: TabletTool::Eraser,
            pose: sample(500, 500, 0, 8_000, 0, 0, 0),
        });
        let evs = encode_tablet_events(&mut enc, &switch, 1920, 1080);
        assert_eq!(enc.active_tool(), Some(TabletTool::Eraser));
        assert!(!enc.tip_down());
        assert!(evs.contains(&InputEvent::key(BTN_TOUCH, false)));
        assert!(evs.contains(&InputEvent::key(BTN_STYLUS, false)));
        assert!(evs.contains(&InputEvent::key(BTN_TOOL_PEN, false)));
        assert!(evs.contains(&InputEvent::key(BTN_TOOL_RUBBER, true)));

        // 4. ProximityOut releases tool cleanly and is idempotent.
        let out = encode_tablet_events(&mut enc, &TabletFrame::ProximityOut, 1920, 1080);
        assert_eq!(enc.active_tool(), None);
        assert_eq!(
            out,
            vec![
                InputEvent::key(BTN_TOOL_RUBBER, false),
                InputEvent::syn_report()
            ]
        );
        assert!(enc.release_all().is_empty());
    }

    #[test]
    fn pointer_encoder_sign_conventions_and_coarse_detent_accumulator() {
        let mut ptr = PointerEncoder::new();

        // Downward scroll (+dy_120 = +60) maps to negative REL_WHEEL_HI_RES (-60), no coarse yet.
        let ev1 = ptr.encode_scroll_v120(0, 60);
        assert_eq!(
            ev1,
            vec![
                InputEvent::rel(REL_WHEEL_HI_RES, -60),
                InputEvent::syn_report()
            ]
        );

        // Another +60 crosses -120 -> emits coarse REL_WHEEL = -1 alongside REL_WHEEL_HI_RES = -60.
        let ev2 = ptr.encode_scroll_v120(0, 60);
        assert_eq!(
            ev2,
            vec![
                InputEvent::rel(REL_WHEEL_HI_RES, -60),
                InputEvent::rel(REL_WHEEL, -1),
                InputEvent::syn_report()
            ]
        );

        // Rightward scroll (+dx_120 = +120) maps to positive REL_HWHEEL_HI_RES (+120) & REL_HWHEEL (+1).
        let ev3 = ptr.encode_scroll_v120(120, 0);
        assert_eq!(
            ev3,
            vec![
                InputEvent::rel(REL_HWHEEL_HI_RES, 120),
                InputEvent::rel(REL_HWHEEL, 1),
                InputEvent::syn_report()
            ]
        );

        // Buttons deduplicate and release cleanly on release_all().
        assert_eq!(
            ptr.encode_button(Button::Primary, ButtonState::Pressed),
            vec![InputEvent::key(BTN_LEFT, true), InputEvent::syn_report()]
        );
        assert!(ptr
            .encode_button(Button::Primary, ButtonState::Pressed)
            .is_empty());
        assert_eq!(
            ptr.release_all(),
            vec![InputEvent::key(BTN_LEFT, false), InputEvent::syn_report()]
        );
    }
}
