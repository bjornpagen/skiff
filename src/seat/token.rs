//! Opaque branded token identifying one seated session.
//!
//! Minted exclusively by [`Desk`](super::Desk) so a displaced control reader holding a
//! stale token can never mutate, release inputs for, or evict a newer session.

use std::sync::atomic::{AtomicU64, Ordering};

/// Private session identity checked on every control-stream mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SeatToken(u64);

/// Monotonic mint for [`SeatToken`]s.
pub(crate) struct TokenMint(AtomicU64);

impl TokenMint {
    pub(crate) const fn new() -> Self {
        Self(AtomicU64::new(1))
    }

    pub(crate) fn next(&self) -> SeatToken {
        SeatToken(self.0.fetch_add(1, Ordering::Relaxed))
    }
}
