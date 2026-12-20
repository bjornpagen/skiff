//! X11 desktop backend quarantined strictly behind `src/x11/`.
//!
//! Works uniformly on headless `Xorg` (`xf86-video-dummy`), GPU `Xorg`, and `Xvfb` with
//! standard MIT-SHM `XShmGetImage`, `XDamage` (`DELTA_RECTANGLES` + `XFixesFetchRegion`),
//! RandR CVT-RB dynamic resolution/DPI, XFixes cursor tracking, full outbound/inbound `INCR`
//! clipboard sync, XTEST/XKB/XI2 input, and shared Linux `/dev/uinput` Apple Pencil Pro tablet
//! + hi-res smooth scrolling.
//!
//! This is the ONLY module in the repository permitted to import `x11rb`. A unit test in
//! `tests.rs` scans every other file under `src/` and fails if `x11rb` appears outside `src/x11/`.

#[cfg(target_os = "linux")]
mod capture;
mod clipboard;
#[cfg(target_os = "linux")]
mod connection;
#[cfg(target_os = "linux")]
mod cursor;
#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "linux")]
mod input;
mod keys;
mod pointer;
mod screen;
#[cfg(test)]
mod tests;
mod text;

#[cfg(target_os = "linux")]
pub use capture::X11CaptureFactory;
#[cfg(target_os = "linux")]
pub use screen::Screen;

use crate::backend::BackendError;
#[cfg(target_os = "linux")]
use parking_lot::Mutex;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::Arc;

use x11rb::errors::{ConnectError, ConnectionError, ReplyError, ReplyOrIdError};

#[derive(Debug, thiserror::Error)]
pub enum X11Error {
    #[error("{0}")]
    Connect(#[from] ConnectError),
    #[error("{0}")]
    Connection(#[from] ConnectionError),
    #[error("{0}")]
    Reply(#[from] ReplyError),
    #[error("{0}")]
    Id(#[from] ReplyOrIdError),
    #[error("{0}")]
    DesktopWake(#[source] std::io::Error),
    #[error("MIT-SHM shmget({alloc_len}): {source}")]
    ShmGet {
        alloc_len: usize,
        source: std::io::Error,
    },
    #[error("MIT-SHM shmat: {0}")]
    ShmAt(#[source] std::io::Error),
    #[error("MIT-SHM generate_id: {0}")]
    ShmId(#[source] ReplyOrIdError),
    #[error("no MIT-SHM extension")]
    NoShm,
    #[error("MIT-SHM offset exceeds u32")]
    ShmOffset,
    #[error("unsupported root depth {0}")]
    RootDepth(u8),
    #[error("invalid X11 root geometry {width}x{height}")]
    RootGeometry { width: u32, height: u32 },
    #[error("X11 stride overflow")]
    StrideOverflow,
    #[error("X11 framebuffer size overflow")]
    FramebufferOverflow,
    #[error("MIT-SHM shm_attach send: {0}")]
    ShmAttachSend(#[source] ConnectionError),
    #[error("MIT-SHM shm_attach: {0}")]
    ShmAttach(#[source] ReplyError),
    #[error("damage_create send: {0}")]
    DamageCreateSend(#[source] ConnectionError),
    #[error("damage_create: {0}")]
    DamageCreate(#[source] ReplyError),
    #[error("X connect: {0}")]
    CaptureConnect(#[source] ConnectError),
    #[error("XShmGetImage send: {0}")]
    GetImageSend(#[source] ConnectionError),
    #[error("XShmGetImage reply: {0}")]
    GetImageReply(#[source] ReplyError),
    #[error("damage_subtract: {0}")]
    DamageSubtract(#[source] ConnectionError),
    #[error("xfixes_fetch_region send: {0}")]
    FetchRegionSend(#[source] ConnectionError),
    #[error("xfixes_fetch_region reply: {0}")]
    FetchRegionReply(#[source] ReplyError),
    #[error("RandR: {0}")]
    RandrConnect(#[source] ConnectError),
    #[error("RandR: {0}")]
    Randr(#[source] ReplyError),
    #[error("RandR: no usable output/CRTC")]
    NoOutput,
    #[error("RandR: set mode {width}x{height}@{refresh}: {status:?}")]
    SetMode {
        width: u32,
        height: u32,
        refresh: u32,
        status: x11rb::protocol::randr::SetConfig,
    },
    #[error("XKB {major}.{minor} older than 1.0")]
    XkbVersion { major: u16, minor: u16 },
    #[error("XI2 smooth scrolling: {0}")]
    Scroll(#[source] ReplyError),
    #[error("XI2 smooth scrolling: XTEST or XInput extension missing")]
    NoScrollExtension,
    #[error("XI2 smooth scrolling: XTEST pointer has no XI2 scroll axes")]
    NoScrollAxes,
    #[error("{path}: {source}")]
    KeymapRead {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("recovering keymap: {0}")]
    KeymapRecovery(#[source] ReplyError),
    #[error("invalid X11 keycode range {min}..={max}")]
    KeycodeRange { min: u8, max: u8 },
}

/// Complete X11 desktop backend bundle returned by [`open`].
#[cfg(target_os = "linux")]
pub struct X11Backend {
    pub max_shape: (u32, u32),
    pub factory: X11CaptureFactory,
    pub screen: Screen,
    pub clipboard: Arc<dyn crate::backend::ClipboardSink>,
    pub windows: Arc<dyn crate::backend::WindowResolver>,
    pub input: crate::event::Input,
}

/// Opens the X11 desktop backend on `display` (RandR screen, MIT-SHM capture factory,
/// async XFixes cursor + clipboard + window-resolver thread, and XTEST/uinput input thread).
#[cfg(target_os = "linux")]
pub fn open(
    display: String,
    keymap: PathBuf,
    desk: Arc<dyn crate::backend::DesktopSink>,
    targets: Arc<Mutex<crate::backend::SurfaceTargetRegistry>>,
) -> Result<X11Backend, BackendError> {
    let screen = Screen::open(&display)?;
    let max_shape = screen.max();
    let desktop = desktop::spawn(display.clone(), desk)?;
    let input = input::spawn(&display, keymap, desktop.delivery, targets)?;
    let factory = X11CaptureFactory::new(display);
    Ok(X11Backend {
        max_shape,
        factory,
        screen,
        clipboard: desktop.clipboard,
        windows: desktop.windows,
        input,
    })
}
