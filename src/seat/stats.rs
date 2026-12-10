//! Pipeline statistics reported by `skiff stats`.

use crate::histogram::{ByOctave, Histogram, Sizes};
use crate::protocol::Coding;
use crate::session::link::Taken;
use std::sync::atomic::AtomicU64;

/// Cumulative pipeline counts and step latency histograms since daemon startup.
#[derive(Default)]
pub struct Stats {
    pub captured: AtomicU64,
    pub encoded: AtomicU64,
    pub bytes: AtomicU64,
    pub keyframes: AtomicU64,
    pub update_bytes: UpdateBytes,
    pub gate_wait: Histogram,
    pub capture_wait: Histogram,
    pub grab: Histogram,
    pub convert: Histogram,
    pub encode: Histogram,
    pub send: Histogram,
    pub took: Tooks,
}

/// Delivery latency distributions from lane send to `Up::Took` arrival.
///
/// Video-only: audio travels on the control stream, never behind the video gate.
#[derive(Default)]
pub struct Tooks {
    pub video: Histogram,
    pub key: Histogram,
    pub delta: ByOctave,
}

impl Tooks {
    pub fn took(&self, taken: Taken) {
        self.video.took(taken.time);
        match taken.coding {
            Coding::Key => self.key.took(taken.time),
            Coding::Delta => self.delta.took(taken.bytes, taken.time),
        }
    }
}

/// Encoded video update size distributions split by [`Coding`].
#[derive(Default)]
pub struct UpdateBytes {
    pub key: Sizes,
    pub delta: Sizes,
}

impl UpdateBytes {
    pub fn size(&self, coding: Coding, bytes: u64) {
        match coding {
            Coding::Key => self.key.size(bytes),
            Coding::Delta => self.delta.size(bytes),
        }
    }
}
