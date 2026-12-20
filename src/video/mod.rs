//! Damage-driven single-seat video pipeline: capture -> I420 -> AV1 -> lane spare buffer.
//!
//! No `Arenas` or intermediate frame copies: the encoder codes into one reusable AV1 buffer
//! and writes the varint-framed protobuf `Frame` directly into the seated lane's spare buffer.

pub mod capture;
#[cfg(any(target_os = "linux", test))]
pub mod cursor;
pub mod damage;
pub mod encode;
pub mod pacing;
pub mod runner;
pub mod stats;
#[cfg(test)]
mod tests;

pub use damage::{ActiveMap, Band, Damage, Pending};
pub use runner::spawn;

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("{0}")]
    Backend(#[from] crate::backend::BackendError),
    #[error("{0}")]
    Level(#[from] crate::av1::Unleveled),
    #[error("no {name} thread: {source}")]
    Spawn {
        name: &'static str,
        source: std::io::Error,
    },
    #[error("the capture loop's wait: {0}")]
    Wait(#[source] std::io::Error),
    #[error("encoder gone")]
    EncoderGone,
}

/// Maximum desktop capture, RandR/display refresh, and AV1 encode framerate.
///
/// @limitKind published
/// @owner Apple ProMotion display refresh rate (iPad Pro M5 & MacBook Pro)
/// @unit frames per second
/// @scope capture loop pacing, display mode refresh, and AV1 timebase/level selection
/// @constraint protocol constant
/// @source https://developer.apple.com/documentation/quartzcore/optimizing-promotion-refresh-rates-for-iphone-13-pro-and-ipad-pro
/// @quote ProMotion displays dynamically refresh up to 120 Hz (8.33 ms frame budget)
/// @verified 2026-12-09
pub const FRAMERATE: u32 = 120;

/// Upper bound on persistent threads fanning out BGRX -> I420 conversion row bands.
///
/// @limitKind provisional
/// @owner skiff: src/video/mod.rs (`VideoConfig::new`)
/// @unit threads
/// @scope persistent worker pool (caller + workers) owned by platform capturers
/// @guards BGRX -> I420 conversion is memory-bandwidth bound (~31 MB per full 2064x2752 frame);
///   spawning 64 persistent workers on 64-core hosts adds per-frame channel wake latency
///   for small dirty bands while 8 threads saturate DRAM bandwidth in ~0.5 ms full-frame
/// @measure sweep 4, 8, 16 conversion threads via `skiff stats` convert p50/p99
/// @origin stepped up from 4 to 8 for 120 fps 8.33 ms frame budget (2026-12-09)
/// @recorded 2026-12-09
const MAX_CONVERT_THREADS: usize = 8;

/// Platform-neutral configuration for the capture & encode pipeline.
#[derive(Clone)]
pub struct VideoConfig {
    pub cores: std::num::NonZeroUsize,
    pub convert_threads: usize,
}

impl VideoConfig {
    pub fn new(cores: std::num::NonZeroUsize) -> Self {
        Self {
            cores,
            convert_threads: cores.get().min(MAX_CONVERT_THREADS),
        }
    }
}
