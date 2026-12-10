//! Platform-neutral desktop backend seams shared across X11, Wayland, and macOS Quartz.
//!
//! Every desktop backend exposes the same four orthogonal capabilities:
//! 1. [`CaptureFactory`] / [`Capture`] — pull-based (pollable fd) or push-based (callback waking
//!    `Desk`) screen capture converting dirty bands into full-range BT.601 `I420`.
//! 2. [`Resize`] — scale-aware dynamic display mode switching (`DisplayWish`).
//! 3. [`crate::event::Inject`] — low-latency pointer, Apple Pencil / tablet, keyboard, and text
//!    injection (never stalled by 16 MiB clipboard transfers).
//! 4. [`DesktopSink`] / [`ClipboardSink`] — asynchronous two-way MIME clipboard and cursor updates.

use crate::convert::I420;
use crate::protocol::{Cursor, DisplayWish, Selection};
use crate::seat::Waitable;
use crate::video::{ActiveMap, Band, Pending};

/// Narrow sink for desktop-to-seat events (cursor image and desktop clipboard changes),
/// mirroring [`crate::audio::AudioSink`].
pub trait DesktopSink: Send + Sync + 'static {
    fn set_cursor(&self, cursor: Cursor);
    /// Publishes a desktop clipboard update to the seated viewer; returns `true` iff delivered.
    fn set_selection(&self, selection: Selection) -> bool;
}

/// Asynchronous sink for pushing viewer clipboard updates to the desktop backend,
/// decoupled from the latency-sensitive [`crate::event::DesktopInput`] channel.
pub trait ClipboardSink: Send + Sync + 'static {
    fn set_selection(&self, selection: Selection);
}

/// Platform screen-capture source (supports both pull-based X11/Wayland SHM and push-based
/// macOS ScreenCaptureKit / Wayland PipeWire).
pub trait Capture: Send {
    fn size(&self) -> (u32, u32);

    /// Optional pollable OS descriptor for pull-based backends.
    ///
    /// Push-based backends (e.g. macOS ScreenCaptureKit) return `None` and call `desk.wake()`
    /// whenever a new frame or resize arrives.
    fn fd(&self) -> Option<Waitable<'_>>;

    /// Drains backend events and updates pending damage / rebuild flags without blocking.
    fn pump(&mut self) -> Result<(), String>;

    /// Pause or resume backend damage tracking when the seat is empty or unwatched so idle
    /// sessions incur zero wakeups. Default is a no-op for backends with passive observation.
    fn set_active(&mut self, _active: bool) -> Result<(), String> {
        Ok(())
    }

    fn needs_rebuild(&self) -> bool;
    fn pending(&self) -> Pending;
    fn clear_damage(&mut self);
    fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending;
    fn full(&self) -> Band;

    /// Returns a contiguous `width * height * 4` BGRX snapshot of the current desktop.
    fn snapshot(&mut self) -> Result<Vec<u8>, String>;

    /// Acquires pixels and converts all requested `bands` into `dst` (full-range BT.601 `I420`).
    ///
    /// Combining acquisition and conversion keeps locked `XShm` / `wl_buffer` / `CVPixelBuffer`
    /// lifetimes strictly scoped and lets backends fan out all bands in a single worker barrier.
    fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String>;
}

/// Factory constructing fresh [`Capture`] instances on startup and after resolution rebuilds.
pub trait CaptureFactory: Send + 'static {
    type Capturer: Capture;
    fn build(&mut self, convert_threads: usize) -> Result<Self::Capturer, String>;
}

/// Platform dynamic-resolution resize abstraction accepting a scale-aware [`DisplayWish`].
pub trait Resize: Send + 'static {
    fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String>;
}
