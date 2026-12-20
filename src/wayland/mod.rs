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

use crate::backend::BackendError;
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixStream;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::{atomic::AtomicU64, Arc};

#[derive(Debug, thiserror::Error)]
pub enum WaylandBackendError {
    #[error("Wayland connect: {0}")]
    Connect(#[source] wayland_client::ConnectError),
    #[error("Wayland connect: XDG_RUNTIME_DIR not set")]
    MissingRuntime,
    #[error("Wayland connect ({path}): {source}")]
    Socket {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("Wayland backend init: {0}")]
    Init(#[source] wayland_client::ConnectError),
    #[error("{operation}: {source}")]
    Registry {
        operation: &'static str,
        source: wayland_client::globals::GlobalError,
    },
    #[error("{operation}: {source}")]
    Dispatch {
        operation: &'static str,
        source: wayland_client::DispatchError,
    },
    #[error("{operation}: {source}")]
    Transport {
        operation: &'static str,
        source: wayland_client::backend::WaylandError,
    },
    #[error("Wayland compositor missing wl_shm")]
    MissingShm(#[source] wayland_client::globals::BindError),
    #[error("Wayland compositor has no wl_output")]
    MissingOutput(#[source] wayland_client::globals::BindError),
    #[error(
        "Wayland compositor supports neither ext_image_copy_capture_v1 nor zwlr_screencopy_v1"
    )]
    NoCapture(#[source] wayland_client::globals::BindError),
    #[error("memfd_create: {0}")]
    Memfd(#[source] std::io::Error),
    #[error("ftruncate: {0}")]
    Truncate(#[source] std::io::Error),
    #[error("mmap: {0}")]
    Map(#[source] std::io::Error),
    #[error("Wayland clipboard poll: {0}")]
    ClipboardPoll(#[source] nix::errno::Errno),
    #[error("{0}")]
    ClipboardWake(#[source] std::io::Error),
    #[error("Wayland compositor rejected output mode {w}x{h}")]
    ModeRejected { w: u32, h: u32 },
    #[error("LIBEI_SOCKET connect: {0}")]
    EiConnect(#[source] std::io::Error),
    #[error("libei handshake: {0}")]
    EiHandshake(#[source] reis::Error),
    #[error("Wayland SHM size overflow")]
    ShmOverflow,
    #[error("Wayland ext_image_copy_capture session stopped immediately")]
    ExtStopped,
    #[error("Wayland ext capture gave no valid buffer_size")]
    ExtSize,
    #[error("Wayland ext capture supports neither XRGB8888 nor ARGB8888 SHM")]
    ExtFormat,
    #[error("Wayland initial ext_image_copy_capture frame failed")]
    ExtFrame,
    #[error("wlr screencopy gave no valid buffer size")]
    WlrSize,
    #[error("wlr screencopy supports neither XRGB8888 nor ARGB8888")]
    WlrFormat,
    #[error("Wayland initial wlr_screencopy frame failed")]
    WlrFrame,
    #[error("Wayland output manager has no active head")]
    NoActiveHead,
    #[error("Wayland output configuration cancelled repeatedly")]
    Cancelled,
    #[error("Wayland data_control device finished")]
    DataControlFinished,
}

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
pub(crate) fn connect_wayland(
    display: &str,
) -> Result<wayland_client::Connection, WaylandBackendError> {
    if display.is_empty() {
        return wayland_client::Connection::connect_to_env().map_err(WaylandBackendError::Connect);
    }
    let candidate = PathBuf::from(display);
    let socket_path = if candidate.is_absolute() {
        candidate
    } else {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .ok_or(WaylandBackendError::MissingRuntime)?;
        runtime.join(candidate)
    };
    let stream =
        UnixStream::connect(&socket_path).map_err(|source| WaylandBackendError::Socket {
            path: socket_path,
            source,
        })?;
    wayland_client::Connection::from_socket(stream).map_err(WaylandBackendError::Init)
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
) -> Result<WaylandBackend, BackendError> {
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
