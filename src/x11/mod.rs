//! Legacy X11 backend quarantined strictly behind `src/x11/`.
//!
//! This is the ONLY module in the repository permitted to import `x11rb` or reference
//! Xvfb, XTEST, XFixes, XDamage, XShm, RandR, or XKB. A unit test in `tests.rs` scans
//! every other file under `src/` and fails if `x11rb` appears anywhere outside `src/x11/`.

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
mod xvfb;

#[cfg(target_os = "linux")]
pub use capture::Capturer;
#[cfg(target_os = "linux")]
pub use desktop::{spawn as spawn_desktop, ClipboardHandle};
#[cfg(target_os = "linux")]
pub use input::spawn as spawn_input;
#[cfg(target_os = "linux")]
pub use screen::Screen;
