//! Single-seat video link state (`Link::Unattached | Link::Attached`).
//!
//! By construction a [`Viewer`] exists **only** when a [`Lane`] is attached.

use super::viewer::{planned, reattached, restarted, stopped, watching, Part, Viewer};
use crate::event::Switch;
use crate::protocol::{Coding, Holds};
use crate::session::link::{Gate, Taken};
use crate::session::sender::{Lane, Writer};
use std::time::Instant;

/// Video attachment state of the seated session.
pub enum Link {
    /// Control stream open, no video lane currently attached.
    Unattached { watching: Switch },
    /// Video lane attached alongside its stream [`Viewer`] state.
    Attached { lane: Lane, viewer: Viewer },
}

impl Link {
    pub fn new() -> Self {
        Self::Unattached {
            watching: Switch::Off,
        }
    }

    /// Attaches a fresh lane carrying `holds`, replacing any previous lane (which drops and
    /// wakes its writer to exit).
    pub fn attach(&mut self, holds: Holds) -> Writer {
        let (lane, writer) = Lane::new();
        let next_viewer = match self {
            Link::Unattached {
                watching: Switch::On,
            } => Viewer::Watching(holds),
            Link::Unattached {
                watching: Switch::Off,
            } => Viewer::NotWatching(holds),
            Link::Attached { viewer, .. } => reattached(*viewer, holds),
        };
        *self = Link::Attached {
            lane,
            viewer: next_viewer,
        };
        writer
    }

    /// `Up::Watch(holds)`: transitions from ALL viewer states to `Watching(holds)`.
    pub fn watch(&mut self, holds: Holds) {
        match self {
            Link::Unattached { watching } => *watching = Switch::On,
            Link::Attached { viewer, .. } => *viewer = watching(*viewer, holds),
        }
    }

    /// `Up::Unwatch`: stops watching while retaining held version.
    pub fn unwatch(&mut self) {
        match self {
            Link::Unattached { watching } => *watching = Switch::Off,
            Link::Attached { viewer, .. } => *viewer = stopped(*viewer),
        }
    }

    /// Stream rebuilt (resolution changed): resets viewer to `Watching(Nothing)` / `NotWatching(Nothing)`.
    pub fn restart(&mut self) {
        match self {
            Link::Unattached { .. } => {}
            Link::Attached { viewer, .. } => *viewer = restarted(*viewer),
        }
    }

    /// Marks the lane matching `writer` as lost, returning to `Unattached` while preserving
    /// whether the viewer was watching.
    pub fn lost(&mut self, writer: &Writer) {
        let is_current = match self {
            Link::Attached { lane, .. } => lane.writer_matches(writer),
            Link::Unattached { .. } => false,
        };
        if !is_current {
            return;
        }
        let was_watching = match self {
            Link::Attached {
                viewer: Viewer::NotWatching(_),
                ..
            } => Switch::Off,
            Link::Attached { .. } => Switch::On,
            Link::Unattached { watching } => *watching,
        };
        *self = Link::Unattached {
            watching: was_watching,
        };
    }

    /// One capture-loop look at the seated viewer (if watching and attached).
    pub fn look(&self, now: Instant) -> Option<(Viewer, Gate)> {
        match self {
            Link::Unattached { .. } => None,
            Link::Attached { lane, viewer } => match *viewer {
                Viewer::NotWatching(_) => None,
                v @ (Viewer::Watching(_) | Viewer::Promised | Viewer::Started { .. }) => {
                    Some((v, lane.gate(now)))
                }
            },
        }
    }

    /// Applies one capture-loop plan decision against `gate` and current chain `head`.
    pub fn plan(&mut self, gate: Gate, head: Option<u32>) -> Part {
        match self {
            Link::Unattached { .. } => Part::Skipped,
            Link::Attached { viewer, .. } => {
                let (part, next) = planned(*viewer, gate, head);
                *viewer = next;
                part
            }
        }
    }

    /// Delivers a coded AV1 frame directly into the attached lane's spare buffer.
    ///
    /// Returns `Some(encoded_frame_bytes)` if delivered, or `None` if the viewer is no
    /// longer in a state that accepts this frame (e.g., `Watch(Holds::Nothing)` arrived
    /// while `Promised`, cancelling delivery of the stale frame!).
    pub fn deliver_frame(
        &mut self,
        version: u32,
        coding: Coding,
        pipe_us: u32,
        av1: &[u8],
        was_key_for_seat: bool,
        now: Instant,
    ) -> Option<usize> {
        let Link::Attached { lane, viewer } = self else {
            return None;
        };
        if was_key_for_seat && *viewer == Viewer::Promised {
            *viewer = Viewer::Started { through: version };
        }
        match viewer {
            Viewer::Started { through } => {
                *through = version;
                let written = lane.push_video(version, coding, pipe_us, av1, now);
                Some(written)
            }
            Viewer::NotWatching(_) | Viewer::Watching(_) | Viewer::Promised => None,
        }
    }

    /// Handles `Up::Took(version)` on the attached lane (never modifies `Viewer`).
    pub fn took(&mut self, version: u32, now: Instant, on_taken: impl FnMut(Taken)) {
        if let Link::Attached { lane, .. } = self {
            lane.took(version, now, on_taken);
        }
    }

    /// Borrows the attached lane mutably if it belongs to `writer`.
    pub fn lane_for_writer(&mut self, writer: &Writer) -> Option<&mut Lane> {
        match self {
            Link::Attached { lane, .. } if lane.writer_matches(writer) => Some(lane),
            Link::Attached { .. } | Link::Unattached { .. } => None,
        }
    }

    #[cfg(test)]
    pub fn viewer(&self) -> Option<Viewer> {
        match self {
            Link::Attached { viewer, .. } => Some(*viewer),
            Link::Unattached { .. } => None,
        }
    }

    #[cfg(test)]
    pub fn lane_mut(&mut self) -> Option<&mut Lane> {
        match self {
            Link::Attached { lane, .. } => Some(lane),
            Link::Unattached { .. } => None,
        }
    }

    /// JSON representation for `voxl stats`.
    pub fn stats(&self, now: Instant) -> serde_json::Value {
        match self {
            Link::Unattached { watching } => serde_json::json!({
                "state": "unattached",
                "watching": *watching == Switch::On,
            }),
            Link::Attached { lane, viewer } => {
                let viewer_str = match viewer {
                    Viewer::NotWatching(Holds::Nothing) => "not_watching",
                    Viewer::NotWatching(Holds::Through(_)) => "not_watching_holding",
                    Viewer::Watching(Holds::Nothing) => "watching",
                    Viewer::Watching(Holds::Through(_)) => "watching_holding",
                    Viewer::Promised => "promised",
                    Viewer::Started { .. } => "started",
                };
                serde_json::json!({
                    "state": "attached",
                    "viewer": viewer_str,
                    "lane": lane.stats(now),
                })
            }
        }
    }
}

impl Default for Link {
    fn default() -> Self {
        Self::new()
    }
}
