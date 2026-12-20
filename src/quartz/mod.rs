//! macOS Quartz / ScreenCaptureKit host desktop backend for `skiff`.
//!
//! Provides the four platform-neutral backend seams from [`crate::backend`] and
//! [`crate::event`]:
//! - [`capture`]: push-based 120 fps `ScreenCaptureKit` capture (`32BGRA` sRGB, dirty rects).
//! - [`screen`]: scale-aware `CGDisplayMode` switching with HiDPI matching and drop restore.
//! - [`input`], [`tablet`], [`hid_tablet`]: `CGEventPost` pointer/scroll/keyboard/text plus
//!   full Apple Pencil Pro support (native `IOHIDUserDevice` virtual HID digitizer when
//!   entitled, or zero-entitlement `CGEventPost` Wacom tablet emulation).
//! - [`desktop`]: `NSPasteboard` MIME clipboard (honoring `org.nspasteboard.ConcealedType`)
//!   and `NSCursor` premultiplied BGRA8 cursor streaming.

pub mod capture;
pub mod desktop;
pub mod ffi;
pub mod hid_tablet;
pub mod input;
pub mod screen;
pub mod tablet;

#[cfg(test)]
mod tests;

pub use capture::QuartzCaptureFactory;
pub use screen::QuartzScreen;

use crate::backend::{BackendError, ClipboardSink, NoopWindowResolver, WindowResolver};
use crate::event::Input;
use crate::seat::Desk;
use ffi::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayModeGetPixelHeight,
    CGDisplayModeGetPixelWidth, CGDisplayModeRelease, CGMainDisplayID, CGPoint, CGRect,
};
use parking_lot::Mutex;
use std::sync::Arc;

/// Owned fields copied while the ScreenCaptureKit callback's NSError is valid.
#[derive(Debug, thiserror::Error)]
#[error("{description}")]
pub struct ScreenCaptureError {
    pub domain: Option<String>,
    pub code: isize,
    pub description: String,
}

impl ScreenCaptureError {
    fn message(error: Option<&Self>) -> &str {
        error.map_or("unknown error", |err| err.description.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum QuartzError {
    #[error("CVPixelBufferLockBaseAddress failed: {0}")]
    Lock(i32),
    #[error(
        "CVPixelBuffer geometry {w}x{h} (stride {stride}) smaller than {expected_w}x{expected_h}"
    )]
    Geometry {
        w: usize,
        h: usize,
        stride: usize,
        expected_w: u32,
        expected_h: u32,
    },
    #[error("{} (grant Screen Recording in System Settings > Privacy & Security)", ScreenCaptureError::message(.0.as_ref()))]
    ShareableContent(#[source] Option<ScreenCaptureError>),
    #[error("display {0} not found in SCShareableContent")]
    DisplayMissing(CGDirectDisplayID),
    #[error("SCStream addStreamOutput failed: {}", ScreenCaptureError::message(.0.as_ref()))]
    AddOutput(#[source] Option<ScreenCaptureError>),
    #[error("SCStream startCapture failed: {}", ScreenCaptureError::message(.0.as_ref()))]
    Start(#[source] Option<ScreenCaptureError>),
    #[error("CGDisplayCopyDisplayMode failed for display {0}")]
    DisplayMode(CGDirectDisplayID),
    #[error("CGBeginDisplayConfiguration failed: {0}")]
    BeginConfiguration(i32),
    #[error("CGConfigureDisplayWithDisplayMode failed: {0}")]
    ConfigureDisplay(i32),
    #[error("CGCompleteDisplayConfiguration failed: {0}")]
    CompleteConfiguration(i32),
    #[error("CVPixelBufferGetBaseAddress returned null")]
    NoBaseAddress,
    #[error("CVPixelBuffer byte size overflow")]
    BufferOverflow,
    #[error("ScreenCaptureKit SCShareableContent unavailable (macOS 12.3+ required)")]
    ShareableContentUnavailable,
    #[error("timed out querying SCShareableContent for displays")]
    QueryTimeout(#[source] std::sync::mpsc::RecvTimeoutError),
    #[error("SCShareableContent returned no displays")]
    NoDisplays,
    #[error("SCStreamConfiguration class unavailable")]
    ConfigurationUnavailable,
    #[error("SCStreamConfiguration init failed")]
    Configuration,
    #[error("CGDisplayCreateImage returned null (check Screen Recording permission)")]
    DisplayImage,
    #[error("CGBitmapContextCreate failed for display snapshot")]
    BitmapContext,
    #[error("allocating SkiffSCStreamOutput delegate failed")]
    Delegate,
    #[error("SCContentFilter initWithDisplay:excludingWindows: failed")]
    ContentFilter,
    #[error("SCStream initWithFilter:configuration:delegate: failed")]
    Stream,
    #[error("dispatch_queue_create failed")]
    DispatchQueue,
    #[error("timed out starting ScreenCaptureKit stream")]
    StartTimeout(#[source] std::sync::mpsc::RecvTimeoutError),
    #[error("CGEventSourceCreate(kCGEventSourceStateHIDSystemState) failed")]
    EventSource,
}

/// Rounds `(width, height)` down to even 4:2:0-compatible pixel dimensions (`>= 2`).
#[inline]
pub fn even_size(width: u32, height: u32) -> (u32, u32) {
    ((width & !1).max(2), (height & !1).max(2))
}

/// Live geometry linking Quartz global display points and streamed capture picture pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayGeometry {
    pub display: CGDirectDisplayID,
    /// Display bounds in global Quartz points.
    pub bounds: CGRect,
    /// Streamed picture width in pixels (even-aligned).
    pub width: u32,
    /// Streamed picture height in pixels (even-aligned).
    pub height: u32,
}

impl DisplayGeometry {
    /// Queries the live bounds and backing pixel dimensions of `display`.
    pub fn for_display(display: CGDirectDisplayID) -> Self {
        // SAFETY: stateless CoreGraphics display queries with balanced mode release.
        let (bounds, raw_w, raw_h) = unsafe {
            let bounds = CGDisplayBounds(display);
            let mode = CGDisplayCopyDisplayMode(display);
            if !mode.is_null() {
                let pw = CGDisplayModeGetPixelWidth(mode) as u32;
                let ph = CGDisplayModeGetPixelHeight(mode) as u32;
                CGDisplayModeRelease(mode);
                (bounds, pw, ph)
            } else {
                (
                    bounds,
                    bounds.size.width.round().max(2.0) as u32,
                    bounds.size.height.round().max(2.0) as u32,
                )
            }
        };
        let (width, height) = even_size(raw_w, raw_h);
        Self {
            display,
            bounds,
            width,
            height,
        }
    }

    /// Picture pixels per logical Quartz point along X (`>= 1.0` on Retina / 1x displays).
    #[inline]
    pub fn scale_x(&self) -> f64 {
        if self.bounds.size.width > 0.0 {
            f64::from(self.width) / self.bounds.size.width
        } else {
            1.0
        }
    }

    /// Picture pixels per logical Quartz point along Y.
    #[inline]
    pub fn scale_y(&self) -> f64 {
        if self.bounds.size.height > 0.0 {
            f64::from(self.height) / self.bounds.size.height
        } else {
            1.0
        }
    }

    /// Representative backing scale factor (e.g. `2.0` on Retina, `1.0` on non-Retina).
    #[inline]
    pub fn backing_scale(&self) -> f64 {
        self.scale_x().max(1.0)
    }

    /// Maps a 1/256th picture-pixel coordinate `(x_fixed, y_fixed)` to global Quartz display
    /// point coordinates clamped cleanly inside `self.bounds`.
    pub fn fixed_to_cg_point(&self, x_fixed: u32, y_fixed: u32) -> CGPoint {
        let max_px_x = (f64::from(self.width) - (1.0 / 256.0)).max(0.0);
        let max_px_y = (f64::from(self.height) - (1.0 / 256.0)).max(0.0);
        let px_x = (f64::from(x_fixed) / 256.0).clamp(0.0, max_px_x);
        let px_y = (f64::from(y_fixed) / 256.0).clamp(0.0, max_px_y);
        CGPoint {
            x: self.bounds.origin.x + px_x / self.scale_x(),
            y: self.bounds.origin.y + px_y / self.scale_y(),
        }
    }
}

/// Complete initialized macOS Quartz host desktop backend returned by [`open`].
pub struct QuartzBackend {
    pub max_shape: (u32, u32),
    pub factory: QuartzCaptureFactory,
    pub screen: QuartzScreen,
    pub clipboard: Arc<dyn ClipboardSink>,
    pub windows: Arc<dyn WindowResolver>,
    pub input: Input,
}

/// Opens the macOS Quartz host desktop backend for the main display.
pub fn open(desk: Arc<Desk>) -> Result<QuartzBackend, BackendError> {
    if !ffi::preflight_screen_capture_access() {
        let _ = ffi::request_screen_capture_access();
        log::error!(
            "Screen Recording permission is missing: enable skiff (or its parent terminal) in \
             System Settings > Privacy & Security > Screen Recording, then restart"
        );
    }
    if !ffi::is_accessibility_trusted() {
        let _ = ffi::prompt_accessibility_trust();
        log::warn!(
            "Accessibility permission is missing, so pointer/keyboard/tablet injection may be \
             ignored: enable skiff in System Settings > Privacy & Security > Accessibility"
        );
    }

    // SAFETY: stateless CoreGraphics query for the primary display ID.
    let display = unsafe { CGMainDisplayID() };
    let initial_geom = DisplayGeometry::for_display(display);
    let geometry = Arc::new(Mutex::new(initial_geom));

    let screen = QuartzScreen::open(display, geometry.clone())?;
    let max_shape = screen.max_shape();
    let factory = QuartzCaptureFactory::new(display, desk.clone(), geometry.clone());
    let clipboard = desktop::spawn(desk, geometry.clone())?;
    let input = input::spawn(geometry, clipboard.clone())?;

    Ok(QuartzBackend {
        max_shape,
        factory,
        screen,
        clipboard,
        windows: Arc::new(NoopWindowResolver),
        input,
    })
}
