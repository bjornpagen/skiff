//! Row-band screen damage tracking for incremental BGRX -> I420 conversion.

use std::time::Instant;

/// Half-open row interval `y0..y1` of the desktop framebuffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub y0: u32,
    pub y1: u32,
}

/// Accumulated dirty rows since the last capture take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Damage {
    None,
    Rows { first: Instant, y0: u32, y1: u32 },
}

impl Damage {
    /// Records damage on rows `top..bot` at `now`.
    pub fn add(&mut self, top: u32, bot: u32, now: Instant) {
        *self = match *self {
            Damage::Rows { first, y0, y1 } => Damage::Rows {
                first,
                y0: y0.min(top),
                y1: y1.max(bot),
            },
            Damage::None => Damage::Rows {
                first: now,
                y0: top,
                y1: bot,
            },
        };
    }

    /// Timestamp of the earliest dirty row since the last take, if any.
    pub fn first(&self) -> Option<Instant> {
        match *self {
            Damage::Rows { first, .. } => Some(first),
            Damage::None => None,
        }
    }

    /// Consumes accumulated damage, widening to even 4:2:0 row boundaries within `0..height`.
    pub fn take(&mut self, height: u32) -> Option<Band> {
        match std::mem::replace(self, Damage::None) {
            Damage::Rows { y0, y1, .. } => Some(Band {
                y0: y0 & !1,
                y1: ((y1 + 1) & !1).min(height),
            }),
            Damage::None => None,
        }
    }
}
