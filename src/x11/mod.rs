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

#[cfg(target_os = "linux")]
use parking_lot::Mutex;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::Arc;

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
) -> Result<X11Backend, String> {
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
