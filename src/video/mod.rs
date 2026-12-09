//! Damage-driven single-seat video pipeline: capture -> I420 -> AV1 -> lane spare buffer.
//!
//! No `Arenas` or intermediate frame copies: the encoder codes into one reusable AV1 buffer
//! and writes the varint-framed protobuf `Frame` directly into the seated lane's spare buffer.

pub mod capture;
pub mod cursor;
pub mod damage;
pub mod encode;
pub mod pacing;
#[cfg(target_os = "linux")]
pub mod runner;
pub mod stats;
#[cfg(test)]
mod tests;

#[cfg(target_os = "linux")]
pub use capture::Resize;
#[cfg(target_os = "linux")]
pub use damage::{ActiveMap, Band, Damage, Pending};
#[cfg(target_os = "linux")]
pub use runner::spawn;

/// Maximum desktop capture, Xvfb RandR refresh, and AV1 encode framerate.
///
/// @limitKind published
/// @owner Apple ProMotion display refresh rate (iPad Pro M5 & MacBook Pro)
/// @unit frames per second
/// @scope capture loop pacing, Xvfb RandR dot clock, and AV1 timebase/level selection
/// @constraint protocol constant
/// @source https://developer.apple.com/documentation/quartzcore/optimizing-promotion-refresh-rates-for-iphone-13-pro-and-ipad-pro
/// @quote ProMotion displays dynamically refresh up to 120 Hz (8.33 ms frame budget)
/// @verified 2026-12-09
pub const FRAMERATE: u32 = 120;

/// Upper bound on persistent threads fanning out BGRX -> I420 conversion row bands.
///
/// @limitKind provisional
/// @owner voxl: src/video/mod.rs (`VideoConfig::new`)
/// @unit threads
/// @scope persistent worker pool (caller + workers) owned by `x11::Capturer`
/// @guards BGRX -> I420 conversion is memory-bandwidth bound (~31 MB per full 2064x2752 frame);
///   spawning 64 persistent workers on 64-core Graviton5 adds per-frame channel wake latency
///   for small dirty bands while 8 threads saturate DRAM bandwidth in ~0.5 ms full-frame
/// @measure sweep 4, 8, 16 conversion threads on metis-box via `voxl stats` convert p50/p99
/// @origin stepped up from 4 to 8 for 120 fps 8.33 ms frame budget (2026-12-09)
/// @recorded 2026-12-09
#[cfg(target_os = "linux")]
const MAX_CONVERT_THREADS: usize = 8;

/// Configuration for the Linux capture & encode pipeline.
#[cfg(target_os = "linux")]
#[derive(Clone)]
pub struct VideoConfig {
    pub display: String,
    pub cores: std::num::NonZeroUsize,
    pub convert_threads: usize,
}

#[cfg(target_os = "linux")]
impl VideoConfig {
    pub fn new(display: String, cores: std::num::NonZeroUsize) -> Self {
        Self {
            display,
            cores,
            convert_threads: cores.get().min(MAX_CONVERT_THREADS),
        }
    }
}
