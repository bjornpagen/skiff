//! Single-viewer stream state machine (`Viewer`, `Part`, `Audience`, `Chain`).
//!
//! `Viewer` only exists when a lane is attached (`Link::Attached`). `Watch(holds)`
//! transitions from **all** states (including `Promised` and `Started`) to
//! `Watching(holds)` so decoder loss recovery never delivers a stale delta or reopens
//! the lane.

use crate::protocol::Holds;
use crate::session::link::Gate;

/// What the seated viewer currently holds of the video stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Viewer {
    /// Not watching; retains what its decoder last held.
    NotWatching(Holds),
    /// Watching, not yet in the active chain: the next open-gate capture decides whether
    /// it resumes with a delta (if holding `head`) or starts on a keyframe.
    Watching(Holds),
    /// A keyframe with version `>= min_version` (wrapping-aware) has been planned for this
    /// viewer and is in flight at the encoder.
    Promised(u32),
    /// Active in the delta chain through `through`.
    Started { through: u32 },
}

/// Returns `true` iff `version` is at least `min_version` in modular `u32` sequence order.
pub const fn version_at_least(version: u32, min_version: u32) -> bool {
    version.wrapping_sub(min_version) < (1u32 << 31)
}

/// Stream rebuild (resolution change): any watching viewer resets to `Watching(Nothing)`.
pub fn restarted(viewer: Viewer) -> Viewer {
    match viewer {
        Viewer::NotWatching(_) => Viewer::NotWatching(Holds::Nothing),
        Viewer::Watching(_) | Viewer::Promised(_) | Viewer::Started { .. } => {
            Viewer::Watching(Holds::Nothing)
        }
    }
}

/// New lane attached reporting `holds`: preserves watching vs not-watching, resets holds.
pub fn reattached(viewer: Viewer, holds: Holds) -> Viewer {
    match viewer {
        Viewer::NotWatching(_) => Viewer::NotWatching(holds),
        Viewer::Watching(_) | Viewer::Promised(_) | Viewer::Started { .. } => {
            Viewer::Watching(holds)
        }
    }
}

/// `Up::Watch(WatchState::Off)`: stops watching while keeping the latest frame version decoded/sent.
pub fn stopped(viewer: Viewer) -> Viewer {
    match viewer {
        Viewer::Started { through } => Viewer::NotWatching(Holds::Through(through)),
        Viewer::NotWatching(holds) | Viewer::Watching(holds) => Viewer::NotWatching(holds),
        Viewer::Promised(_) => Viewer::NotWatching(Holds::Nothing),
    }
}

/// `Up::Watch(WatchState::Watching(holds))`: transitions from **every** state (including `Promised`
/// and `Started`) to `Watching(holds)`.
///
/// If an encode job was in flight while `Viewer` was `Promised(v0)` and `Watch(Holds::Nothing)`
/// arrives mid-encode (even if a second keyframe `v1` is immediately planned under 2-slot
/// pipelining, moving `Viewer` to `Promised(v1)`), when the stale `v0` encode completes it
/// fails `version_at_least(v0, v1)` and never delivers or advances to `Started`.
pub fn watching(_viewer: Viewer, holds: Holds) -> Viewer {
    Viewer::Watching(holds)
}

/// The seated viewer's participation in one planned capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Gate open and holds chain head: receives this delta (or keyframe).
    Sent,
    /// Gate open and does not hold chain head: promised a keyframe.
    Starts,
    /// Gate shut or not watching: skipped.
    Skipped,
}

/// Pure transition for planning one capture against `gate`, current chain `head`, and the
/// next frame version to be assigned when `head` is `None`.
pub fn planned_at(
    viewer: Viewer,
    gate: Gate,
    head: Option<u32>,
    next_version: u32,
) -> (Part, Viewer) {
    match (viewer, gate) {
        (viewer @ (Viewer::Started { .. } | Viewer::Promised(_)), Gate::Open) => {
            (Part::Sent, viewer)
        }
        (Viewer::Watching(Holds::Through(through)), Gate::Open) if Some(through) == head => {
            (Part::Sent, Viewer::Started { through })
        }
        (Viewer::Watching(Holds::Through(_) | Holds::Nothing), Gate::Open) => {
            let min_version = head.map_or(next_version, |h| h.wrapping_add(1));
            (Part::Starts, Viewer::Promised(min_version))
        }
        (Viewer::Started { through }, Gate::Late) => {
            (Part::Skipped, Viewer::Watching(Holds::Through(through)))
        }
        (Viewer::Promised(_), Gate::Late) => (Part::Skipped, Viewer::Watching(Holds::Nothing)),
        (viewer @ Viewer::Watching(_), Gate::Late)
        | (viewer @ Viewer::NotWatching(_), Gate::Open | Gate::Late) => (Part::Skipped, viewer),
    }
}

/// Pure transition for planning one capture against `gate` and current chain `head`.
pub fn planned(viewer: Viewer, gate: Gate, head: Option<u32>) -> (Part, Viewer) {
    planned_at(viewer, gate, head, 0)
}

/// What a capture right now would be for, given the single seated viewer (if any).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Audience {
    /// No seated watching viewer has an open gate.
    Nobody,
    /// Seated viewer holds the chain head: encode delta if damaged.
    Chain,
    /// Seated viewer needs a keyframe regardless of damage.
    Starting,
}

impl Audience {
    /// Maps a single viewer look to an [`Audience`].
    pub fn of(seen: Option<(Viewer, Gate)>, head: Option<u32>) -> Audience {
        let Some((viewer, gate)) = seen else {
            return Audience::Nobody;
        };
        match planned(viewer, gate, head).0 {
            Part::Skipped => Audience::Nobody,
            Part::Sent => Audience::Chain,
            Part::Starts => Audience::Starting,
        }
    }
}

/// Tracks the newest planned frame version for the current encoder stream.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chain {
    pub head: Option<u32>,
}

impl Chain {
    pub fn audience(&self, seen: Option<(Viewer, Gate)>) -> Audience {
        Audience::of(seen, self.head)
    }

    /// Names the next planned frame on this chain and advances `head`.
    pub fn name(&mut self, version: u32) -> u32 {
        self.head = Some(version);
        version
    }
}
