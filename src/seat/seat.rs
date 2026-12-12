//! Single-seat invariant: at most one session holds the desktop at any instant.

use super::session::Session;
use super::token::SeatToken;
use crate::protocol::SurfaceShow;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Maximum queued surface opens retained while the seat is empty (matches the iPad's
/// `SurfaceState.maxPages` recent-page bound).
pub const MAX_PENDING_SURFACES: usize = 8;

/// Lifetime of a queued surface open while the seat is empty, matching `device-gate`'s
/// 24-hour capability token lifetime.
pub const PENDING_SURFACE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingSurface {
    show: SurfaceShow,
    queued_at: Instant,
}

/// Bounded, deduplicated FIFO inbox of `SurfaceShow` opens waiting for a viewer to join.
///
/// Lives exclusively inside [`Seat::Empty`], making it unrepresentable for pending surfaces
/// to remain stranded while a viewer is seated.
#[derive(Clone, Debug, Default)]
pub struct PendingSurfaces {
    entries: VecDeque<PendingSurface>,
}

impl PendingSurfaces {
    pub fn new() -> Self {
        Self::default()
    }

    fn prune_expired(&mut self, now: Instant) {
        self.entries
            .retain(|entry| now.saturating_duration_since(entry.queued_at) < PENDING_SURFACE_TTL);
    }

    /// Queues `show` in chronological order, deduplicating by URL (refreshing position,
    /// timestamp, and origin/reply metadata) and evicting the oldest entry past
    /// [`MAX_PENDING_SURFACES`]. Returns the live queue length after insertion.
    pub fn push(&mut self, show: SurfaceShow, now: Instant) -> usize {
        self.prune_expired(now);
        self.entries.retain(|entry| entry.show.url() != show.url());
        if self.entries.len() == MAX_PENDING_SURFACES {
            self.entries.pop_front();
        }
        self.entries.push_back(PendingSurface {
            show,
            queued_at: now,
        });
        self.entries.len()
    }

    /// Clears all queued surfaces, returning how many non-expired entries were removed.
    pub fn clear(&mut self, now: Instant) -> usize {
        self.prune_expired(now);
        let cleared = self.entries.len();
        self.entries.clear();
        cleared
    }

    /// Drains all non-expired surfaces in FIFO order (oldest first, newest last) so the
    /// viewer focuses the most recent brief while retaining older waiting briefs behind it.
    pub fn drain_live(mut self, now: Instant) -> impl Iterator<Item = SurfaceShow> {
        self.prune_expired(now);
        self.entries.into_iter().map(|entry| entry.show)
    }

    /// Count of currently non-expired queued surfaces.
    pub fn live_len(&self, now: Instant) -> usize {
        self.entries
            .iter()
            .filter(|entry| now.saturating_duration_since(entry.queued_at) < PENDING_SURFACE_TTL)
            .count()
    }
}

/// The daemon's one seat: empty (with its bounded pending-surface inbox), or occupied by one
/// [`Session`].
pub enum Seat {
    Empty(PendingSurfaces),
    Taken(Box<Session>),
}

impl Seat {
    /// Borrows the seated session only if its token matches `token`.
    pub fn matching(&mut self, token: SeatToken) -> Option<&mut Session> {
        match self {
            Seat::Taken(s) if s.token == token => Some(s),
            Seat::Taken(_) | Seat::Empty(_) => None,
        }
    }

    /// Takes the seated session out of the seat only if its token matches `token`.
    pub fn take_matching(&mut self, token: SeatToken) -> Option<Session> {
        match self {
            Seat::Taken(s) if s.token == token => {
                match std::mem::replace(self, Seat::Empty(PendingSurfaces::new())) {
                    Seat::Taken(s) => Some(*s),
                    Seat::Empty(_) => None,
                }
            }
            Seat::Taken(_) | Seat::Empty(_) => None,
        }
    }
}
