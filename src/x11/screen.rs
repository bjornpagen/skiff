//! X11 RandR dynamic resolution, refresh rate, and HiDPI physical size management.
//!
//! - Honors [`DisplayWish::scale_120`] by computing physical `mm_width`/`mm_height` for
//!   `96 DPI * scale_120 / 120`.
//! - Generates VESA CVT Reduced-Blanking (CVT-RB) compliant timings accepted by real `Xorg`
//!   (`xf86-video-dummy`, `modesetting`) and `Xvfb` at exact integer `video::FRAMERATE`.
//! - Tracks and destroys previous custom `skiff-*` RandR modes after switching (zero mode leak).
//! - Selects the first *connected* RandR output (falling back to `outputs[0]` if all are
//!   disconnected) with a compatible CRTC.

#[cfg(target_os = "linux")]
use super::connection::said;
use super::X11Error;
pub use crate::backend::fit_display_size as fit;
use crate::backend::BackendError;
#[cfg(target_os = "linux")]
use crate::protocol::DisplayWish;
#[cfg(target_os = "linux")]
use x11rb::connection::Connection;
#[cfg(target_os = "linux")]
use x11rb::protocol::randr::{self, ConnectionExt as _};
#[cfg(target_os = "linux")]
use x11rb::protocol::xproto::ConnectionExt as _;
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;

/// Standard VESA CVT-RB v1 horizontal timings (multiples of 8 pixels).
const CVT_RB_H_FRONT_PORCH: u32 = 48;
const CVT_RB_H_SYNC: u32 = 32;
const CVT_RB_H_BLANK: u32 = 160;

/// Standard VESA CVT-RB v1 vertical sync timings.
const CVT_RB_V_FRONT_PORCH: u32 = 3;
const CVT_RB_V_SYNC: u32 = 6;
const CVT_RB_MIN_V_BACK_PORCH: u32 = 6;
const CVT_RB_MIN_V_BLANK_LINES: u32 =
    CVT_RB_V_FRONT_PORCH + CVT_RB_V_SYNC + CVT_RB_MIN_V_BACK_PORCH;
/// Minimum vertical blanking interval in microseconds per VESA CVT 1.1 Reduced Blanking.
const CVT_RB_MIN_V_BLANK_US: f64 = 460.0;

/// Computes physical screen dimensions `(mm_width, mm_height)` for pixel size `(w, h)` at
/// `scale_120` (120 = 1.0x = 96 DPI, 240 = 2.0x = 192 DPI), clamped to `>= 1 mm`.
pub fn physical_mm(width: u32, height: u32, scale_120: u32) -> (u32, u32) {
    let dpi = 96.0 * (f64::from(scale_120.max(1)) / 120.0);
    let mm = |px: u32| ((f64::from(px) * 25.4 / dpi).round() as u32).max(1);
    (mm(width), mm(height))
}

/// Exact VESA CVT-RB compliant RandR mode specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeSpec {
    pub width: u32,
    pub height: u32,
    pub hsync_start: u32,
    pub hsync_end: u32,
    pub htotal: u32,
    pub vsync_start: u32,
    pub vsync_end: u32,
    pub vtotal: u32,
    pub dot_clock: u32,
}

impl ModeSpec {
    /// Builds a CVT-RB compliant RandR mode for `(width, height)` at exact `refresh_hz`.
    pub fn for_size(width: u32, height: u32, refresh_hz: u32) -> Self {
        let hz = refresh_hz.max(1);
        let hsync_start = width + CVT_RB_H_FRONT_PORCH;
        let hsync_end = hsync_start + CVT_RB_H_SYNC;
        let htotal = width + CVT_RB_H_BLANK;

        let frame_us = 1_000_000.0 / f64::from(hz);
        let active_us = (frame_us - CVT_RB_MIN_V_BLANK_US).max(1.0);
        let h_period_est = active_us / f64::from(height.max(1));
        let vblank =
            ((CVT_RB_MIN_V_BLANK_US / h_period_est).ceil() as u32).max(CVT_RB_MIN_V_BLANK_LINES);
        let vsync_start = height + CVT_RB_V_FRONT_PORCH;
        let vsync_end = vsync_start + CVT_RB_V_SYNC;
        let vtotal = height + vblank;

        let dot_clock =
            (u64::from(htotal) * u64::from(vtotal) * u64::from(hz)).min(u64::from(u32::MAX)) as u32;
        Self {
            width,
            height,
            hsync_start,
            hsync_end,
            htotal,
            vsync_start,
            vsync_end,
            vtotal,
            dot_clock,
        }
    }

    /// Canonical RandR mode name incorporating dimensions and target refresh rate so it never
    /// collides with modes created at a different refresh rate.
    #[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
    pub fn name(self, refresh_hz: u32) -> String {
        format!("skiff-{}x{}@{refresh_hz}", self.width, self.height)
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

/// Candidate RandR output inspected during output/CRTC selection.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputCandidate {
    pub output: u32,
    pub connected: bool,
    pub active_crtc: u32,
    pub possible_crtcs: Vec<u32>,
}

/// Selects the first *connected* output with a valid CRTC, falling back to the first output
/// with any CRTC (or `fallback_crtc`) when all outputs report disconnected.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn select_output_and_crtc(
    candidates: &[OutputCandidate],
    fallback_crtc: Option<u32>,
) -> Option<(u32, u32)> {
    let pick_crtc = |c: &OutputCandidate| -> Option<u32> {
        if c.active_crtc != 0 {
            Some(c.active_crtc)
        } else {
            c.possible_crtcs.first().copied().or(fallback_crtc)
        }
    };
    if let Some(connected) = candidates.iter().find(|c| c.connected) {
        if let Some(crtc) = pick_crtc(connected) {
            return Some((connected.output, crtc));
        }
    }
    let first = candidates.first()?;
    let crtc = pick_crtc(first)?;
    Some((first.output, crtc))
}

#[cfg(target_os = "linux")]
pub struct Screen {
    conn: RustConnection,
    root: u32,
    output: randr::Output,
    crtc: randr::Crtc,
    max: (u32, u32),
    last_mm: (u32, u32),
    /// Custom `skiff-*` RandR mode created by us and currently active; destroyed as soon as
    /// we switch to another mode so repeated resizes leak zero modes.
    owned_mode: Option<randr::Mode>,
}

#[cfg(target_os = "linux")]
fn randr_error(e: impl Into<x11rb::errors::ReplyError>) -> X11Error {
    X11Error::Randr(e.into())
}

#[cfg(target_os = "linux")]
impl Screen {
    pub fn open(display: &str) -> Result<Self, X11Error> {
        let (conn, n) = RustConnection::connect(Some(display)).map_err(X11Error::RandrConnect)?;
        let s = &conn.setup().roots[n];
        let (root, w, h) = (
            s.root,
            u32::from(s.width_in_pixels),
            u32::from(s.height_in_pixels),
        );
        let init_mm = (
            u32::from(s.width_in_millimeters).max(1),
            u32::from(s.height_in_millimeters).max(1),
        );
        conn.randr_query_version(1, 3)
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?;
        let res = conn
            .randr_get_screen_resources(root)
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?;

        let mut candidates = Vec::with_capacity(res.outputs.len());
        for &out in &res.outputs {
            if let Some(info) = said(
                conn.randr_get_output_info(out, res.config_timestamp)
                    .map_err(randr_error)?
                    .reply(),
            ) {
                candidates.push(OutputCandidate {
                    output: out,
                    connected: info.connection == randr::Connection::CONNECTED,
                    active_crtc: info.crtc,
                    possible_crtcs: info.crtcs,
                });
            }
        }
        let (output, crtc) = select_output_and_crtc(&candidates, res.crtcs.first().copied())
            .ok_or(X11Error::NoOutput)?;

        let range = conn
            .randr_get_screen_size_range(root)
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?;
        let mut screen = Self {
            conn,
            root,
            output,
            crtc,
            max: (u32::from(range.max_width), u32::from(range.max_height)),
            last_mm: init_mm,
            owned_mode: None,
        };
        // Upgrade the initial mode to exact `video::FRAMERATE` immediately on startup.
        let initial = ModeSpec::for_size(w, h, crate::video::FRAMERATE);
        let mm = physical_mm(w, h, 120);
        screen.apply_mode(initial, mm)?;
        Ok(screen)
    }

    pub fn max(&self) -> (u32, u32) {
        self.max
    }

    pub fn resize_wish(&mut self, wish: DisplayWish) -> Result<(u32, u32), X11Error> {
        let (w, h) = fit(wish, self.max);
        let target = ModeSpec::for_size(w, h, crate::video::FRAMERATE);
        let mm = physical_mm(w, h, wish.scale_120());
        self.apply_mode(target, mm)
    }

    fn destroy_custom_mode(&self, mode: randr::Mode) {
        if let Ok(cookie) = self.conn.randr_delete_output_mode(self.output, mode) {
            let _ = said(cookie.check());
        }
        if let Ok(cookie) = self.conn.randr_destroy_mode(mode) {
            let _ = said(cookie.check());
        }
    }

    fn apply_mode(
        &mut self,
        target: ModeSpec,
        target_mm: (u32, u32),
    ) -> Result<(u32, u32), X11Error> {
        let c = &self.conn;
        let geometry = c
            .get_geometry(self.root)
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?;
        let (cw, ch) = (u32::from(geometry.width), u32::from(geometry.height));
        let res = c
            .randr_get_screen_resources(self.root)
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?;
        let crtc_info = c
            .randr_get_crtc_info(self.crtc, res.config_timestamp)
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?;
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
            if self.last_mm != target_mm {
                c.randr_set_screen_size(
                    self.root,
                    target.width as u16,
                    target.height as u16,
                    target_mm.0,
                    target_mm.1,
                )
                .map_err(randr_error)?
                .check()
                .map_err(randr_error)?;
                c.flush().map_err(randr_error)?;
                self.last_mm = target_mm;
            }
            return Ok((target.width, target.height));
        }

        let (mode, created_fresh) = match res.modes.iter().find(|m| {
            target.matches_mode(
                u32::from(m.width),
                u32::from(m.height),
                u32::from(m.htotal),
                u32::from(m.vtotal),
                m.dot_clock,
            )
        }) {
            Some(m) => (m.id, false),
            None => (self.make_mode(target)?, true),
        };
        let on_output = c
            .randr_get_output_info(self.output, res.config_timestamp)
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?
            .modes;
        if !on_output.contains(&mode) {
            if let Err(e) = c
                .randr_add_output_mode(self.output, mode)
                .map_err(randr_error)
                .and_then(|ck| ck.check().map_err(randr_error))
            {
                if created_fresh {
                    self.destroy_custom_mode(mode);
                }
                return Err(e);
            }
        }
        let set_size = |w: u32, h: u32, mm: (u32, u32)| {
            c.randr_set_screen_size(self.root, w as u16, h as u16, mm.0, mm.1)
                .map_err(randr_error)?
                .check()
                .map_err(randr_error)
        };
        // Expand root framebuffer first when growing so the CRTC always fits inside it.
        let grow_w = target.width.max(cw);
        let grow_h = target.height.max(ch);
        let grow_mm = (
            target_mm.0.max(self.last_mm.0),
            target_mm.1.max(self.last_mm.1),
        );
        set_size(grow_w, grow_h, grow_mm)?;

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
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?;
        if reply.status != randr::SetConfig::SUCCESS {
            if created_fresh {
                self.destroy_custom_mode(mode);
            }
            return Err(X11Error::SetMode {
                width: target.width,
                height: target.height,
                refresh: crate::video::FRAMERATE,
                status: reply.status,
            });
        }
        set_size(target.width, target.height, target_mm)?;
        self.last_mm = target_mm;

        // Destroy our previous custom `skiff-*` mode now that the CRTC no longer uses it.
        let prev_owned = self.owned_mode.take();
        if created_fresh {
            self.owned_mode = Some(mode);
        } else if prev_owned == Some(mode) {
            self.owned_mode = prev_owned;
        }
        if let Some(old_mode) = prev_owned {
            if old_mode != mode {
                self.destroy_custom_mode(old_mode);
            }
        }

        c.flush().map_err(randr_error)?;
        log::info!(
            "desktop mode set to {}x{}@{}Hz ({}x{}mm)",
            target.width,
            target.height,
            crate::video::FRAMERATE,
            target_mm.0,
            target_mm.1
        );
        Ok((target.width, target.height))
    }

    fn make_mode(&self, spec: ModeSpec) -> Result<randr::Mode, X11Error> {
        let name = spec.name(crate::video::FRAMERATE);
        let info = randr::ModeInfo {
            id: 0,
            width: spec.width as u16,
            height: spec.height as u16,
            dot_clock: spec.dot_clock,
            hsync_start: spec.hsync_start as u16,
            hsync_end: spec.hsync_end as u16,
            htotal: spec.htotal as u16,
            hskew: 0,
            vsync_start: spec.vsync_start as u16,
            vsync_end: spec.vsync_end as u16,
            vtotal: spec.vtotal as u16,
            name_len: name.len() as u16,
            mode_flags: randr::ModeFlag::HSYNC_POSITIVE | randr::ModeFlag::VSYNC_NEGATIVE,
        };
        Ok(self
            .conn
            .randr_create_mode(self.root, info, name.as_bytes())
            .map_err(randr_error)?
            .reply()
            .map_err(randr_error)?
            .mode)
    }
}

#[cfg(target_os = "linux")]
impl crate::backend::Resize for Screen {
    fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
        self.resize_typed(wish).map_err(|e| e.to_string())
    }

    fn resize_typed(&mut self, wish: DisplayWish) -> Result<(u32, u32), BackendError> {
        self.resize_wish(wish).map_err(BackendError::from)
    }
}
