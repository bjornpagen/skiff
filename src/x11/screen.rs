//! X11 RandR dynamic resolution and refresh rate adapting `DisplayWish` to Xvfb's limits.
//!
//! Represents each screen mode by its exact `(width, height, htotal, vtotal, dot_clock)`
//! (`ModeSpec`) so a mode switch occurs whenever either pixel dimensions OR the active CRTC's
//! refresh rate differs from `video::FRAMERATE` — including upgrading an already-running
//! Xvfb from 60 Hz to 120.00 Hz on daemon startup.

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

/// Minimal RandR sync blanking margin per axis (`sync_start = +1`, `sync_end = +2`, `total = +3`),
/// so `dot_clock = (width + 3) * (height + 3) * refresh_hz` yields an exact integer refresh rate.
const BLANKING_MARGIN: u32 = 3;

/// Exact RandR mode identity: pixel dimensions, scan totals, and pixel clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeSpec {
    pub width: u32,
    pub height: u32,
    pub htotal: u32,
    pub vtotal: u32,
    pub dot_clock: u32,
}

impl ModeSpec {
    /// Builds the RandR mode specification for `(width, height)` at exact `refresh_hz`.
    pub fn for_size(width: u32, height: u32, refresh_hz: u32) -> Self {
        let htotal = width + BLANKING_MARGIN;
        let vtotal = height + BLANKING_MARGIN;
        let dot_clock = (u64::from(htotal) * u64::from(vtotal) * u64::from(refresh_hz))
            .min(u64::from(u32::MAX)) as u32;
        Self {
            width,
            height,
            htotal,
            vtotal,
            dot_clock,
        }
    }

    /// Canonical RandR mode name incorporating dimensions and target refresh rate so it never
    /// collides with modes created at a different refresh rate.
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub fn name(self, refresh_hz: u32) -> String {
        format!("voxl-{}x{}@{refresh_hz}", self.width, self.height)
    }

    /// Returns `true` iff a RandR mode's geometry and pixel clock match this spec exactly.
    pub fn matches_mode(
        self,
        width: u32,
        height: u32,
        htotal: u32,
        vtotal: u32,
        dot_clock: u32,
    ) -> bool {
        (width, height, htotal, vtotal, dot_clock)
            == (
                self.width,
                self.height,
                self.htotal,
                self.vtotal,
                self.dot_clock,
            )
    }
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
        let mut screen = Self {
            conn,
            root,
            output,
            crtc,
            max: (u32::from(range.max_width), u32::from(range.max_height)),
            mm_per_px,
        };
        // Ensure an already-running Xvfb switches to the exact `video::FRAMERATE` mode
        // immediately on startup instead of staying stuck on an older 60 Hz mode.
        let initial = ModeSpec::for_size(w, h, crate::video::FRAMERATE);
        screen.apply_mode(initial)?;
        Ok(screen)
    }

    pub fn max(&self) -> (u32, u32) {
        self.max
    }

    pub fn resize_wish(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
        let (w, h) = fit(wish, self.max);
        let target = ModeSpec::for_size(w, h, crate::video::FRAMERATE);
        self.apply_mode(target)
    }

    fn apply_mode(&mut self, target: ModeSpec) -> Result<(u32, u32), String> {
        let c = &self.conn;
        let geometry = c
            .get_geometry(self.root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let (cw, ch) = (u32::from(geometry.width), u32::from(geometry.height));
        let res = c
            .randr_get_screen_resources(self.root)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let crtc_info = c
            .randr_get_crtc_info(self.crtc, res.config_timestamp)
            .map_err(err)?
            .reply()
            .map_err(err)?;
        let active_matches = (cw, ch) == (target.width, target.height)
            && res
                .modes
                .iter()
                .find(|m| m.id == crtc_info.mode)
                .is_some_and(|m| {
                    target.matches_mode(
                        u32::from(m.width),
                        u32::from(m.height),
                        u32::from(m.htotal),
                        u32::from(m.vtotal),
                        m.dot_clock,
                    )
                });
        if active_matches {
            return Ok((target.width, target.height));
        }

        let mode = match res.modes.iter().find(|m| {
            target.matches_mode(
                u32::from(m.width),
                u32::from(m.height),
                u32::from(m.htotal),
                u32::from(m.vtotal),
                m.dot_clock,
            )
        }) {
            Some(m) => m.id,
            None => self.make_mode(target)?,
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
        set_size(target.width.max(cw), target.height.max(ch))?;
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
            return Err(format!(
                "RandR: set mode {}x{}@{}: {:?}",
                target.width,
                target.height,
                crate::video::FRAMERATE,
                reply.status
            ));
        }
        set_size(target.width, target.height)?;
        c.flush().map_err(err)?;
        log::info!(
            "desktop mode set to {}x{}@{}Hz",
            target.width,
            target.height,
            crate::video::FRAMERATE
        );
        Ok((target.width, target.height))
    }

    fn make_mode(&self, spec: ModeSpec) -> Result<randr::Mode, String> {
        let name = spec.name(crate::video::FRAMERATE);
        let info = randr::ModeInfo {
            id: 0,
            width: spec.width as u16,
            height: spec.height as u16,
            dot_clock: spec.dot_clock,
            hsync_start: (spec.width + 1) as u16,
            hsync_end: (spec.width + 2) as u16,
            htotal: spec.htotal as u16,
            hskew: 0,
            vsync_start: (spec.height + 1) as u16,
            vsync_end: (spec.height + 2) as u16,
            vtotal: spec.vtotal as u16,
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
