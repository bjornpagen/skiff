//! X11 pointer coordinates, button mapping, and XI2 smooth/discrete scroll injection.

#[cfg(target_os = "linux")]
use super::connection::sent;
use crate::protocol::{Button, ContinuousScroll, DiscreteScroll, Point, Scroll, ScrollPhase};
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;

/// Desktop pixels per logical wheel notch for converting continuous pixel scroll into
/// XI2 v120 scroll units (120 units per notch).
pub const PX_PER_NOTCH: i64 = 180;

/// Exact denominator for `(delta_1_256_px * 120) / (256 * PX_PER_NOTCH)`.
const CONTINUOUS_DENOM: i64 = 256 * PX_PER_NOTCH;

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
/// scroll deltas into XI2 v120 scroll increments, passing discrete v120 deltas straight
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

    /// Consumes a [`Scroll`] event and returns `(horizontal_v120, vertical_v120)` to send
    /// to X11 XI2 scroll axes, if non-zero.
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

/// XI2 relative scroll valuator injector on XTEST pointer (requires patched Xvfb).
#[cfg(target_os = "linux")]
pub(crate) struct SmoothScroll {
    pub device: u16,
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

        let e = |e: &dyn std::fmt::Display| format!("smooth scrolling: {e}");
        let extension = |name| conn.extension_information(name).map_err(|x| e(&x));
        let (Some(xtest), Some(xi)) = (
            extension(x11rb::protocol::xtest::X11_EXTENSION_NAME)?,
            extension(xinput::X11_EXTENSION_NAME)?,
        ) else {
            return Err("smooth scrolling: XTEST or XInput extension missing".into());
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
            if !String::from_utf8_lossy(&dev.name).contains("XTEST pointer") {
                continue;
            }
            let (mut v, mut h) = (None, None);
            for class in &dev.classes {
                if let DeviceClassData::Scroll(sc) = &class.data {
                    if sc.scroll_type == ScrollType::VERTICAL {
                        v = Some(sc.number as u8);
                    } else if sc.scroll_type == ScrollType::HORIZONTAL {
                        h = Some(sc.number as u8);
                    }
                }
            }
            if let (Some(vaxis), Some(haxis)) = (v.filter(|&a| a < 6), h.filter(|&a| a < 6)) {
                return Ok(Self {
                    device: dev.deviceid,
                    vaxis,
                    haxis,
                    xtest_opcode: xtest.major_opcode,
                    xi_first_event: xi.first_event,
                });
            }
        }
        Err("smooth scrolling: XTEST pointer has no XI2 scroll axes".into())
    }

    pub(crate) fn send(&self, conn: &RustConnection, vertical: i32, horizontal: i32) {
        use x11rb::connection::RequestConnection;
        let n = usize::from(self.vaxis.max(self.haxis)) + 1;
        let mut vals = [0i32; 6];
        vals[usize::from(self.vaxis)] = vertical;
        vals[usize::from(self.haxis)] = horizontal;
        let mut req = Vec::with_capacity(4 + 64);
        req.extend_from_slice(&[self.xtest_opcode, 2, 17, 0]);
        let mut ev = [0u8; 32];
        ev[0] = self.xi_first_event + 5;
        ev[1] = 1;
        ev[31] = self.device as u8;
        req.extend_from_slice(&ev);
        let mut dv = [0u8; 32];
        dv[0] = self.xi_first_event;
        dv[1] = self.device as u8;
        dv[6] = n as u8;
        dv[7] = 0;
        for (i, v) in vals.iter().take(n).enumerate() {
            dv[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_ne_bytes());
        }
        req.extend_from_slice(&dv);
        sent(conn.send_request_without_reply(&[std::io::IoSlice::new(&req)], vec![]));
    }
}
