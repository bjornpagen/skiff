//! X11 RandR dynamic resolution adapting `DisplayWish` to Xvfb's framebuffer limits.
//!
//! No `MIN` floor and never refuses a `DisplayWish` for size: clamps to Xvfb's framebuffer
//! maximum, floors to `width & !7` and `height & !1` (minimum 8x2), ignores `scale_120`,
//! queries live geometry directly (`Screen.current` removed), and computes dot clock from
//! `video::FRAMERATE`.

use crate::protocol::DisplayWish;
#[cfg(target_os = "linux")]
use x11rb::connection::Connection;
#[cfg(target_os = "linux")]
use x11rb::protocol::randr::{self, ConnectionExt as _};
#[cfg(target_os = "linux")]
use x11rb::protocol::xproto::ConnectionExt as _;
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;

/// Adapts any [`DisplayWish`] to Xvfb's maximum framebuffer size `(max_w, max_h)` and
/// 4:2:0 / AV1 alignment (`width % 8 == 0`, `height % 2 == 0`), never refusing for size.
pub fn fit(wish: DisplayWish, max: (u32, u32)) -> (u32, u32) {
    let max_w = (max.0 & !7).max(8);
    let max_h = (max.1 & !1).max(2);
    let w = (wish.width().min(max_w) & !7).max(8);
    let h = (wish.height().min(max_h) & !1).max(2);
    (w, h)
}

#[cfg(target_os = "linux")]
pub struct Screen {
    conn: RustConnection,
    root: u32,
    output: randr::Output,
    crtc: randr::Crtc,
    max: (u32, u32),
    mm_per_px: (f64, f64),
}

#[cfg(target_os = "linux")]
fn err(e: impl std::fmt::Display) -> String {
    format!("RandR: {e}")
}

#[cfg(target_os = "linux")]
impl Screen {
    pub fn open(display: &str) -> Result<Self, String> {
        let (conn, n) = RustConnection::connect(Some(display)).map_err(err)?;
        let s = &conn.setup().roots[n];
        let (root, w, h) = (
            s.root,
            u32::from(s.width_in_pixels),
            u32::from(s.height_in_pixels),
        );
        let mm_per_px = (
            f64::from(s.width_in_millimeters) / f64::from(w),
            f64::from(s.height_in_millimeters) / f64::from(h),
        );
        conn.randr_query_version(1, 3)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let res = conn
            .randr_get_screen_resources(root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let (&output, &crtc) = res
            .outputs
            .first()
            .zip(res.crtcs.first())
            .ok_or("RandR: no output")?;
        let range = conn
            .randr_get_screen_size_range(root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        Ok(Self {
            conn,
            root,
            output,
            crtc,
            max: (u32::from(range.max_width), u32::from(range.max_height)),
            mm_per_px,
        })
    }

    pub fn max(&self) -> (u32, u32) {
        self.max
    }

    pub fn resize_wish(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
        let (w, h) = fit(wish, self.max);
        let geometry = self
            .conn
            .get_geometry(self.root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let current = (u32::from(geometry.width), u32::from(geometry.height));
        if (w, h) == current {
            return Ok(current);
        }
        let c = &self.conn;
        let res = c
            .randr_get_screen_resources(self.root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let mode = match res
            .modes
            .iter()
            .find(|m| (u32::from(m.width), u32::from(m.height)) == (w, h))
        {
            Some(m) => m.id,
            None => self.make_mode(w, h)?,
        };
        let on_output = c
            .randr_get_output_info(self.output, res.config_timestamp)
            .map_err(err)?
            .reply()
            .map_err(err)?
            .modes;
        if !on_output.contains(&mode) {
            c.randr_add_output_mode(self.output, mode)
                .map_err(err)?
                .check()
                .map_err(err)?;
        }
        let mm = |px: u32, per: f64| ((f64::from(px) * per).round() as u32).max(1);
        let set_size = |w: u32, h: u32| {
            c.randr_set_screen_size(
                self.root,
                w as u16,
                h as u16,
                mm(w, self.mm_per_px.0),
                mm(h, self.mm_per_px.1),
            )
            .map_err(err)?
            .check()
            .map_err(err)
        };
        let (cw, ch) = current;
        set_size(w.max(cw), h.max(ch))?;
        let reply = c
            .randr_set_crtc_config(
                self.crtc,
                x11rb::CURRENT_TIME,
                res.config_timestamp,
                0,
                0,
                mode,
                randr::Rotation::ROTATE0,
                &[self.output],
            )
            .map_err(err)?
            .reply()
            .map_err(err)?;
        if reply.status != randr::SetConfig::SUCCESS {
            return Err(format!("RandR: set mode {w}x{h}: {:?}", reply.status));
        }
        set_size(w, h)?;
        c.flush().map_err(err)?;
        log::info!("desktop resized to {w}x{h}");
        Ok((w, h))
    }

    fn make_mode(&self, w: u32, h: u32) -> Result<randr::Mode, String> {
        let name = format!("voxl-{w}x{h}");
        let info = randr::ModeInfo {
            id: 0,
            width: w as u16,
            height: h as u16,
            dot_clock: w * h * crate::video::FRAMERATE,
            hsync_start: w as u16 + 1,
            hsync_end: w as u16 + 2,
            htotal: w as u16 + 3,
            hskew: 0,
            vsync_start: h as u16 + 1,
            vsync_end: h as u16 + 2,
            vtotal: h as u16 + 3,
            name_len: name.len() as u16,
            mode_flags: randr::ModeFlag::from(0u32),
        };
        Ok(self
            .conn
            .randr_create_mode(self.root, info, name.as_bytes())
            .map_err(err)?
            .reply()
            .map_err(err)?
            .mode)
    }
}

#[cfg(target_os = "linux")]
impl crate::video::Resize for Screen {
    fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
        self.resize_wish(wish)
    }
}
