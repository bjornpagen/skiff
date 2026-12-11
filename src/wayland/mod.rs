//! Native Wayland desktop backend.
//!
//! Modular architecture mirroring `src/x11/`:
//! - `capture`: `ext_image_copy_capture_v1` (with `zwlr_screencopy_v1` fallback) + double-buffered
//!   `wl_shm` (`memfd_create`) + `ext_image_copy_capture_cursor_session_v1` cursor updates.
//! - `screen`: `zwlr_output_manager_v1` dynamic resolution & fractional `scale_120 / 120.0`.
//! - `input`: shared `/dev/uinput` Apple Pencil Pro tablet + `reis::ei` (`LIBEI_SOCKET`) or
//!   shared `/dev/uinput` virtual pointer/keyboard.
//! - `clipboard`: non-blocking two-way MIME sync via `ext_data_control_v1` (with
//!   `zwlr_data_control_v1` fallback).

mod capture;
mod clipboard;
mod input;
mod screen;
#[cfg(test)]
mod tests;

#[cfg(target_os = "linux")]
pub use capture::WaylandCaptureFactory;
#[cfg(target_os = "linux")]
pub use screen::WaylandScreen;

#[cfg(target_os = "linux")]
use std::os::unix::net::UnixStream;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::{atomic::AtomicU64, Arc};

/// Packs `(width, height)` into one lock-free `AtomicU64` shared across screen/capture/input.
pub(crate) const fn pack_size(w: u32, h: u32) -> u64 {
    ((w as u64) << 32) | (h as u64)
}

/// Unpacks `(width, height)` from [`pack_size`].
pub(crate) const fn unpack_size(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

/// Connects to the requested Wayland display socket name (or falls back to environment when
/// `display` is empty) without mutating process-global environment variables.
#[cfg(target_os = "linux")]
pub(crate) fn connect_wayland(display: &str) -> Result<wayland_client::Connection, String> {
    if display.is_empty() {
        return wayland_client::Connection::connect_to_env()
            .map_err(|e| format!("Wayland connect: {e}"));
    }
    let candidate = PathBuf::from(display);
    let socket_path = if candidate.is_absolute() {
        candidate
    } else {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .ok_or_else(|| "Wayland connect: XDG_RUNTIME_DIR not set".to_string())?;
        runtime.join(candidate)
    };
    let stream = UnixStream::connect(&socket_path)
        .map_err(|e| format!("Wayland connect ({}): {e}", socket_path.display()))?;
    wayland_client::Connection::from_socket(stream)
        .map_err(|e| format!("Wayland backend init: {e}"))
}

/// Complete native Wayland desktop backend bundle returned by [`open`].
#[cfg(target_os = "linux")]
pub struct WaylandBackend {
    pub max_shape: (u32, u32),
    pub factory: WaylandCaptureFactory,
    pub screen: WaylandScreen,
    pub clipboard: Arc<dyn crate::backend::ClipboardSink>,
    pub windows: Arc<dyn crate::backend::WindowResolver>,
    pub input: crate::event::Input,
}

/// Opens the native Wayland desktop backend on `display`.
#[cfg(target_os = "linux")]
pub fn open(
    display: String,
    desk: Arc<dyn crate::backend::DesktopSink>,
) -> Result<WaylandBackend, String> {
    let shared_size = Arc::new(AtomicU64::new(pack_size(1920, 1080)));
    let screen = WaylandScreen::open(&display, shared_size.clone())?;
    let max_shape = screen.max();
    let (clipboard, delivery) = clipboard::spawn(display.clone(), desk.clone())?;
    let input = input::spawn(shared_size.clone(), delivery)?;
    let factory = WaylandCaptureFactory::new(display, desk, shared_size);
    Ok(WaylandBackend {
        max_shape,
        factory,
        screen,
        clipboard,
        windows: Arc::new(crate::backend::NoopWindowResolver),
        input,
    })
}
