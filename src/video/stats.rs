//! Pipeline latency recording and `pipe_us` conversion.

#[cfg(target_os = "linux")]
use super::pacing::Waited;
#[cfg(target_os = "linux")]
use crate::seat::Stats;
#[cfg(target_os = "linux")]
use std::sync::atomic::Ordering;
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::Instant;

/// Converts pipeline duration to saturated `u32` microseconds (`Frame.pipe_us`).
pub fn pipe_us(elapsed: Duration) -> u32 {
    u32::try_from(elapsed.as_micros()).unwrap_or(u32::MAX)
}

#[cfg(target_os = "linux")]
pub fn counted(stats: &Stats, waited: Waited, [began, grabbed, converted]: [Instant; 3]) {
    stats.gate_wait.took(waited.gate);
    stats
        .capture_wait
        .took(began.saturating_duration_since(waited.origin));
    stats.grab.took(grabbed.saturating_duration_since(began));
    stats
        .convert
        .took(converted.saturating_duration_since(grabbed));
    stats.captured.fetch_add(1, Ordering::Relaxed);
}
