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
    ButtonState, HoverPose, Point, TabletButton, TabletButtonChange, TabletFrame, TabletGesture,
    TabletPose, TabletProximityIn, TabletTool, TabletUpdate,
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
pub fn normalize_tilt(tilt_256: i16) -> f64 {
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

fn zero_hover_pose() -> TabletPose {
    TabletPose::Hover(
        HoverPose::new(
            Point::new(0, 0).expect("origin point is valid"),
            0,
            0,
            0,
            0,
            0,
        )
        .expect("zero hover pose is valid"),
    )
}

fn as_hover_pose(pose: &TabletPose) -> TabletPose {
    TabletPose::Hover(
        HoverPose::new(
            pose.at(),
            0,
            pose.tilt_x_256(),
            pose.tilt_y_256(),
            pose.rotation_256(),
            0,
        )
        .expect("existing pose fields are in range"),
    )
}

/// Converts a protocol [`TabletPose`] + active barrel button mask into [`QuartzTabletPoint`].
pub fn pose_to_quartz_point(
    pose: &TabletPose,
    held_buttons: u8,
    geom: DisplayGeometry,
) -> QuartzTabletPoint {
    let at = pose.at();
    let location = geom.fixed_to_cg_point(at.x(), at.y());
    let tip_down = pose.is_contact();
    let buttons = i64::from(combine_button_mask(tip_down, held_buttons));
    let pressure = if tip_down {
        normalize_pressure(pose.pressure())
    } else {
        0.0
    };
    QuartzTabletPoint {
        location,
        abs_x: i64::from(at.x()),
        abs_y: i64::from(at.y()),
        abs_z: i64::from(pose.distance()),
        buttons,
        pressure,
        tilt_x: normalize_tilt(pose.tilt_x_256()),
        tilt_y: normalize_tilt(pose.tilt_y_256()),
        rotation: normalize_rotation(pose.rotation_256()),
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
                self.plan_proximity_in(*tool, *pose, geom)
            }
            TabletFrame::Update(update) => match update {
                TabletUpdate::Poses(tp) => self.plan_poses(tp.poses(), tp.buttons(), geom),
                TabletUpdate::Buttons(tb) => self.plan_buttons(tb.buttons(), geom),
            },
            TabletFrame::ProximityOut => self.plan_proximity_out(geom),
            TabletFrame::Gesture(gesture) => self.plan_gesture(*gesture, geom),
        }
    }

    fn ensure_in_proximity(
        &mut self,
        initial: TabletPose,
        geom: DisplayGeometry,
        out: &mut Vec<PlannedTabletEvent>,
    ) {
        if matches!(self.state, TabletState::OutOfProximity) {
            let at = initial.at();
            let loc = geom.fixed_to_cg_point(at.x(), at.y());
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
                last_pose: as_hover_pose(&initial),
            };
        }
    }

    /// Pure state transition for `ProximityIn` (initial pose may be `Hover` or `Contact`).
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
        let point = pose_to_quartz_point(&pose, 0, geom);
        out.push(PlannedTabletEvent::Proximity {
            enter: true,
            tool,
            location: point.location,
        });
        let tip_down = pose.is_contact();
        if tip_down {
            let clicks = self.next_tap_count(point.location);
            out.push(PlannedTabletEvent::MousePoint {
                event_type: kCGEventLeftMouseDown,
                mouse_button: kCGMouseButtonLeft,
                click_state: clicks,
                point,
            });
        } else {
            out.push(PlannedTabletEvent::MousePoint {
                event_type: kCGEventMouseMoved,
                mouse_button: kCGMouseButtonLeft,
                click_state: 0,
                point,
            });
        }
        self.state = TabletState::InProximity {
            tool,
            tip_down,
            held_buttons: 0,
            hover_right_down: false,
            hover_middle_down: false,
            last_pose: pose,
        };
        out
    }

    /// Pure state transition for `TabletUpdate::Poses` (drives tip down/up cleanly across
    /// every `Hover` <-> `Contact` transition and applies barrel buttons on the final pose).
    pub fn plan_poses(
        &mut self,
        poses: &[TabletPose],
        buttons: &[TabletButtonChange],
        geom: DisplayGeometry,
    ) -> Vec<PlannedTabletEvent> {
        let mut out = Vec::with_capacity(poses.len() * 2 + 4);
        let initial = poses.first().copied().unwrap_or_else(zero_hover_pose);
        self.ensure_in_proximity(initial, geom, &mut out);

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

        let last_idx = poses.len().saturating_sub(1);
        for (idx, &pose) in poses.iter().enumerate() {
            if idx == last_idx && !buttons.is_empty() {
                apply_barrel_buttons(
                    buttons,
                    tip_down,
                    &pose,
                    geom,
                    &mut held_buttons,
                    &mut hover_right_down,
                    &mut hover_middle_down,
                    &mut out,
                );
            }

            let want_down = pose.is_contact();
            let point = pose_to_quartz_point(&pose, held_buttons, geom);
            match (tip_down, want_down) {
                (false, true) => {
                    tip_down = true;
                    let clicks = self.next_tap_count(point.location);
                    out.push(PlannedTabletEvent::MousePoint {
                        event_type: kCGEventLeftMouseDown,
                        mouse_button: kCGMouseButtonLeft,
                        click_state: clicks,
                        point,
                    });
                }
                (true, false) => {
                    tip_down = false;
                    out.push(PlannedTabletEvent::MousePoint {
                        event_type: kCGEventLeftMouseUp,
                        mouse_button: kCGMouseButtonLeft,
                        click_state: self.tap_count,
                        point,
                    });
                }
                (true, true) => {
                    out.push(PlannedTabletEvent::MousePoint {
                        event_type: kCGEventLeftMouseDragged,
                        mouse_button: kCGMouseButtonLeft,
                        click_state: 0,
                        point,
                    });
                }
                (false, false) => {
                    out.push(PlannedTabletEvent::MousePoint {
                        event_type: kCGEventMouseMoved,
                        mouse_button: kCGMouseButtonLeft,
                        click_state: 0,
                        point,
                    });
                    if hover_telemetry_changed(&last_pose, &pose) {
                        out.push(PlannedTabletEvent::TabletPointer { point });
                    }
                }
            }
            last_pose = pose;
        }

        self.state = TabletState::InProximity {
            tool,
            tip_down,
            held_buttons,
            hover_right_down,
            hover_middle_down,
            last_pose,
        };
        out
    }

    /// Pure state transition for `TabletUpdate::Buttons` (barrel button changes without poses).
    pub fn plan_buttons(
        &mut self,
        buttons: &[TabletButtonChange],
        geom: DisplayGeometry,
    ) -> Vec<PlannedTabletEvent> {
        let mut out = Vec::with_capacity(buttons.len() + 2);
        self.ensure_in_proximity(zero_hover_pose(), geom, &mut out);

        let TabletState::InProximity {
            tool,
            tip_down,
            mut held_buttons,
            mut hover_right_down,
            mut hover_middle_down,
            last_pose,
        } = self.state
        else {
            unreachable!("state ensured InProximity above");
        };

        let (button_changed, barrel_click_emitted) = apply_barrel_buttons(
            buttons,
            tip_down,
            &last_pose,
            geom,
            &mut held_buttons,
            &mut hover_right_down,
            &mut hover_middle_down,
            &mut out,
        );
        if button_changed && !barrel_click_emitted {
            let point = pose_to_quartz_point(&last_pose, held_buttons, geom);
            out.push(PlannedTabletEvent::TabletPointer { point });
        }

        self.state = TabletState::InProximity {
            tool,
            tip_down,
            held_buttons,
            hover_right_down,
            hover_middle_down,
            last_pose,
        };
        out
    }

    /// Pure state transition for `TabletFrame::Gesture` (valid in or out of proximity).
    pub fn plan_gesture(
        &mut self,
        gesture: TabletGesture,
        geom: DisplayGeometry,
    ) -> Vec<PlannedTabletEvent> {
        match gesture {
            TabletGesture::DoubleTap => match self.state {
                TabletState::InProximity {
                    tip_down,
                    held_buttons,
                    hover_middle_down,
                    last_pose,
                    ..
                } => {
                    if (held_buttons & TABLET_BTN_STYLUS2) != 0 {
                        return Vec::new();
                    }
                    let base_pose = if tip_down {
                        last_pose
                    } else {
                        as_hover_pose(&last_pose)
                    };
                    let pt_down =
                        pose_to_quartz_point(&base_pose, held_buttons | TABLET_BTN_STYLUS2, geom);
                    let pt_up = pose_to_quartz_point(&base_pose, held_buttons, geom);
                    if !tip_down && !hover_middle_down {
                        vec![
                            PlannedTabletEvent::MousePoint {
                                event_type: kCGEventOtherMouseDown,
                                mouse_button: kCGMouseButtonCenter,
                                click_state: 1,
                                point: pt_down,
                            },
                            PlannedTabletEvent::MousePoint {
                                event_type: kCGEventOtherMouseUp,
                                mouse_button: kCGMouseButtonCenter,
                                click_state: 1,
                                point: pt_up,
                            },
                        ]
                    } else {
                        vec![
                            PlannedTabletEvent::TabletPointer { point: pt_down },
                            PlannedTabletEvent::TabletPointer { point: pt_up },
                        ]
                    }
                }
                TabletState::OutOfProximity => {
                    let zero = zero_hover_pose();
                    let pt_down = pose_to_quartz_point(&zero, TABLET_BTN_STYLUS2, geom);
                    let pt_up = pose_to_quartz_point(&zero, 0, geom);
                    vec![
                        PlannedTabletEvent::Proximity {
                            enter: true,
                            tool: TabletTool::Pen,
                            location: pt_down.location,
                        },
                        PlannedTabletEvent::TabletPointer { point: pt_down },
                        PlannedTabletEvent::TabletPointer { point: pt_up },
                        PlannedTabletEvent::Proximity {
                            enter: false,
                            tool: TabletTool::Pen,
                            location: pt_up.location,
                        },
                    ]
                }
            },
        }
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
        let release_pose = as_hover_pose(&last_pose);
        let point = pose_to_quartz_point(&release_pose, 0, geom);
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

#[allow(clippy::too_many_arguments)]
fn apply_barrel_buttons(
    buttons: &[TabletButtonChange],
    tip_down: bool,
    pose: &TabletPose,
    geom: DisplayGeometry,
    held_buttons: &mut u8,
    hover_right_down: &mut bool,
    hover_middle_down: &mut bool,
    out: &mut Vec<PlannedTabletEvent>,
) -> (bool, bool) {
    let mut button_changed = false;
    let mut barrel_click_emitted = false;
    let click_pose = if tip_down { *pose } else { as_hover_pose(pose) };
    for ch in buttons {
        let bit = tablet_button_bit(ch.button);
        let want = match ch.state {
            ButtonState::Pressed => true,
            ButtonState::Released => false,
        };
        let was = (*held_buttons & bit) != 0;
        if want == was {
            continue;
        }
        button_changed = true;
        if want {
            *held_buttons |= bit;
        } else {
            *held_buttons &= !bit;
        }
        let point = pose_to_quartz_point(&click_pose, *held_buttons, geom);
        match ch.button {
            TabletButton::Stylus => {
                if want && !tip_down && !*hover_right_down {
                    *hover_right_down = true;
                    barrel_click_emitted = true;
                    out.push(PlannedTabletEvent::MousePoint {
                        event_type: kCGEventRightMouseDown,
                        mouse_button: kCGMouseButtonRight,
                        click_state: 1,
                        point,
                    });
                } else if !want && *hover_right_down {
                    *hover_right_down = false;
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
                if want && !tip_down && !*hover_middle_down {
                    *hover_middle_down = true;
                    barrel_click_emitted = true;
                    out.push(PlannedTabletEvent::MousePoint {
                        event_type: kCGEventOtherMouseDown,
                        mouse_button: kCGMouseButtonCenter,
                        click_state: 1,
                        point,
                    });
                } else if !want && *hover_middle_down {
                    *hover_middle_down = false;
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
    (button_changed, barrel_click_emitted)
}

#[inline]
fn hover_telemetry_changed(prev: &TabletPose, curr: &TabletPose) -> bool {
    prev.tilt_x_256() != curr.tilt_x_256()
        || prev.tilt_y_256() != curr.tilt_y_256()
        || prev.rotation_256() != curr.rotation_256()
        || prev.distance() != curr.distance()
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
