//! Single-seat video link state (`Link::Unattached | Link::Attached`).
//!
//! By construction a [`Viewer`] exists **only** when a [`Lane`] is attached.

use super::resize::Progress;
use super::viewer::{
    planned_at, reattached, restarted, stopped, version_at_least, watching, Part, Viewer,
};
use crate::event::Switch;
use crate::protocol::{Coding, Holds};
use crate::session::link::{Gate, Taken};
use crate::session::sender::{Lane, Writer};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;

/// Owned reference to the active [`Lane`] that wakes its writer task immediately when
/// detached, displaced, or closed (even if a writer briefly holds a cloned `Arc`).
pub(crate) struct OwnedLane(Arc<Mutex<Lane>>);

impl Drop for OwnedLane {
    fn drop(&mut self) {
        let mut lane = self.0.lock();
        lane.stop_resize("lane_closed");
        lane.notify_writer();
        if log::log_enabled!(log::Level::Info) {
            let stats = lane.stats(Instant::now());
            drop(lane);
            log::info!(
                "lane detached gate={:?} queued_frames={} queued_wire_bytes={} awaiting_took_frames={} superseded_frames={}",
                stats.gate, stats.queued_frames, stats.queued_wire_bytes, stats.awaiting_took_frames, stats.superseded_frames
            );
        }
    }
}

/// Video attachment state of the seated session.
pub enum Link {
    /// Control stream open, no video lane currently attached.
    Unattached { watching: Switch },
    /// Video lane attached alongside its stream [`Viewer`] state.
    Attached { lane: OwnedLane, viewer: Viewer },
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
            lane: OwnedLane(Arc::new(Mutex::new(lane))),
            viewer: next_viewer,
        };
        writer
    }

    /// `Up::Watch(WatchState::Watching(holds))`: transitions from ALL viewer states to `Watching(holds)`.
    pub fn watch(&mut self, holds: Holds) {
        match self {
            Link::Unattached { watching } => *watching = Switch::On,
            Link::Attached { viewer, .. } => *viewer = watching(*viewer, holds),
        }
    }

    /// `Up::Watch(WatchState::Off)`: stops watching while retaining held version.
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
            Link::Attached { lane, viewer } => {
                lane.0.lock().restart();
                *viewer = restarted(*viewer);
            }
        }
    }

    /// Marks the lane matching `writer` as lost, returning to `Unattached` while preserving
    /// whether the viewer was watching.
    pub fn lost(&mut self, writer: &Writer) {
        let is_current = match self {
            Link::Attached { lane, .. } => lane.0.lock().writer_matches(writer),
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

    pub(super) fn stop_resize(&mut self, reason: &'static str) {
        if let Self::Attached { lane, .. } = self {
            lane.0.lock().stop_resize(reason);
        }
    }

    /// One capture-loop look at the seated viewer (if watching and attached).
    pub fn look(&self, now: Instant) -> Option<(Viewer, Gate)> {
        match self {
            Link::Unattached { .. } => None,
            Link::Attached { lane, viewer } => match *viewer {
                Viewer::NotWatching(_) => None,
                v @ (Viewer::Watching(_) | Viewer::Promised(_) | Viewer::Started { .. }) => {
                    Some((v, lane.0.lock().gate(now)))
                }
            },
        }
    }

    /// Applies one capture-loop plan decision against `gate`, current chain `head`, and `next_version`.
    pub fn plan(&mut self, gate: Gate, head: Option<u32>, next_version: u32) -> Part {
        match self {
            Link::Unattached { .. } => Part::Skipped,
            Link::Attached { viewer, .. } => {
                let (part, next) = planned_at(*viewer, gate, head, next_version);
                *viewer = next;
                part
            }
        }
    }

    /// Returns a cloned handle to the attached lane if the viewer is currently eligible to
    /// receive `(version, was_key_for_seat)`.
    pub fn target_lane_for_frame(
        &self,
        version: u32,
        was_key_for_seat: bool,
    ) -> Option<Arc<Mutex<Lane>>> {
        let Link::Attached { lane, viewer } = self else {
            return None;
        };
        if Self::viewer_accepts(*viewer, version, was_key_for_seat) {
            Some(lane.0.clone())
        } else {
            None
        }
    }

    /// Commits a pre-encoded framed AV1 buffer to `expected_lane` if it is still attached and
    /// the viewer still accepts `(version, was_key_for_seat)`. Returns `Err(buf)` if delivery
    /// was cancelled while encoding outside the seat lock.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_encoded_frame(
        &mut self,
        resize: &mut Progress,
        expected_lane: &Arc<Mutex<Lane>>,
        version: u32,
        coding: Coding,
        body_len: usize,
        buf: Vec<u8>,
        was_key_for_seat: bool,
        now: Instant,
    ) -> Result<usize, Vec<u8>> {
        let Link::Attached { lane, viewer } = self else {
            return Err(buf);
        };
        if !Arc::ptr_eq(&lane.0, expected_lane)
            || !Self::viewer_accepts(*viewer, version, was_key_for_seat)
        {
            return Err(buf);
        }
        *viewer = Viewer::Started { through: version };
        lane.0
            .lock()
            .push_encoded(version, coding, body_len, buf, now, resize);
        Ok(body_len)
    }

    const fn viewer_accepts(viewer: Viewer, version: u32, was_key_for_seat: bool) -> bool {
        match viewer {
            Viewer::Started { .. } => true,
            Viewer::Promised(min_version) => {
                was_key_for_seat && version_at_least(version, min_version)
            }
            Viewer::NotWatching(_) | Viewer::Watching(_) => false,
        }
    }

    /// Handles `Up::Took(version)` on the attached lane (never modifies `Viewer`).
    pub fn took(&mut self, version: u32, now: Instant, on_taken: impl FnMut(Taken)) {
        if let Link::Attached { lane, .. } = self {
            lane.0.lock().took(version, now, on_taken);
        }
    }

    /// Clones the attached lane handle if it belongs to `writer` (so socket writes never hold
    /// `Desk::seat`).
    pub fn lane_for_writer(&self, writer: &Writer) -> Option<Arc<Mutex<Lane>>> {
        match self {
            Link::Attached { lane, .. } if lane.0.lock().writer_matches(writer) => {
                Some(lane.0.clone())
            }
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
    pub fn lane_arc(&self) -> Option<Arc<Mutex<Lane>>> {
        match self {
            Link::Attached { lane, .. } => Some(lane.0.clone()),
            Link::Unattached { .. } => None,
        }
    }

    /// JSON representation for `skiff stats`.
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
                    Viewer::Promised(_) => "promised",
                    Viewer::Started { .. } => "started",
                };
                serde_json::json!({
                    "state": "attached",
                    "viewer": viewer_str,
                    "lane": lane.0.lock().stats(now),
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
