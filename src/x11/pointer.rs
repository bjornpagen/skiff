//! X11 pointer coordinates, button mapping, and multi-tier scroll injection
//! (XI2 smooth scroll, `/dev/uinput` hi-res scroll, or discrete wheel buttons 4–7).

#[cfg(target_os = "linux")]
use super::connection::sent;
use crate::protocol::{Button, ContinuousScroll, DiscreteScroll, Point, Scroll, ScrollPhase};
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;

/// Desktop pixels per logical wheel notch for converting continuous pixel scroll into
/// v120 scroll units (120 units per notch).
pub const PX_PER_NOTCH: i64 = 180;

/// Exact denominator for `(delta_1_256_px * 120) / (256 * PX_PER_NOTCH)`.
const CONTINUOUS_DENOM: i64 = 256 * PX_PER_NOTCH;

/// Maximum XI1 device ID representable in the 7-bit `deviceid` field of XTest `FakeInput`
/// (bit 7 is reserved for `MORE_EVENTS`).
#[cfg(target_os = "linux")]
pub const MAX_XI1_DEVICE_ID: u16 = 0x7f;

/// Converts a 1/256th picture-pixel [`Point`] to clamped X11 `i16` screen coordinates.
pub fn point_to_x11(pt: Point, screen_w: u32, screen_h: u32) -> (i16, i16) {
    let max_x = screen_w.saturating_sub(1).min(i16::MAX as u32);
    let max_y = screen_h.saturating_sub(1).min(i16::MAX as u32);
    let x = (pt.x() >> 8).min(max_x) as i16;
    let y = (pt.y() >> 8).min(max_y) as i16;
    (x, y)
}

/// Maps USB HID [`Button`] to X11 pointer button number (`Primary=1, Tertiary=2, Secondary=3,
/// Back=8, Forward=9`).
pub const fn x11_button(button: Button) -> u8 {
    match button {
        Button::Primary => 1,
        Button::Tertiary => 2,
        Button::Secondary => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}

/// Overflow-free `i64` fractional remainder accumulator converting continuous 1/256 px
/// scroll deltas into v120 scroll increments, passing discrete v120 deltas straight
/// through with zero conversion loss.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollAccumulator {
    rem_x: i64,
    rem_y: i64,
}

impl ScrollAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.rem_x = 0;
        self.rem_y = 0;
    }

    #[cfg(test)]
    pub fn remainders(&self) -> (i64, i64) {
        (self.rem_x, self.rem_y)
    }

    /// Consumes a [`Scroll`] event and returns `(horizontal_v120, vertical_v120)` if non-zero.
    pub fn step(&mut self, scroll: Scroll) -> Option<(i32, i32)> {
        match scroll {
            Scroll::Discrete(d) => self.step_discrete(d),
            Scroll::Continuous(c) => self.step_continuous(c),
        }
    }

    fn step_discrete(&mut self, d: DiscreteScroll) -> Option<(i32, i32)> {
        let (dx, dy) = (d.dx_120(), d.dy_120());
        (dx != 0 || dy != 0).then_some((dx, dy))
    }

    fn step_continuous(&mut self, c: ContinuousScroll) -> Option<(i32, i32)> {
        let num_x = self.rem_x + i64::from(c.dx()) * 120;
        let num_y = self.rem_y + i64::from(c.dy()) * 120;
        let vx = num_x / CONTINUOUS_DENOM;
        let vy = num_y / CONTINUOUS_DENOM;
        self.rem_x = num_x % CONTINUOUS_DENOM;
        self.rem_y = num_y % CONTINUOUS_DENOM;

        if matches!(c.phase(), Some(ScrollPhase::Ended | ScrollPhase::Cancelled)) {
            self.reset();
        }
        (vx != 0 || vy != 0).then_some((vx as i32, vy as i32))
    }
}

/// Fallback accumulator converting v120 deltas into X11 core wheel button clicks
/// (`4` = up, `5` = down, `6` = left, `7` = right) with fractional detent remainder tracking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiscreteWheelAccumulator {
    rem_x: i32,
    rem_y: i32,
}

impl DiscreteWheelAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.rem_x = 0;
        self.rem_y = 0;
    }

    /// Accumulates `(hx_v120, vy_v120)` and returns the X11 button clicks `(button_num, count)`
    /// to synthesize via XTEST (`4`=up, `5`=down, `6`=left, `7`=right).
    pub fn step(&mut self, hx_v120: i32, vy_v120: i32) -> Vec<(u8, u32)> {
        let mut clicks = Vec::with_capacity(2);
        let total_y = self.rem_y.saturating_add(vy_v120);
        let steps_y = total_y / 120;
        self.rem_y = total_y % 120;
        if steps_y > 0 {
            clicks.push((5, steps_y.unsigned_abs()));
        } else if steps_y < 0 {
            clicks.push((4, steps_y.unsigned_abs()));
        }

        let total_x = self.rem_x.saturating_add(hx_v120);
        let steps_x = total_x / 120;
        self.rem_x = total_x % 120;
        if steps_x > 0 {
            clicks.push((7, steps_x.unsigned_abs()));
        } else if steps_x < 0 {
            clicks.push((6, steps_x.unsigned_abs()));
        }
        clicks
    }
}

/// Builds a native-endian 68-byte XTEST `FakeInput` packet containing an XI1
/// `DeviceMotionNotify` + `DeviceValuator` pair for smooth scroll valuators.
pub fn build_xi2_scroll_request(
    xtest_opcode: u8,
    xi_first_event: u8,
    device: u8,
    vaxis: u8,
    haxis: u8,
    vertical: i32,
    horizontal: i32,
) -> [u8; 68] {
    let n = (usize::from(vaxis.max(haxis)) + 1).min(6);
    let mut vals = [0i32; 6];
    if usize::from(vaxis) < 6 {
        vals[usize::from(vaxis)] = vertical;
    }
    if usize::from(haxis) < 6 {
        vals[usize::from(haxis)] = horizontal;
    }

    let mut req = [0u8; 68];
    let len_words = 17u16.to_ne_bytes();
    // XTEST FakeInput minor opcode = 2, total request length = 17 * 4 = 68 bytes.
    req[0] = xtest_opcode;
    req[1] = 2;
    req[2] = len_words[0];
    req[3] = len_words[1];

    // Event 0: XI1 DeviceMotionNotify (relative = 1, 7-bit deviceid at byte 31).
    req[4] = xi_first_event.wrapping_add(5);
    req[5] = 1;
    req[4 + 31] = device & 0x7f;

    // Event 1: XI1 DeviceValuator.
    let dv = &mut req[36..68];
    dv[0] = xi_first_event;
    dv[1] = device & 0x7f;
    dv[6] = n as u8;
    dv[7] = 0;
    for (i, v) in vals.iter().take(n).enumerate() {
        dv[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_ne_bytes());
    }
    req
}

/// Optional XI2 relative scroll valuator injector on XTEST pointer (used automatically when
/// the X server's XTEST pointer advertises vertical and horizontal scroll valuators).
#[cfg(target_os = "linux")]
pub(crate) struct SmoothScroll {
    pub device: u8,
    pub vaxis: u8,
    pub haxis: u8,
    xtest_opcode: u8,
    xi_first_event: u8,
}

#[cfg(target_os = "linux")]
impl SmoothScroll {
    pub(crate) fn detect(conn: &RustConnection) -> Result<Self, String> {
        use x11rb::connection::RequestConnection;
        use x11rb::protocol::xinput::{self, ConnectionExt as _, DeviceClassData, ScrollType};

        let e = |e: &dyn std::fmt::Display| format!("XI2 smooth scrolling: {e}");
        let extension = |name| conn.extension_information(name).map_err(|x| e(&x));
        let (Some(xtest), Some(xi)) = (
            extension(x11rb::protocol::xtest::X11_EXTENSION_NAME)?,
            extension(xinput::X11_EXTENSION_NAME)?,
        ) else {
            return Err("XI2 smooth scrolling: XTEST or XInput extension missing".into());
        };
        conn.xinput_xi_query_version(2, 2)
            .map_err(|x| e(&x))?
            .reply()
            .map_err(|x| e(&x))?;
        let reply = conn
            .xinput_xi_query_device(xinput::Device::ALL)
            .map_err(|x| e(&x))?
            .reply()
            .map_err(|x| e(&x))?;
        for dev in reply.infos {
            if dev.deviceid > MAX_XI1_DEVICE_ID {
                continue;
            }
            if !String::from_utf8_lossy(&dev.name).contains("XTEST pointer") {
                continue;
            }
            let (mut v, mut h) = (None, None);
            for class in &dev.classes {
                if let DeviceClassData::Scroll(sc) = &class.data {
                    let axis = u8::try_from(sc.number).ok().filter(|&a| a < 6);
                    if sc.scroll_type == ScrollType::VERTICAL {
                        v = axis;
                    } else if sc.scroll_type == ScrollType::HORIZONTAL {
                        h = axis;
                    }
                }
            }
            if let (Some(vaxis), Some(haxis)) = (v, h) {
                return Ok(Self {
                    device: dev.deviceid as u8,
                    vaxis,
                    haxis,
                    xtest_opcode: xtest.major_opcode,
                    xi_first_event: xi.first_event,
                });
            }
        }
        Err("XI2 smooth scrolling: XTEST pointer has no XI2 scroll axes".into())
    }

    pub(crate) fn send(&self, conn: &RustConnection, vertical: i32, horizontal: i32) {
        use x11rb::connection::RequestConnection;
        let req = build_xi2_scroll_request(
            self.xtest_opcode,
            self.xi_first_event,
            self.device,
            self.vaxis,
            self.haxis,
            vertical,
            horizontal,
        );
        sent(conn.send_request_without_reply(&[std::io::IoSlice::new(&req)], vec![]));
    }
}
