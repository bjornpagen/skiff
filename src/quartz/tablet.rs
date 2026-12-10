//! Apple Pencil Pro & graphics tablet injection on macOS.
//!
//! Automatically selects the highest-fidelity available path at startup:
//! - **Path M-B (`QuartzTablet::Hid`)**: native virtual USB HID Pen digitizer via
//!   `IOHIDUserDevice` when the binary holds `com.apple.developer.hid.virtual.device`.
//! - **Path M-A (`QuartzTablet::CgEvent`)**: zero-entitlement `CGEventPost` injection
//!   emitting paired `kCGEventTabletProximity`, `kCGEventMouseSubtypeTabletPoint` mouse
//!   events, standalone `kCGEventTabletPointer` hover telemetry, and hover barrel clicks.

use super::ffi::*;
use super::hid_tablet::HidTablet;
use super::DisplayGeometry;
use crate::protocol::{
    ButtonState, TabletButton, TabletButtonChange, TabletFrame, TabletProximityIn, TabletSample,
    TabletTip, TabletTool,
};
use std::time::{Duration, Instant};

/// Emulated vendor ID (Wacom Co., Ltd. `0x056A`) recognized by AppKit and creative apps.
pub const TABLET_VENDOR_ID: i64 = 0x056A;
pub const TABLET_ID: i64 = 1;
pub const TABLET_POINTER_ID: i64 = 0;
pub const TABLET_DEVICE_ID: i64 = 1;
pub const TABLET_SYSTEM_ID: i64 = 1;
pub const TABLET_VENDOR_PTR_PEN: i64 = 0x0802;
pub const TABLET_VENDOR_PTR_ERASER: i64 = 0x080A;

/// Tablet button bitmask bits for `kCGTabletEventPointButtons`.
pub const TABLET_BTN_TIP: u8 = 1 << 0;
pub const TABLET_BTN_STYLUS: u8 = 1 << 1;
pub const TABLET_BTN_STYLUS2: u8 = 1 << 2;
pub const TABLET_BTN_STYLUS3: u8 = 1 << 3;

/// Plain copyable snapshot of one stylus telemetry sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabletPose {
    pub x_fixed: u32,
    pub y_fixed: u32,
    pub pressure: u16,
    pub distance: u16,
    pub tilt_x_256: i32,
    pub tilt_y_256: i32,
    pub rotation_256: u32,
}

impl From<&TabletSample> for TabletPose {
    fn from(s: &TabletSample) -> Self {
        let at = s.at();
        Self {
            x_fixed: at.x(),
            y_fixed: at.y(),
            pressure: s.pressure(),
            distance: s.distance(),
            tilt_x_256: s.tilt_x_256(),
            tilt_y_256: s.tilt_y_256(),
            rotation_256: s.rotation_256(),
        }
    }
}

/// Converted Quartz/AppKit tablet point fields matching `NSEvent.h` & `IOLLEvent.h`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuartzTabletPoint {
    pub location: CGPoint,
    pub abs_x: i64,
    pub abs_y: i64,
    pub abs_z: i64,
    pub buttons: i64,
    pub pressure: f64,
    pub tilt_x: f64,
    pub tilt_y: f64,
    pub rotation: f64,
    pub device_id: i64,
}

/// Converts a protocol pressure value (`0..=65535`) to AppKit `0.0..=1.0`.
#[inline]
pub fn normalize_pressure(pressure: u16) -> f64 {
    (f64::from(pressure) / 65_535.0).clamp(0.0, 1.0)
}

/// Converts 1/256th-degree tilt (`-23040..=23040`) to Wacom/AppKit `-1.0..=1.0` over ±60°.
#[inline]
pub fn normalize_tilt(tilt_256: i32) -> f64 {
    (f64::from(tilt_256) / 256.0 / 60.0).clamp(-1.0, 1.0)
}

/// Converts 1/256th-degree clockwise rotation (`0..=92159`) to degrees `[0.0, 360.0)`.
#[inline]
pub fn normalize_rotation(rotation_256: u32) -> f64 {
    f64::from(rotation_256) / 256.0
}

/// Returns the `kCGTabletEventPointButtons` bit for a [`TabletButton`].
#[inline]
pub const fn tablet_button_bit(button: TabletButton) -> u8 {
    match button {
        TabletButton::Stylus => TABLET_BTN_STYLUS,
        TabletButton::Stylus2 => TABLET_BTN_STYLUS2,
        TabletButton::Stylus3 => TABLET_BTN_STYLUS3,
    }
}

/// Combines tip contact and held barrel buttons into `kCGTabletEventPointButtons`.
#[inline]
pub const fn combine_button_mask(tip_down: bool, held_buttons: u8) -> u8 {
    (if tip_down { TABLET_BTN_TIP } else { 0 }) | (held_buttons & !TABLET_BTN_TIP)
}

/// Converts a [`TabletPose`] + active button mask into [`QuartzTabletPoint`].
pub fn pose_to_quartz_point(
    pose: TabletPose,
    tip_down: bool,
    held_buttons: u8,
    geom: DisplayGeometry,
) -> QuartzTabletPoint {
    let location = geom.fixed_to_cg_point(pose.x_fixed, pose.y_fixed);
    let buttons = i64::from(combine_button_mask(tip_down, held_buttons));
    let pressure = if tip_down {
        normalize_pressure(pose.pressure)
    } else {
        0.0
    };
    QuartzTabletPoint {
        location,
        abs_x: i64::from(pose.x_fixed),
        abs_y: i64::from(pose.y_fixed),
        abs_z: i64::from(pose.distance),
        buttons,
        pressure,
        tilt_x: normalize_tilt(pose.tilt_x_256),
        tilt_y: normalize_tilt(pose.tilt_y_256),
        rotation: normalize_rotation(pose.rotation_256),
        device_id: TABLET_DEVICE_ID,
    }
}

/// Maps [`TabletTool`] to `(NX_TABLET_POINTER_*, vendor_pointer_type)`.
#[inline]
pub const fn tool_pointer_types(tool: TabletTool) -> (i64, i64) {
    match tool {
        TabletTool::Pen => (NX_TABLET_POINTER_PEN, TABLET_VENDOR_PTR_PEN),
        TabletTool::Eraser => (NX_TABLET_POINTER_ERASER, TABLET_VENDOR_PTR_ERASER),
    }
}

/// Inspectable Quartz tablet event emitted by [`CgEventTablet`] planning logic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlannedTabletEvent {
    Proximity {
        enter: bool,
        tool: TabletTool,
        location: CGPoint,
    },
    MousePoint {
        event_type: u32,
        mouse_button: u32,
        click_state: i64,
        point: QuartzTabletPoint,
    },
    TabletPointer {
        point: QuartzTabletPoint,
    },
}

/// Active proximity state of [`CgEventTablet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabletState {
    OutOfProximity,
    InProximity {
        tool: TabletTool,
        tip_down: bool,
        held_buttons: u8,
        hover_right_down: bool,
        hover_middle_down: bool,
        last_pose: TabletPose,
    },
}

/// Zero-entitlement `CGEventPost` tablet state machine & injector (Path M-A).
pub struct CgEventTablet {
    src: CGEventSourceRef,
    state: TabletState,
    last_tap_at: Instant,
    last_tap_loc: CGPoint,
    tap_count: i64,
}

// SAFETY: owned exclusively by the dedicated input thread.
unsafe impl Send for CgEventTablet {}

impl CgEventTablet {
    /// Creates a new `CgEventTablet` using `src` (borrowed/retained separately by `QuartzInjector`;
    /// pass null only in pure unit tests that call `plan_*` without posting).
    pub fn new(src: CGEventSourceRef) -> Self {
        Self {
            src,
            state: TabletState::OutOfProximity,
            last_tap_at: Instant::now() - Duration::from_secs(10),
            last_tap_loc: CGPoint::default(),
            tap_count: 1,
        }
    }

    #[cfg(test)]
    pub fn state(&self) -> TabletState {
        self.state
    }

    /// Plans the ordered Quartz events for a [`TabletFrame`] and updates internal state.
    pub fn plan_frame(
        &mut self,
        frame: &TabletFrame,
        geom: DisplayGeometry,
    ) -> Vec<PlannedTabletEvent> {
        match frame {
            TabletFrame::ProximityIn(TabletProximityIn { tool, pose }) => {
                self.plan_proximity_in(*tool, TabletPose::from(pose), geom)
            }
            TabletFrame::Motion(motion) => {
                let poses: Vec<TabletPose> =
                    motion.samples().iter().map(TabletPose::from).collect();
                self.plan_motion(&poses, motion.tip(), motion.buttons(), geom)
            }
            TabletFrame::ProximityOut => self.plan_proximity_out(geom),
        }
    }

    /// Pure state transition for `ProximityIn`.
    pub fn plan_proximity_in(
        &mut self,
        tool: TabletTool,
        pose: TabletPose,
        geom: DisplayGeometry,
    ) -> Vec<PlannedTabletEvent> {
        let mut out = Vec::with_capacity(4);
        if matches!(self.state, TabletState::InProximity { .. }) {
            out.extend(self.plan_proximity_out(geom));
        }
        let point = pose_to_quartz_point(pose, false, 0, geom);
        out.push(PlannedTabletEvent::Proximity {
            enter: true,
            tool,
            location: point.location,
        });
        out.push(PlannedTabletEvent::MousePoint {
            event_type: kCGEventMouseMoved,
            mouse_button: kCGMouseButtonLeft,
            click_state: 0,
            point,
        });
        self.state = TabletState::InProximity {
            tool,
            tip_down: false,
            held_buttons: 0,
            hover_right_down: false,
            hover_middle_down: false,
            last_pose: pose,
        };
        out
    }

    /// Pure state transition for `Motion` (intermediate samples, then final pose + tip + buttons).
    pub fn plan_motion(
        &mut self,
        poses: &[TabletPose],
        tip: Option<TabletTip>,
        buttons: &[TabletButtonChange],
        geom: DisplayGeometry,
    ) -> Vec<PlannedTabletEvent> {
        let mut out = Vec::with_capacity(poses.len() * 2 + 4);

        // Auto-enter proximity if a stray motion frame arrives while OutOfProximity.
        if matches!(self.state, TabletState::OutOfProximity) {
            let initial = poses.first().copied().unwrap_or_default();
            let loc = geom.fixed_to_cg_point(initial.x_fixed, initial.y_fixed);
            out.push(PlannedTabletEvent::Proximity {
                enter: true,
                tool: TabletTool::Pen,
                location: loc,
            });
            self.state = TabletState::InProximity {
                tool: TabletTool::Pen,
                tip_down: false,
                held_buttons: 0,
                hover_right_down: false,
                hover_middle_down: false,
                last_pose: initial,
            };
        }

        let TabletState::InProximity {
            tool,
            mut tip_down,
            mut held_buttons,
            mut hover_right_down,
            mut hover_middle_down,
            mut last_pose,
        } = self.state
        else {
            unreachable!("state ensured InProximity above");
        };

        // 1. Intermediate samples (0..N-1) at full rate.
        let (intermediates, final_pose_opt) = match poses.split_last() {
            Some((last, rest)) => (rest, Some(*last)),
            None => (&[][..], None),
        };

        for &pose in intermediates {
            let point = pose_to_quartz_point(pose, tip_down, held_buttons, geom);
            let ev_type = if tip_down {
                kCGEventLeftMouseDragged
            } else {
                kCGEventMouseMoved
            };
            out.push(PlannedTabletEvent::MousePoint {
                event_type: ev_type,
                mouse_button: kCGMouseButtonLeft,
                click_state: 0,
                point,
            });
            if !tip_down && hover_telemetry_changed(last_pose, pose) {
                out.push(PlannedTabletEvent::TabletPointer { point });
            }
            last_pose = pose;
        }

        // 2. Final sample + tip transition + barrel button changes.
        let prev_pose = last_pose;
        let final_pose = final_pose_opt.unwrap_or(last_pose);
        let had_final_sample = final_pose_opt.is_some();

        // Update barrel buttons and synthesize clean secondary/tertiary clicks when hovering.
        let mut button_changed = false;
        let mut barrel_click_emitted = false;
        for ch in buttons {
            let bit = tablet_button_bit(ch.button);
            let want = match ch.state {
                ButtonState::Pressed => true,
                ButtonState::Released => false,
            };
            let was = (held_buttons & bit) != 0;
            if want == was {
                continue;
            }
            button_changed = true;
            if want {
                held_buttons |= bit;
            } else {
                held_buttons &= !bit;
            }
            let point = pose_to_quartz_point(final_pose, tip_down, held_buttons, geom);
            match ch.button {
                TabletButton::Stylus => {
                    if want && !tip_down && !hover_right_down {
                        hover_right_down = true;
                        barrel_click_emitted = true;
                        out.push(PlannedTabletEvent::MousePoint {
                            event_type: kCGEventRightMouseDown,
                            mouse_button: kCGMouseButtonRight,
                            click_state: 1,
                            point,
                        });
                    } else if !want && hover_right_down {
                        hover_right_down = false;
                        barrel_click_emitted = true;
                        out.push(PlannedTabletEvent::MousePoint {
                            event_type: kCGEventRightMouseUp,
                            mouse_button: kCGMouseButtonRight,
                            click_state: 1,
                            point,
                        });
                    }
                }
                TabletButton::Stylus2 => {
                    if want && !tip_down && !hover_middle_down {
                        hover_middle_down = true;
                        barrel_click_emitted = true;
                        out.push(PlannedTabletEvent::MousePoint {
                            event_type: kCGEventOtherMouseDown,
                            mouse_button: kCGMouseButtonCenter,
                            click_state: 1,
                            point,
                        });
                    } else if !want && hover_middle_down {
                        hover_middle_down = false;
                        barrel_click_emitted = true;
                        out.push(PlannedTabletEvent::MousePoint {
                            event_type: kCGEventOtherMouseUp,
                            mouse_button: kCGMouseButtonCenter,
                            click_state: 1,
                            point,
                        });
                    }
                }
                TabletButton::Stylus3 => {}
            }
        }

        // Apply tip transition or emit motion/drag for final sample.
        let tip_transition = match tip {
            Some(TabletTip::Down) if !tip_down => {
                tip_down = true;
                Some(TabletTip::Down)
            }
            Some(TabletTip::Up) if tip_down => {
                tip_down = false;
                Some(TabletTip::Up)
            }
            Some(TabletTip::Down) | Some(TabletTip::Up) | None => None,
        };

        let point = pose_to_quartz_point(final_pose, tip_down, held_buttons, geom);
        match tip_transition {
            Some(TabletTip::Down) => {
                let clicks = self.next_tap_count(point.location);
                out.push(PlannedTabletEvent::MousePoint {
                    event_type: kCGEventLeftMouseDown,
                    mouse_button: kCGMouseButtonLeft,
                    click_state: clicks,
                    point,
                });
            }
            Some(TabletTip::Up) => {
                out.push(PlannedTabletEvent::MousePoint {
                    event_type: kCGEventLeftMouseUp,
                    mouse_button: kCGMouseButtonLeft,
                    click_state: self.tap_count,
                    point,
                });
            }
            None => {
                if had_final_sample {
                    let ev_type = if tip_down {
                        kCGEventLeftMouseDragged
                    } else {
                        kCGEventMouseMoved
                    };
                    out.push(PlannedTabletEvent::MousePoint {
                        event_type: ev_type,
                        mouse_button: kCGMouseButtonLeft,
                        click_state: 0,
                        point,
                    });
                    if !tip_down && hover_telemetry_changed(prev_pose, final_pose) {
                        out.push(PlannedTabletEvent::TabletPointer { point });
                    }
                } else if button_changed && !barrel_click_emitted {
                    out.push(PlannedTabletEvent::TabletPointer { point });
                }
            }
        }

        self.state = TabletState::InProximity {
            tool,
            tip_down,
            held_buttons,
            hover_right_down,
            hover_middle_down,
            last_pose: final_pose,
        };
        out
    }

    /// Pure state transition for `ProximityOut` and `ReleaseAll`.
    pub fn plan_proximity_out(&mut self, geom: DisplayGeometry) -> Vec<PlannedTabletEvent> {
        let TabletState::InProximity {
            tool,
            tip_down,
            hover_right_down,
            hover_middle_down,
            last_pose,
            ..
        } = self.state
        else {
            return Vec::new();
        };
        self.state = TabletState::OutOfProximity;

        let mut out = Vec::with_capacity(4);
        let point = pose_to_quartz_point(last_pose, false, 0, geom);
        if tip_down {
            out.push(PlannedTabletEvent::MousePoint {
                event_type: kCGEventLeftMouseUp,
                mouse_button: kCGMouseButtonLeft,
                click_state: self.tap_count,
                point,
            });
        }
        if hover_right_down {
            out.push(PlannedTabletEvent::MousePoint {
                event_type: kCGEventRightMouseUp,
                mouse_button: kCGMouseButtonRight,
                click_state: 1,
                point,
            });
        }
        if hover_middle_down {
            out.push(PlannedTabletEvent::MousePoint {
                event_type: kCGEventOtherMouseUp,
                mouse_button: kCGMouseButtonCenter,
                click_state: 1,
                point,
            });
        }
        out.push(PlannedTabletEvent::Proximity {
            enter: false,
            tool,
            location: point.location,
        });
        out
    }

    fn next_tap_count(&mut self, loc: CGPoint) -> i64 {
        let near =
            (self.last_tap_loc.x - loc.x).abs() < 6.0 && (self.last_tap_loc.y - loc.y).abs() < 6.0;
        let now = Instant::now();
        if near && now.duration_since(self.last_tap_at) < Duration::from_millis(450) {
            self.tap_count = (self.tap_count % 3) + 1;
        } else {
            self.tap_count = 1;
        }
        self.last_tap_at = now;
        self.last_tap_loc = loc;
        self.tap_count
    }

    /// Injects `frame` into macOS Quartz via `CGEventPost(kCGHIDEventTap, ...)`.
    pub fn inject(&mut self, frame: &TabletFrame, geom: DisplayGeometry, modifier_flags: u64) {
        let planned = self.plan_frame(frame, geom);
        self.post_planned(&planned, modifier_flags);
    }

    /// Cleanly releases tip contact, hover barrel buttons, and tablet proximity.
    pub fn release_all(&mut self, geom: DisplayGeometry, modifier_flags: u64) {
        let planned = self.plan_proximity_out(geom);
        self.post_planned(&planned, modifier_flags);
    }

    fn post_planned(&self, events: &[PlannedTabletEvent], modifier_flags: u64) {
        for &ev in events {
            match ev {
                PlannedTabletEvent::Proximity {
                    enter,
                    tool,
                    location,
                } => self.post_proximity(enter, tool, location, modifier_flags),
                PlannedTabletEvent::MousePoint {
                    event_type,
                    mouse_button,
                    click_state,
                    point,
                } => self.post_mouse_point(
                    event_type,
                    mouse_button,
                    click_state,
                    point,
                    modifier_flags,
                ),
                PlannedTabletEvent::TabletPointer { point } => {
                    self.post_tablet_pointer(point, modifier_flags)
                }
            }
        }
    }

    fn post_proximity(
        &self,
        enter: bool,
        tool: TabletTool,
        location: CGPoint,
        modifier_flags: u64,
    ) {
        let (ptr_type, vendor_ptr_type) = tool_pointer_types(tool);
        // SAFETY: constructs and posts a CoreGraphics `kCGEventTabletProximity` event and releases it.
        unsafe {
            let e = CGEventCreate(self.src);
            if e.is_null() {
                return;
            }
            CGEventSetType(e, kCGEventTabletProximity);
            CGEventSetLocation(e, location);
            CGEventSetFlags(e, modifier_flags | kCGEventFlagMaskNonCoalesced);
            CGEventSetIntegerValueField(e, kCGTabletProximityEventVendorID, TABLET_VENDOR_ID);
            CGEventSetIntegerValueField(e, kCGTabletProximityEventTabletID, TABLET_ID);
            CGEventSetIntegerValueField(e, kCGTabletProximityEventPointerID, TABLET_POINTER_ID);
            CGEventSetIntegerValueField(e, kCGTabletProximityEventDeviceID, TABLET_DEVICE_ID);
            CGEventSetIntegerValueField(e, kCGTabletProximityEventSystemTabletID, TABLET_SYSTEM_ID);
            CGEventSetIntegerValueField(
                e,
                kCGTabletProximityEventVendorPointerType,
                vendor_ptr_type,
            );
            CGEventSetIntegerValueField(e, kCGTabletProximityEventVendorPointerSerialNumber, 1);
            CGEventSetIntegerValueField(e, kCGTabletProximityEventVendorUniqueID, 1);
            CGEventSetIntegerValueField(
                e,
                kCGTabletProximityEventCapabilityMask,
                SKIFF_TABLET_CAPABILITY_MASK,
            );
            CGEventSetIntegerValueField(e, kCGTabletProximityEventPointerType, ptr_type);
            CGEventSetIntegerValueField(
                e,
                kCGTabletProximityEventEnterProximity,
                if enter { 1 } else { 0 },
            );
            CGEventPost(kCGHIDEventTap, e);
            CFRelease(e.cast());
        }
    }

    fn post_mouse_point(
        &self,
        event_type: u32,
        mouse_button: u32,
        click_state: i64,
        point: QuartzTabletPoint,
        modifier_flags: u64,
    ) {
        // SAFETY: constructs a mouse event carrying `kCGEventMouseSubtypeTabletPoint` + tablet fields.
        unsafe {
            let e = CGEventCreateMouseEvent(self.src, event_type, point.location, mouse_button);
            if e.is_null() {
                return;
            }
            CGEventSetFlags(e, modifier_flags | kCGEventFlagMaskNonCoalesced);
            if click_state > 0 {
                CGEventSetIntegerValueField(e, kCGMouseEventClickState, click_state);
            }
            CGEventSetIntegerValueField(e, kCGMouseEventSubtype, kCGEventMouseSubtypeTabletPoint);
            apply_tablet_point_fields(e, point);
            CGEventPost(kCGHIDEventTap, e);
            CFRelease(e.cast());
        }
    }

    fn post_tablet_pointer(&self, point: QuartzTabletPoint, modifier_flags: u64) {
        // SAFETY: constructs a standalone `kCGEventTabletPointer` event for hover telemetry.
        unsafe {
            let e = CGEventCreate(self.src);
            if e.is_null() {
                return;
            }
            CGEventSetType(e, kCGEventTabletPointer);
            CGEventSetLocation(e, point.location);
            CGEventSetFlags(e, modifier_flags | kCGEventFlagMaskNonCoalesced);
            apply_tablet_point_fields(e, point);
            CGEventPost(kCGHIDEventTap, e);
            CFRelease(e.cast());
        }
    }
}

/// Writes all `kCGTabletEvent*` fields (`15..=24`) onto a `CGEventRef`.
unsafe fn apply_tablet_point_fields(e: CGEventRef, point: QuartzTabletPoint) {
    CGEventSetIntegerValueField(e, kCGTabletEventPointX, point.abs_x);
    CGEventSetIntegerValueField(e, kCGTabletEventPointY, point.abs_y);
    CGEventSetIntegerValueField(e, kCGTabletEventPointZ, point.abs_z);
    CGEventSetIntegerValueField(e, kCGTabletEventPointButtons, point.buttons);
    CGEventSetDoubleValueField(e, kCGTabletEventPointPressure, point.pressure);
    CGEventSetDoubleValueField(e, kCGTabletEventTiltX, point.tilt_x);
    CGEventSetDoubleValueField(e, kCGTabletEventTiltY, point.tilt_y);
    CGEventSetDoubleValueField(e, kCGTabletEventRotation, point.rotation);
    CGEventSetDoubleValueField(e, kCGTabletEventTangentialPressure, 0.0);
    CGEventSetIntegerValueField(e, kCGTabletEventDeviceID, point.device_id);
}

#[inline]
fn hover_telemetry_changed(prev: TabletPose, curr: TabletPose) -> bool {
    prev.tilt_x_256 != curr.tilt_x_256
        || prev.tilt_y_256 != curr.tilt_y_256
        || prev.rotation_256 != curr.rotation_256
        || prev.distance != curr.distance
}

/// Active macOS tablet backend: native kernel HID digitizer when entitled, or zero-entitlement
/// `CGEventPost` Wacom tablet emulation otherwise.
pub enum QuartzTablet {
    Hid(HidTablet),
    CgEvent(CgEventTablet),
}

impl QuartzTablet {
    /// Opens the best available tablet injection path on this macOS process.
    pub fn open(src: CGEventSourceRef) -> Self {
        match HidTablet::try_open() {
            Some(hid) => {
                log::info!(
                    "tablet input: native IOHIDUserDevice virtual HID digitizer active \
                     (full Apple Pencil Pro fidelity)"
                );
                Self::Hid(hid)
            }
            None => {
                log::info!(
                    "tablet input: CGEventPost tablet mode active \
                     (set com.apple.developer.hid.virtual.device entitlement for native HID mode)"
                );
                Self::CgEvent(CgEventTablet::new(src))
            }
        }
    }

    pub fn inject(&mut self, frame: &TabletFrame, geom: DisplayGeometry, modifier_flags: u64) {
        match self {
            QuartzTablet::Hid(hid) => hid.inject(frame, geom),
            QuartzTablet::CgEvent(cg) => cg.inject(frame, geom, modifier_flags),
        }
    }

    pub fn release_all(&mut self, geom: DisplayGeometry, modifier_flags: u64) {
        match self {
            QuartzTablet::Hid(hid) => hid.release_all(geom),
            QuartzTablet::CgEvent(cg) => cg.release_all(geom, modifier_flags),
        }
    }
}
