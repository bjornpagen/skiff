//! Bounded jitter buffer for incoming 48 kHz mono microphone PCM frames.
//!
//! Absorbs network arrival jitter without allowing unbounded latency accumulation:
//! playback begins once [`PREFILL_SAMPLES`] have accumulated (40 ms), drops oldest
//! samples above [`MAX_QUEUED_SAMPLES`] (120 ms), and outputs silence on underrun.

use super::constants::MIC_MONO_SAMPLES;
use std::collections::VecDeque;

/// Samples required before transitioning from `Filling` to `Playing` (2 frames = 40 ms).
pub const PREFILL_SAMPLES: usize = 2 * MIC_MONO_SAMPLES;

/// Maximum buffered samples before dropping oldest audio (6 frames = 120 ms).
pub const MAX_QUEUED_SAMPLES: usize = 6 * MIC_MONO_SAMPLES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JitterPhase {
    Filling,
    Playing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JitterStats {
    pub dropped_samples: usize,
    pub underruns: usize,
}

/// Bounded PCM sample queue with prefill and overflow shedding.
#[derive(Debug)]
pub struct JitterBuffer {
    samples: VecDeque<i16>,
    phase: JitterPhase,
    stats: JitterStats,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterBuffer {
    pub fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(MAX_QUEUED_SAMPLES),
            phase: JitterPhase::Filling,
            stats: JitterStats::default(),
        }
    }

    pub fn phase(&self) -> JitterPhase {
        self.phase
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn stats(&self) -> JitterStats {
        self.stats
    }

    /// Appends decoded mono PCM samples, shedding the oldest samples if capacity exceeds
    /// [`MAX_QUEUED_SAMPLES`].
    pub fn push(&mut self, pcm: &[i16]) {
        self.samples.extend(pcm);
        let over = self.samples.len().saturating_sub(MAX_QUEUED_SAMPLES);
        if over > 0 {
            self.samples.drain(..over);
            self.stats.dropped_samples += over;
        }
    }

    /// Reads one output frame into `dst`. Returns `true` if audio samples were played or
    /// `false` if silence was emitted while filling or on full underrun.
    pub fn pop_frame(&mut self, dst: &mut [i16]) -> bool {
        if self.phase == JitterPhase::Filling && self.samples.len() >= PREFILL_SAMPLES {
            self.phase = JitterPhase::Playing;
        }
        dst.fill(0);
        match self.phase {
            JitterPhase::Filling => false,
            JitterPhase::Playing => {
                let n = self.samples.len().min(dst.len());
                for (out, sample) in dst.iter_mut().zip(self.samples.drain(..n)) {
                    *out = sample;
                }
                if n < dst.len() {
                    self.phase = JitterPhase::Filling;
                    self.stats.underruns += 1;
                }
                n > 0
            }
        }
    }

    /// Clears all buffered audio and resets to `Filling`, returning accumulated stats.
    pub fn reset(&mut self) -> JitterStats {
        let stats = self.stats;
        self.samples.clear();
        self.phase = JitterPhase::Filling;
        self.stats = JitterStats::default();
        stats
    }
}
