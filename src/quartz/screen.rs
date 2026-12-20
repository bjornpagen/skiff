//! Scale-aware macOS `CGDisplayMode` dynamic resolution switching implementing
//! [`crate::backend::Resize`], restoring the user's original display mode on drop.

use super::ffi::*;
use super::QuartzError;
use super::{even_size, DisplayGeometry};
use crate::backend::BackendError;
use crate::backend::Resize;
use crate::protocol::DisplayWish;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// AV1 Annex A.3 Level 6.2 hard bounds (`src/av1/config.rs`) so `max_shape` always fits.
const AV1_MAX_WIDTH: u32 = 16_384;
const AV1_MAX_HEIGHT: u32 = 8_704;
const AV1_MAX_PIXELS: u64 = 35_651_584;

const MIN_MODE_WIDTH: u32 = 320;
const MIN_MODE_HEIGHT: u32 = 200;

/// Plain metadata for one macOS `CGDisplayMode`, decoupled from CoreGraphics handles for
/// pure unit testing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayModeInfo {
    pub io_mode_id: i32,
    pub width_pt: u32,
    pub height_pt: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub refresh_hz: f64,
    pub usable: bool,
}

impl DisplayModeInfo {
    /// Whether this mode is a HiDPI (Retina) mode where backing pixels exceed logical points.
    #[inline]
    pub fn is_hidpi(&self) -> bool {
        self.pixel_width > self.width_pt || self.pixel_height > self.height_pt
    }

    /// Backing pixels per logical point along the horizontal axis.
    #[inline]
    pub fn backing_scale(&self) -> f64 {
        f64::from(self.pixel_width) / f64::from(self.width_pt.max(1))
    }

    /// Even-aligned capture pixel dimensions (`4:2:0` / AV1 compatible).
    #[inline]
    pub fn capture_size(&self) -> (u32, u32) {
        even_size(self.pixel_width, self.pixel_height)
    }

    /// Whether this mode is usable for desktop GUI and fits within AV1 Level 6.2.
    #[inline]
    pub fn is_candidate(&self) -> bool {
        let (w, h) = self.capture_size();
        self.usable
            && w >= MIN_MODE_WIDTH
            && h >= MIN_MODE_HEIGHT
            && w <= AV1_MAX_WIDTH
            && h <= AV1_MAX_HEIGHT
            && u64::from(w) * u64::from(h) <= AV1_MAX_PIXELS
    }
}

/// Selects the best index in `modes` matching a scale-aware [`DisplayWish`].
///
/// Selection priority:
/// 1. Prefers HiDPI modes when `wish.scale_120() >= 180` (`>= 1.5x`) and 1x modes when
///    `wish.scale_120() < 180`, falling back gracefully if only one class exists.
/// 2. Minimizes logical-point distance (`wish.width / scale`, `wish.height / scale`),
///    pixel distance, and aspect-ratio distortion.
/// 3. Prefers refresh rates closest to `preferred_refresh_hz` (treating `0.0` reported by
///    ProMotion / built-in panels as matching `preferred_refresh_hz`).
pub fn choose_best_mode(
    modes: &[DisplayModeInfo],
    wish: DisplayWish,
    preferred_refresh_hz: f64,
) -> Option<usize> {
    let want_scale = f64::from(wish.scale_120()) / 120.0;
    let want_hidpi = wish.scale_120() >= 180;
    let want_pt_w = (f64::from(wish.width()) / want_scale).max(1.0);
    let want_pt_h = (f64::from(wish.height()) / want_scale).max(1.0);
    let want_px_w = f64::from(wish.width());
    let want_px_h = f64::from(wish.height());
    let want_aspect = want_px_w / want_px_h.max(1.0);

    let mut best: Option<(usize, (u8, i64, i64))> = None;

    for (idx, m) in modes.iter().enumerate() {
        if !m.is_candidate() {
            continue;
        }
        let hidpi_penalty: u8 = if m.is_hidpi() == want_hidpi { 0 } else { 1 };

        let pt_err =
            (f64::from(m.width_pt) - want_pt_w).abs() + (f64::from(m.height_pt) - want_pt_h).abs();
        let px_err = (f64::from(m.pixel_width) - want_px_w).abs()
            + (f64::from(m.pixel_height) - want_px_h).abs();
        let mode_aspect = f64::from(m.pixel_width) / f64::from(m.pixel_height.max(1));
        let aspect_err = (mode_aspect - want_aspect).abs();

        // Weight logical-point fidelity heavily when HiDPI is requested so UI chrome renders
        // at comfortable physical size on Retina/iPad viewers, while also rewarding exact
        // backing-pixel match and aspect ratio.
        let geom_score = if want_hidpi && m.is_hidpi() {
            pt_err * 2.0 + px_err * 0.5 + aspect_err * 250.0
        } else {
            px_err * 1.5 + pt_err * 1.0 + aspect_err * 250.0
        };
        let geom_key = (geom_score * 100.0).round() as i64;

        let refresh_err = if m.refresh_hz <= 0.0 || preferred_refresh_hz <= 0.0 {
            0.0
        } else {
            (m.refresh_hz - preferred_refresh_hz).abs()
        };
        let refresh_key = (refresh_err * 100.0).round() as i64;

        let key = (hidpi_penalty, geom_key, refresh_key);
        if best.is_none_or(|(_, best_key)| key < best_key) {
            best = Some((idx, key));
        }
    }

    best.map(|(idx, _)| idx)
}

/// Computes the maximum AV1-legal `(width, height)` envelope across `modes`.
pub fn max_shape_for_modes(modes: &[DisplayModeInfo], fallback: (u32, u32)) -> (u32, u32) {
    let mut max_w = fallback.0;
    let mut max_h = fallback.1;
    let mut largest_area_shape = fallback;
    let mut largest_area = u64::from(fallback.0) * u64::from(fallback.1);

    for m in modes {
        if !m.is_candidate() {
            continue;
        }
        let (w, h) = m.capture_size();
        max_w = max_w.max(w);
        max_h = max_h.max(h);
        let area = u64::from(w) * u64::from(h);
        if area > largest_area {
            largest_area = area;
            largest_area_shape = (w, h);
        }
    }

    let (w, h) = even_size(max_w.min(AV1_MAX_WIDTH), max_h.min(AV1_MAX_HEIGHT));
    if u64::from(w) * u64::from(h) <= AV1_MAX_PIXELS {
        (w, h)
    } else {
        even_size(
            largest_area_shape.0.min(AV1_MAX_WIDTH),
            largest_area_shape.1.min(AV1_MAX_HEIGHT),
        )
    }
}

struct StoredMode {
    info: DisplayModeInfo,
    mode: CGDisplayModeRef,
}

// SAFETY: `CGDisplayModeRef` is an immutable CoreFoundation reference-counted object.
unsafe impl Send for StoredMode {}

impl Drop for StoredMode {
    fn drop(&mut self) {
        if !self.mode.is_null() {
            // SAFETY: balances retain / copy ownership of `self.mode`.
            unsafe { CGDisplayModeRelease(self.mode) };
        }
    }
}

unsafe fn read_mode_info(mode: CGDisplayModeRef) -> DisplayModeInfo {
    DisplayModeInfo {
        io_mode_id: CGDisplayModeGetIODisplayModeID(mode),
        width_pt: CGDisplayModeGetWidth(mode) as u32,
        height_pt: CGDisplayModeGetHeight(mode) as u32,
        pixel_width: CGDisplayModeGetPixelWidth(mode) as u32,
        pixel_height: CGDisplayModeGetPixelHeight(mode) as u32,
        refresh_hz: CGDisplayModeGetRefreshRate(mode),
        usable: CGDisplayModeIsUsableForDesktopGUI(mode),
    }
}

/// macOS Quartz dynamic display-mode manager implementing [`Resize`].
pub struct QuartzScreen {
    display: CGDirectDisplayID,
    geometry: Arc<Mutex<DisplayGeometry>>,
    original: StoredMode,
    current_io_id: i32,
    resized: bool,
    modes: Vec<StoredMode>,
    max_shape: (u32, u32),
}

// SAFETY: `QuartzScreen` owns immutable `CGDisplayModeRef`s and updates `geometry` under a mutex.
unsafe impl Send for QuartzScreen {}

impl QuartzScreen {
    pub fn open(
        display: CGDirectDisplayID,
        geometry: Arc<Mutex<DisplayGeometry>>,
    ) -> Result<Self, QuartzError> {
        // SAFETY: CoreGraphics display-mode enumeration with balanced CFRelease/CFRetain.
        let (original, modes) = unsafe {
            let cur = CGDisplayCopyDisplayMode(display);
            if cur.is_null() {
                return Err(QuartzError::DisplayMode(display));
            }
            let orig_info = read_mode_info(cur);
            let original = StoredMode {
                info: orig_info,
                mode: cur,
            };

            let keys = [kCGDisplayShowDuplicateLowResolutionModes as CFTypeRef];
            let vals = [kCFBooleanTrue];
            let opts = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                1,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            );
            let all = CGDisplayCopyAllDisplayModes(display, opts);
            if !opts.is_null() {
                CFRelease(opts);
            }

            let mut modes: Vec<StoredMode> = Vec::new();
            if !all.is_null() {
                let count = CFArrayGetCount(all);
                for i in 0..count {
                    let m = CFArrayGetValueAtIndex(all, i) as CGDisplayModeRef;
                    if m.is_null() {
                        continue;
                    }
                    let info = read_mode_info(m);
                    if !info.is_candidate() {
                        continue;
                    }
                    if modes.iter().any(|x| x.info.io_mode_id == info.io_mode_id) {
                        continue;
                    }
                    CFRetain(m.cast());
                    modes.push(StoredMode { info, mode: m });
                }
                CFRelease(all);
            }

            // Always ensure the current startup mode is selectable even if marked non-standard.
            if !modes
                .iter()
                .any(|x| x.info.io_mode_id == original.info.io_mode_id)
            {
                CFRetain(original.mode.cast());
                let mut info = original.info;
                info.usable = true;
                modes.push(StoredMode {
                    info,
                    mode: original.mode,
                });
            }

            (original, modes)
        };

        let infos: Vec<DisplayModeInfo> = modes.iter().map(|m| m.info).collect();
        let fallback = original.info.capture_size();
        let max_shape = max_shape_for_modes(&infos, fallback);
        let current_io_id = original.info.io_mode_id;

        log::info!(
            "Quartz display {display}: {} usable modes (current {}x{} pt / {}x{} px, max {}x{})",
            modes.len(),
            original.info.width_pt,
            original.info.height_pt,
            original.info.pixel_width,
            original.info.pixel_height,
            max_shape.0,
            max_shape.1,
        );

        Ok(Self {
            display,
            geometry,
            original,
            current_io_id,
            resized: false,
            modes,
            max_shape,
        })
    }

    pub fn max_shape(&self) -> (u32, u32) {
        self.max_shape
    }

    /// Restores the original display mode if it was changed during the session.
    pub fn restore(&mut self) -> Result<(), QuartzError> {
        if !self.resized {
            return Ok(());
        }
        set_display_mode(
            self.display,
            self.original.mode,
            self.original.info.io_mode_id,
            (self.original.info.width_pt, self.original.info.height_pt),
        )?;
        self.current_io_id = self.original.info.io_mode_id;
        self.resized = false;
        *self.geometry.lock() = DisplayGeometry::for_display(self.display);
        log::info!(
            "Quartz display {} restored to {}x{} pt ({}x{} px)",
            self.display,
            self.original.info.width_pt,
            self.original.info.height_pt,
            self.original.info.pixel_width,
            self.original.info.pixel_height,
        );
        Ok(())
    }
}

impl Resize for QuartzScreen {
    fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
        self.resize_typed(wish).map_err(|e| e.to_string())
    }

    fn resize_typed(&mut self, wish: DisplayWish) -> Result<(u32, u32), BackendError> {
        let infos: Vec<DisplayModeInfo> = self.modes.iter().map(|m| m.info).collect();
        let preferred_hz = if self.original.info.refresh_hz > 0.0 {
            self.original.info.refresh_hz.max(120.0)
        } else {
            120.0
        };
        let Some(idx) = choose_best_mode(&infos, wish, preferred_hz) else {
            let geom = DisplayGeometry::for_display(self.display);
            *self.geometry.lock() = geom;
            return Ok((geom.width, geom.height));
        };
        let chosen = &self.modes[idx];
        let target_size = chosen.info.capture_size();

        // Check actual live mode in case the user changed resolution in System Settings.
        let live_io_id = unsafe {
            let cur = CGDisplayCopyDisplayMode(self.display);
            if cur.is_null() {
                self.current_io_id
            } else {
                let id = CGDisplayModeGetIODisplayModeID(cur);
                CGDisplayModeRelease(cur);
                id
            }
        };
        self.current_io_id = live_io_id;

        if chosen.info.io_mode_id == self.current_io_id {
            let geom = DisplayGeometry::for_display(self.display);
            *self.geometry.lock() = geom;
            return Ok((geom.width, geom.height));
        }

        set_display_mode(
            self.display,
            chosen.mode,
            chosen.info.io_mode_id,
            (chosen.info.width_pt, chosen.info.height_pt),
        )?;
        self.current_io_id = chosen.info.io_mode_id;
        self.resized = self.current_io_id != self.original.info.io_mode_id;

        let geom = DisplayGeometry::for_display(self.display);
        *self.geometry.lock() = geom;
        log::info!(
            "Quartz display {} switched to {}x{} pt ({}x{} px, {}x) for wish {}x{}@{}/120",
            self.display,
            chosen.info.width_pt,
            chosen.info.height_pt,
            target_size.0,
            target_size.1,
            chosen.info.backing_scale(),
            wish.width(),
            wish.height(),
            wish.scale_120(),
        );
        Ok((geom.width, geom.height))
    }
}

impl Drop for QuartzScreen {
    fn drop(&mut self) {
        if let Err(e) = self.restore() {
            log::warn!("failed to restore original Quartz display mode: {e}");
        }
    }
}

fn set_display_mode(
    display: CGDirectDisplayID,
    mode: CGDisplayModeRef,
    expected_io_id: i32,
    expected_pt: (u32, u32),
) -> Result<(), QuartzError> {
    // SAFETY: standard CoreGraphics display configuration transaction.
    unsafe {
        let mut cfg: CGDisplayConfigRef = std::ptr::null_mut();
        let begin = CGBeginDisplayConfiguration(&mut cfg);
        if begin != 0 || cfg.is_null() {
            return Err(QuartzError::BeginConfiguration(begin));
        }
        let conf = CGConfigureDisplayWithDisplayMode(cfg, display, mode, std::ptr::null());
        if conf != 0 {
            CGCancelDisplayConfiguration(cfg);
            return Err(QuartzError::ConfigureDisplay(conf));
        }
        let done = CGCompleteDisplayConfiguration(cfg, kCGConfigureForAppOnly);
        if done != 0 {
            return Err(QuartzError::CompleteConfiguration(done));
        }
    }

    // Wait briefly for the display bounds / mode ID to settle before ScreenCaptureKit rebuilds.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let settled = unsafe {
            let cur = CGDisplayCopyDisplayMode(display);
            let mode_ok = if !cur.is_null() {
                let id = CGDisplayModeGetIODisplayModeID(cur);
                CGDisplayModeRelease(cur);
                id == expected_io_id
            } else {
                false
            };
            let b = CGDisplayBounds(display);
            let bounds_ok =
                (b.size.width.round() as u32, b.size.height.round() as u32) == expected_pt;
            mode_ok || bounds_ok
        };
        if settled {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
