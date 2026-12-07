//! `voxl files serve`: the files service, a folder's listing, downloads and uploads, one
//! request a run, on the daemon's machine: run over ssh by the relay, and on each connection
//! of a mount's files socket for an app. The relay reads its bounds on what a run says from
//! here.

#[cfg(any(target_os = "linux", test))]
mod tool;
pub(crate) mod wire;
#[cfg(target_os = "linux")]
pub use tool::run;

/// The most entries a listing has: a folder holds more only in a tool's output, and the
/// page draws every entry it is sent. Provisional: upstream's bound (the first files
/// panel), unmeasured; what would measure it is the page's time to draw a listing of this
/// many. The panel shows the first ones and says nothing of the rest.
pub(crate) const ENTRIES_LISTED: usize = 5000;

/// The longest file name, in bytes: `NAME_MAX` in Linux's `<linux/limits.h>`, and the most
/// macOS's file systems take. Published.
pub(crate) const NAME_MAX: usize = 255;

/// The longest path, in bytes: `PATH_MAX` in Linux's `<linux/limits.h>`. Published.
pub(crate) const PATH_MAX: usize = 4096;

/// The most bytes JSON writes for one byte of a string: a control byte as `\u00XX`
/// (RFC 8259 §7). Published.
pub(crate) const JSON_ESCAPED: usize = 6;

/// The digits of the largest `u64`. Derived: counted here.
pub(crate) const U64_DIGITS: usize = {
    let (mut n, mut digits) = (u64::MAX, 0);
    while n > 0 {
        n /= 10;
        digits += 1;
    }
    digits
};
