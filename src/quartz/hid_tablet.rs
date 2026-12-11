//! Native macOS virtual USB HID Digitizer Pen via `IOHIDUserDevice` (Path M-B).
//!
//! When the process holds the `com.apple.developer.hid.virtual.device` entitlement (or
//! local dev signing with that entitlement), macOS creates a real kernel HID digitizer
//! device fed by raw USB HID Pen reports. Because events enter `IOHIDEventService`
//! directly in the kernel, WindowServer and every creative app (Photoshop, Blender,
//! Krita, Affinity, Clip Studio Paint) receive 100% native pressure, tilt, twist/barrel
//! roll, eraser invert, and barrel switches with zero `CGEvent` stripping.
//!
//! When unentitled, [`HidTablet::try_open`] returns `None` cleanly and [`super::tablet`]
//! falls back transparently to zero-entitlement [`super::tablet::CgEventTablet`].

use super::ffi::{
    self, cf_data, cf_number_i32, cf_str, dispatch_queue_create, dispatch_release,
    kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks, mach_absolute_time,
    CFDictionaryCreate, CFDictionaryRef, CFRelease, CFTypeRef, DispatchQueueRef, IOReturn,
};
use super::DisplayGeometry;
pub use crate::backend::scale_fixed_to_u16 as scale_fixed_to_hid_u16;
use crate::protocol::{
    ButtonState, TabletButton, TabletButtonChange, TabletFrame, TabletGesture, TabletPose,
    TabletProximityIn, TabletTool, TabletUpdate,
};
use std::ffi::c_void;

/// USB HID Report ID for the Skiff virtual stylus input report.
pub const HID_REPORT_ID: u8 = 0x01;

/// Exact byte length of one encoded stylus HID input report (1-byte Report ID + 13-byte payload).
pub const HID_REPORT_LEN: usize = 14;

/// Flag bits in byte 1 of the stylus HID input report.
pub const HID_FLAG_TIP_SWITCH: u8 = 1 << 0;
pub const HID_FLAG_BARREL_SWITCH: u8 = 1 << 1;
pub const HID_FLAG_SECONDARY_BARREL_SWITCH: u8 = 1 << 2;
pub const HID_FLAG_ERASER: u8 = 1 << 3;
pub const HID_FLAG_INVERT: u8 = 1 << 4;
pub const HID_FLAG_IN_RANGE: u8 = 1 << 5;

const K_IO_RETURN_SUCCESS: IOReturn = 0;

/// Spec-compliant USB HID 1.11 / HUT 1.4 Digitizer Pen Report Descriptor.
///
/// Uses 4-byte signed Logical/Physical Maximum items (`0x27` / `0x47`) for unsigned
/// 16-bit upper bounds (`65535` and `35999`) so macOS `IOHIDFamily` never misinterprets
/// bit 15 as a negative two's-complement bound.
///
/// Report layout (Report ID `0x01`, total 14 bytes):
/// - Byte 0: Report ID (`0x01`)
/// - Byte 1: `[TipSwitch, BarrelSwitch, SecondaryBarrelSwitch, Eraser, Invert, InRange, pad(2)]`
/// - Bytes 2..4: `X` (`u16` LE, `0..=65535`, Generic Desktop `0x30`)
/// - Bytes 4..6: `Y` (`u16` LE, `0..=65535`, Generic Desktop `0x31`)
/// - Bytes 6..8: `Tip Pressure` (`u16` LE, `0..=65535`, Digitizers `0x30`)
/// - Bytes 8..10: `X Tilt` (`i16` LE, `-9000..=9000` in `0.01°`, Digitizers `0x3D`)
/// - Bytes 10..12: `Y Tilt` (`i16` LE, `-9000..=9000` in `0.01°`, Digitizers `0x3E`)
/// - Bytes 12..14: `Twist` (`u16` LE, `0..=35999` in `0.01°`, Digitizers `0x41`)
const HID_PEN_REPORT_DESCRIPTOR: &[u8] = &[
    0x05,
    0x0D, // Usage Page (Digitizers)
    0x09,
    0x02, // Usage (Pen)
    0xA1,
    0x01, // Collection (Application)
    0x85,
    HID_REPORT_ID, // Report ID (1)
    0x09,
    0x20, //   Usage (Stylus)
    0xA1,
    0x00, //   Collection (Physical)
    // --- Byte 1: 6 switch bits + 2 padding bits ---
    0x09,
    0x42, //     Usage (Tip Switch)
    0x09,
    0x44, //     Usage (Barrel Switch)
    0x09,
    0x5A, //     Usage (Secondary Barrel Switch)
    0x09,
    0x45, //     Usage (Eraser)
    0x09,
    0x3C, //     Usage (Invert)
    0x09,
    0x32, //     Usage (In Range)
    0x15,
    0x00, //     Logical Minimum (0)
    0x25,
    0x01, //     Logical Maximum (1)
    0x75,
    0x01, //     Report Size (1)
    0x95,
    0x06, //     Report Count (6)
    0x81,
    0x02, //     Input (Data, Var, Abs)
    0x95,
    0x02, //     Report Count (2)
    0x81,
    0x03, //     Input (Const, Var, Abs) - padding
    // --- Bytes 2..5: X & Y (0..=65535) ---
    0x05,
    0x01, //     Usage Page (Generic Desktop)
    0x09,
    0x30, //     Usage (X)
    0x09,
    0x31, //     Usage (Y)
    0x15,
    0x00, //     Logical Minimum (0)
    0x27,
    0xFF,
    0xFF,
    0x00,
    0x00, // Logical Maximum (65535)
    0x35,
    0x00, //     Physical Minimum (0)
    0x47,
    0xFF,
    0xFF,
    0x00,
    0x00, // Physical Maximum (65535)
    0x55,
    0x00, //     Unit Exponent (0)
    0x65,
    0x00, //     Unit (None)
    0x75,
    0x10, //     Report Size (16)
    0x95,
    0x02, //     Report Count (2)
    0x81,
    0x02, //     Input (Data, Var, Abs)
    // --- Bytes 6..7: Tip Pressure (0..=65535) ---
    0x05,
    0x0D, //     Usage Page (Digitizers)
    0x09,
    0x30, //     Usage (Tip Pressure)
    0x15,
    0x00, //     Logical Minimum (0)
    0x27,
    0xFF,
    0xFF,
    0x00,
    0x00, // Logical Maximum (65535)
    0x35,
    0x00, //     Physical Minimum (0)
    0x47,
    0xFF,
    0xFF,
    0x00,
    0x00, // Physical Maximum (65535)
    0x75,
    0x10, //     Report Size (16)
    0x95,
    0x01, //     Report Count (1)
    0x81,
    0x02, //     Input (Data, Var, Abs)
    // --- Bytes 8..11: X Tilt & Y Tilt (-9000..=9000 in 0.01 deg) ---
    0x09,
    0x3D, //     Usage (X Tilt)
    0x09,
    0x3E, //     Usage (Y Tilt)
    0x16,
    0xD8,
    0xDC, // Logical Minimum (-9000)
    0x26,
    0x28,
    0x23, // Logical Maximum (9000)
    0x36,
    0xD8,
    0xDC, // Physical Minimum (-9000)
    0x46,
    0x28,
    0x23, // Physical Maximum (9000)
    0x55,
    0x0E, //     Unit Exponent (-2 => 0.01)
    0x65,
    0x14, //     Unit (English Rotation: Degrees)
    0x75,
    0x10, //     Report Size (16)
    0x95,
    0x02, //     Report Count (2)
    0x81,
    0x02, //     Input (Data, Var, Abs)
    // --- Bytes 12..13: Twist / Barrel Roll (0..=35999 in 0.01 deg) ---
    0x09,
    0x41, //     Usage (Twist)
    0x15,
    0x00, //     Logical Minimum (0)
    0x27,
    0x9F,
    0x8C,
    0x00,
    0x00, // Logical Maximum (35999)
    0x35,
    0x00, //     Physical Minimum (0)
    0x47,
    0x9F,
    0x8C,
    0x00,
    0x00, // Physical Maximum (35999)
    0x55,
    0x0E, //     Unit Exponent (-2 => 0.01)
    0x65,
    0x14, //     Unit (English Rotation: Degrees)
    0x75,
    0x10, //     Report Size (16)
    0x95,
    0x01, //     Report Count (1)
    0x81,
    0x02, //     Input (Data, Var, Abs)
    0xC0, //   End Collection (Physical)
    0xC0, // End Collection (Application)
];

/// Returns the static USB HID Digitizer Pen Report Descriptor bytes.
pub fn hid_report_descriptor() -> &'static [u8] {
    HID_PEN_REPORT_DESCRIPTOR
}

/// Complete instantaneous stylus state encoded into a 14-byte HID Pen Input Report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HidPenState {
    pub in_range: bool,
    pub tool: Option<TabletTool>,
    pub tip_down: bool,
    pub barrel_primary: bool,
    pub barrel_secondary: bool,
    /// Position X in 1/256th picture pixels.
    pub x_fixed: u32,
    /// Position Y in 1/256th picture pixels.
    pub y_fixed: u32,
    /// Active streamed picture width in pixels.
    pub display_width: u32,
    /// Active streamed picture height in pixels.
    pub display_height: u32,
    /// Tip pressure (`0..=65535`).
    pub pressure: u16,
    /// X tilt in 1/256th degrees (`-23040..=23040`).
    pub tilt_x_256: i16,
    /// Y tilt in 1/256th degrees (`-23040..=23040`).
    pub tilt_y_256: i16,
    /// Barrel rotation in 1/256th degrees (`0..=92159`).
    pub rotation_256: u32,
}

/// Converts 1/256th-degree tilt (`-23040..=23040`) to 0.01-degree HID tilt (`-9000..=9000`).
pub fn tilt_256_to_centideg(tilt_256: i16) -> i16 {
    let round = if tilt_256 >= 0 { 128 } else { -128 };
    ((i64::from(tilt_256) * 100 + round) / 256).clamp(-9000, 9000) as i16
}

/// Converts 1/256th-degree clockwise rotation (`0..=92159`) to 0.01-degree HID twist (`0..=35999`).
pub fn rotation_256_to_centideg(rotation_256: u32) -> u16 {
    ((u64::from(rotation_256) * 100 + 128) / 256).min(35_999) as u16
}

/// Encodes [`HidPenState`] into the exact 14-byte USB HID Pen Input Report matching
/// [`hid_report_descriptor`].
pub fn encode_hid_report(state: &HidPenState) -> [u8; HID_REPORT_LEN] {
    let mut flags = 0u8;
    if state.in_range {
        flags |= HID_FLAG_IN_RANGE;
        let is_eraser = matches!(state.tool, Some(TabletTool::Eraser));
        if is_eraser {
            flags |= HID_FLAG_INVERT;
            if state.tip_down {
                flags |= HID_FLAG_ERASER;
            }
        } else if state.tip_down {
            flags |= HID_FLAG_TIP_SWITCH;
        }
        if state.barrel_primary {
            flags |= HID_FLAG_BARREL_SWITCH;
        }
        if state.barrel_secondary {
            flags |= HID_FLAG_SECONDARY_BARREL_SWITCH;
        }
    }

    let x = scale_fixed_to_hid_u16(state.x_fixed, state.display_width);
    let y = scale_fixed_to_hid_u16(state.y_fixed, state.display_height);
    let pressure = if state.in_range && state.tip_down {
        state.pressure
    } else {
        0
    };
    let tilt_x = if state.in_range {
        tilt_256_to_centideg(state.tilt_x_256)
    } else {
        0
    };
    let tilt_y = if state.in_range {
        tilt_256_to_centideg(state.tilt_y_256)
    } else {
        0
    };
    let twist = if state.in_range {
        rotation_256_to_centideg(state.rotation_256)
    } else {
        0
    };

    let mut report = [0u8; HID_REPORT_LEN];
    report[0] = HID_REPORT_ID;
    report[1] = flags;
    report[2..4].copy_from_slice(&x.to_le_bytes());
    report[4..6].copy_from_slice(&y.to_le_bytes());
    report[6..8].copy_from_slice(&pressure.to_le_bytes());
    report[8..10].copy_from_slice(&tilt_x.to_le_bytes());
    report[10..12].copy_from_slice(&tilt_y.to_le_bytes());
    report[12..14].copy_from_slice(&twist.to_le_bytes());
    report
}

// ---------------------------------------------------------------------------
// Dynamic `IOHIDUserDevice` FFI resolution from `IOKit.framework`

type IOHIDUserDeviceRef = *mut c_void;

type FnCreateWithProperties = unsafe extern "C" fn(
    allocator: CFTypeRef,
    properties: CFDictionaryRef,
    options: u32,
) -> IOHIDUserDeviceRef;

type FnHandleReportWithTimeStamp = unsafe extern "C" fn(
    device: IOHIDUserDeviceRef,
    timestamp: u64,
    report: *const u8,
    report_length: isize,
) -> IOReturn;

type FnHandleReport = unsafe extern "C" fn(
    device: IOHIDUserDeviceRef,
    report: *const u8,
    report_length: isize,
) -> IOReturn;

type FnSetDispatchQueue = unsafe extern "C" fn(device: IOHIDUserDeviceRef, queue: DispatchQueueRef);

type FnActivate = unsafe extern "C" fn(device: IOHIDUserDeviceRef);
type FnCancel = unsafe extern "C" fn(device: IOHIDUserDeviceRef);

struct HidUserDeviceApi {
    _dl_handle: *mut c_void,
    create_with_properties: FnCreateWithProperties,
    handle_report_ts: Option<FnHandleReportWithTimeStamp>,
    handle_report: Option<FnHandleReport>,
    set_dispatch_queue: Option<FnSetDispatchQueue>,
    activate: Option<FnActivate>,
    cancel: Option<FnCancel>,
}

impl HidUserDeviceApi {
    fn load() -> Option<Self> {
        // SAFETY: dynamically opens system `IOKit.framework` and resolves documented HID symbols.
        unsafe {
            let handle = libc::dlopen(
                c"/System/Library/Frameworks/IOKit.framework/IOKit".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if handle.is_null() {
                return None;
            }
            let sym = |name: &std::ffi::CStr| -> *mut c_void { libc::dlsym(handle, name.as_ptr()) };

            let create_ptr = sym(c"IOHIDUserDeviceCreateWithProperties");
            let ts_ptr = sym(c"IOHIDUserDeviceHandleReportWithTimeStamp");
            let rep_ptr = sym(c"IOHIDUserDeviceHandleReport");
            if create_ptr.is_null() || (ts_ptr.is_null() && rep_ptr.is_null()) {
                libc::dlclose(handle);
                return None;
            }

            let set_q_ptr = sym(c"IOHIDUserDeviceSetDispatchQueue");
            let act_ptr = sym(c"IOHIDUserDeviceActivate");
            let can_ptr = sym(c"IOHIDUserDeviceCancel");

            Some(Self {
                _dl_handle: handle,
                create_with_properties: std::mem::transmute::<*mut c_void, FnCreateWithProperties>(
                    create_ptr,
                ),
                handle_report_ts: (!ts_ptr.is_null()).then(|| {
                    std::mem::transmute::<*mut c_void, FnHandleReportWithTimeStamp>(ts_ptr)
                }),
                handle_report: (!rep_ptr.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, FnHandleReport>(rep_ptr)),
                set_dispatch_queue: (!set_q_ptr.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, FnSetDispatchQueue>(set_q_ptr)),
                activate: (!act_ptr.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, FnActivate>(act_ptr)),
                cancel: (!can_ptr.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, FnCancel>(can_ptr)),
            })
        }
    }
}

impl Drop for HidUserDeviceApi {
    fn drop(&mut self) {
        if !self._dl_handle.is_null() {
            // SAFETY: balances `dlopen` in `load()`.
            unsafe { libc::dlclose(self._dl_handle) };
        }
    }
}

/// Active kernel virtual HID Pen Digitizer backed by `IOHIDUserDevice`.
pub struct HidTablet {
    api: HidUserDeviceApi,
    device: IOHIDUserDeviceRef,
    queue: DispatchQueueRef,
    state: HidPenState,
}

// SAFETY: `HidTablet` is owned exclusively by the single input thread.
unsafe impl Send for HidTablet {}

impl HidTablet {
    /// Attempts to create and activate a virtual `IOHIDUserDevice` Pen digitizer.
    ///
    /// Returns `None` cleanly if `com.apple.developer.hid.virtual.device` is not granted
    /// or `IOHIDUserDevice` creation fails.
    pub fn try_open() -> Option<Self> {
        let api = HidUserDeviceApi::load()?;
        let _pool = ffi::AutoreleasePool::new();

        let k_desc = cf_str("ReportDescriptor")?;
        let k_vid = cf_str("VendorID")?;
        let k_pid = cf_str("ProductID")?;
        let k_product = cf_str("Product")?;
        let k_mfr = cf_str("Manufacturer")?;
        let k_transport = cf_str("Transport")?;
        let k_usage_page = cf_str("PrimaryUsagePage")?;
        let k_usage = cf_str("PrimaryUsage")?;
        let k_max_in = cf_str("MaxInputReportSize")?;

        let v_desc = cf_data(hid_report_descriptor())?;
        let v_vid = cf_number_i32(0x056A)?;
        let v_pid = cf_number_i32(0x0357)?;
        let v_product = cf_str("Skiff Apple Pencil Pro")?;
        let v_mfr = cf_str("Skiff")?;
        let v_transport = cf_str("Virtual")?;
        let v_usage_page = cf_number_i32(0x0D)?;
        let v_usage = cf_number_i32(0x02)?;
        let v_max_in = cf_number_i32(HID_REPORT_LEN as i32)?;

        let keys = [
            k_desc.as_ptr(),
            k_vid.as_ptr(),
            k_pid.as_ptr(),
            k_product.as_ptr(),
            k_mfr.as_ptr(),
            k_transport.as_ptr(),
            k_usage_page.as_ptr(),
            k_usage.as_ptr(),
            k_max_in.as_ptr(),
        ];
        let vals = [
            v_desc.as_ptr(),
            v_vid.as_ptr(),
            v_pid.as_ptr(),
            v_product.as_ptr(),
            v_mfr.as_ptr(),
            v_transport.as_ptr(),
            v_usage_page.as_ptr(),
            v_usage.as_ptr(),
            v_max_in.as_ptr(),
        ];

        // SAFETY: `keys` and `vals` have identical length (9) and valid CFTypeRef entries.
        let props = unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                keys.len() as isize,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
        };
        if props.is_null() {
            return None;
        }

        // SAFETY: calls dynamically resolved `IOHIDUserDeviceCreateWithProperties`.
        let device = unsafe { (api.create_with_properties)(std::ptr::null(), props, 0) };
        // SAFETY: `props` is owned with +1 retain count.
        unsafe { CFRelease(props) };

        if device.is_null() {
            return None;
        }

        // SAFETY: creates a dedicated serial queue and activates the user HID device.
        let queue =
            unsafe { dispatch_queue_create(c"skiff.hid.tablet".as_ptr(), std::ptr::null()) };
        if !queue.is_null() {
            if let (Some(set_q), Some(activate)) = (api.set_dispatch_queue, api.activate) {
                unsafe {
                    set_q(device, queue);
                    activate(device);
                }
            }
        }

        Some(Self {
            api,
            device,
            queue,
            state: HidPenState::default(),
        })
    }

    fn send_current(&self) {
        let report = encode_hid_report(&self.state);
        // SAFETY: `self.device` is live and `report` is valid for `HID_REPORT_LEN` bytes.
        let ret = unsafe {
            if let Some(f) = self.api.handle_report_ts {
                f(
                    self.device,
                    mach_absolute_time(),
                    report.as_ptr(),
                    report.len() as isize,
                )
            } else if let Some(f) = self.api.handle_report {
                f(self.device, report.as_ptr(), report.len() as isize)
            } else {
                -1
            }
        };
        if ret != K_IO_RETURN_SUCCESS {
            log::debug!("IOHIDUserDevice handle report returned {ret:#x}");
        }
    }

    fn apply_pose(&mut self, pose: &TabletPose, geom: DisplayGeometry) {
        let at = pose.at();
        self.state.x_fixed = at.x();
        self.state.y_fixed = at.y();
        self.state.display_width = geom.width.max(1);
        self.state.display_height = geom.height.max(1);
        self.state.tip_down = pose.is_contact();
        self.state.pressure = pose.pressure();
        self.state.tilt_x_256 = pose.tilt_x_256();
        self.state.tilt_y_256 = pose.tilt_y_256();
        self.state.rotation_256 = pose.rotation_256();
    }

    fn apply_buttons(&mut self, buttons: &[TabletButtonChange]) {
        for ch in buttons {
            let pressed = match ch.state {
                ButtonState::Released => false,
                ButtonState::Pressed => true,
            };
            match ch.button {
                TabletButton::Stylus => self.state.barrel_primary = pressed,
                TabletButton::Stylus2 => self.state.barrel_secondary = pressed,
                TabletButton::Stylus3 => {}
            }
        }
    }

    /// Injects one validated [`TabletFrame`] as one or more native USB HID Pen reports.
    pub fn inject(&mut self, frame: &TabletFrame, geom: DisplayGeometry) {
        match frame {
            TabletFrame::ProximityIn(TabletProximityIn { tool, pose }) => {
                if self.state.in_range {
                    self.release_all(geom);
                }
                self.state.in_range = true;
                self.state.tool = Some(*tool);
                self.state.barrel_primary = false;
                self.state.barrel_secondary = false;
                self.apply_pose(pose, geom);
                self.send_current();
            }
            TabletFrame::Update(update) => {
                if !self.state.in_range {
                    self.state.in_range = true;
                    self.state.tool = Some(TabletTool::Pen);
                    self.state.tip_down = false;
                    self.state.barrel_primary = false;
                    self.state.barrel_secondary = false;
                }
                match update {
                    TabletUpdate::Poses(tp) => {
                        if let Some((last, intermediates)) = tp.poses().split_last() {
                            for p in intermediates {
                                self.apply_pose(p, geom);
                                self.send_current();
                            }
                            self.apply_pose(last, geom);
                        }
                        self.apply_buttons(tp.buttons());
                        self.send_current();
                    }
                    TabletUpdate::Buttons(tb) => {
                        self.state.display_width = geom.width.max(1);
                        self.state.display_height = geom.height.max(1);
                        self.apply_buttons(tb.buttons());
                        self.send_current();
                    }
                }
            }
            TabletFrame::ProximityOut => {
                self.release_all(geom);
            }
            TabletFrame::Gesture(gesture) => match gesture {
                TabletGesture::DoubleTap => {
                    if self.state.barrel_secondary {
                        return;
                    }
                    self.state.display_width = geom.width.max(1);
                    self.state.display_height = geom.height.max(1);
                    let synthetic_prox = !self.state.in_range;
                    if synthetic_prox {
                        self.state.in_range = true;
                        self.state.tool = Some(TabletTool::Pen);
                    }
                    self.state.barrel_secondary = true;
                    self.send_current();
                    self.state.barrel_secondary = false;
                    self.send_current();
                    if synthetic_prox {
                        self.state.in_range = false;
                        self.state.tool = None;
                        self.send_current();
                    }
                }
            },
        }
    }

    /// Releases tip contact, barrel buttons, and proximity cleanly.
    pub fn release_all(&mut self, geom: DisplayGeometry) {
        if !self.state.in_range {
            return;
        }
        self.state.display_width = geom.width.max(1);
        self.state.display_height = geom.height.max(1);
        if self.state.tip_down || self.state.barrel_primary || self.state.barrel_secondary {
            self.state.tip_down = false;
            self.state.barrel_primary = false;
            self.state.barrel_secondary = false;
            self.state.pressure = 0;
            self.send_current();
        }
        self.state.in_range = false;
        self.state.tool = None;
        self.send_current();
    }
}

impl Drop for HidTablet {
    fn drop(&mut self) {
        if self.state.in_range {
            self.state.tip_down = false;
            self.state.barrel_primary = false;
            self.state.barrel_secondary = false;
            self.state.pressure = 0;
            self.state.in_range = false;
            self.send_current();
        }
        // SAFETY: cancels any active dispatch work before releasing the CF object and queue.
        unsafe {
            if let Some(cancel) = self.api.cancel {
                if !self.queue.is_null() {
                    cancel(self.device);
                }
            }
            CFRelease(self.device.cast());
            if !self.queue.is_null() {
                dispatch_release(self.queue);
            }
        }
    }
}
