//! Pipeline latency recording and `pipe_us` conversion.

use super::pacing::Waited;
use crate::seat::Stats;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Converts pipeline duration to saturated `u32` microseconds (`Frame.pipe_us`).
pub fn pipe_us(elapsed: Duration) -> u32 {
    u32::try_from(elapsed.as_micros()).unwrap_or(u32::MAX)
}

pub fn counted(stats: &Stats, waited: Waited, [began, converted]: [Instant; 2]) {
    stats.gate_wait.took(waited.gate);
    stats
        .capture_wait
        .took(began.saturating_duration_since(waited.origin));
    stats.grab.took(Duration::ZERO);
    stats
        .convert
        .took(converted.saturating_duration_since(began));
    stats.captured.fetch_add(1, Ordering::Relaxed);
}
