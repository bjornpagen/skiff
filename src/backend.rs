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

/// Sink for pushing viewer clipboard updates to the desktop backend, decoupled from the
/// latency-sensitive [`crate::event::DesktopInput`] channel for lazy payload serving (`INCR`),
/// while synchronizing display-server ownership before returning so an immediately following
/// paste shortcut (`Up::Key` / `Up::Pointer`) can never observe the previous clipboard.
pub trait ClipboardSink: Send + Sync + 'static {
    fn set_selection(&self, selection: Selection);
}

/// How the capture loop waits for the next backend event when pacing chooses [`crate::video::pacing::On::Event`].
///
/// Unifies pull-based OS fds, push-based wake sources, and already-buffered userspace
/// events into one closed sum type so blocking in `poll` while events sit buffered in
/// userspace is unrepresentable.
pub enum EventSource<'a> {
    /// Backend already holds buffered userspace events or unsubtracted damage;
    /// skip blocking in `poll` and pump immediately.
    Ready,
    /// Pull-based backend with no buffered userspace events; wait on this OS descriptor
    /// alongside `Desk::waker`.
    Poll(Waitable<'a>),
    /// Push-based backend (e.g. macOS ScreenCaptureKit) that wakes `Desk::waker` directly.
    Push,
}

/// Platform screen-capture source (supports both pull-based X11/Wayland SHM and push-based
/// macOS ScreenCaptureKit / Wayland PipeWire).
pub trait Capture: Send {
    fn size(&self) -> (u32, u32);

    /// Reports whether the backend already has buffered userspace work (`Ready`), exposes a
    /// pollable OS descriptor (`Poll`), or wakes `Desk` via push callbacks (`Push`).
    fn event_source(&self) -> EventSource<'_>;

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
