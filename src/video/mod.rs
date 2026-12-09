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
pub use damage::{Band, Damage};
#[cfg(target_os = "linux")]
pub use runner::spawn;

/// Maximum desktop capture and encode framerate.
pub const FRAMERATE: u32 = 60;

#[cfg(target_os = "linux")]
const CONVERT_THREADS: usize = 4;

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
            convert_threads: CONVERT_THREADS,
        }
    }
}
