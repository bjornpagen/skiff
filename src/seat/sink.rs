//! Bounded control-stream output sink (`ControlSink` / `ControlReceiver`).
//!
//! Prevents a stalled half-open viewer socket from exhausting daemon memory:
//! - Discrete control messages (`Open`, `LaneAttached`, `OpenTarget`, `AudioStatus`, `MicStatus`,
//!   `Ended`) use a bounded queue whose overflow closes the stalled session.
//! - Cursor updates coalesce in a single `latest_cursor` slot.
//! - Clipboard selection updates coalesce in a single `latest_selection` slot.
//! - Desktop audio packets use a tiny bounded ring (dropping oldest on overflow so audio
//!   never stalls the control stream or accumulates lag).
//! - Closing with `Down::Ended` drains queued discrete messages (including `Ended`) before
//!   returning `None` so the writer flushes `Ended::Displaced` / `Ended::Refused` cleanly.

use crate::protocol::{AudioPacket, Cursor, Down, Selection};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::Notify;

/// Maximum discrete control messages queued before a stalled viewer is disconnected.
pub const MAX_DISCRETE: usize = 64;

/// Maximum 10 ms desktop audio packets queued on the control stream before dropping oldest.
pub const MAX_AUDIO_PACKETS: usize = 8;

/// Maximum consecutive audio packets emitted before yielding to pending cursor/selection slots.
pub const MAX_AUDIO_STREAK: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SinkState {
    Open,
    Closing,
    Overflowed,
}

struct Inner {
    discrete: VecDeque<Down>,
    cursor: Option<Cursor>,
    selection: Option<Selection>,
    audio: VecDeque<AudioPacket>,
    state: SinkState,
}

struct Shared {
    inner: Mutex<Inner>,
    notify: Notify,
}

/// Synchronous producer handle owned by [`Session`](super::Session).
#[derive(Clone)]
pub struct ControlSink {
    shared: Arc<Shared>,
}

/// Async consumer handle owned by the session's control writer task.
pub struct ControlReceiver {
    shared: Arc<Shared>,
    audio_streak: u8,
    yield_selection_next: bool,
}

/// Creates a paired bounded [`ControlSink`] and [`ControlReceiver`].
pub fn channel() -> (ControlSink, ControlReceiver) {
    let shared = Arc::new(Shared {
        inner: Mutex::new(Inner {
            discrete: VecDeque::with_capacity(16),
            cursor: None,
            selection: None,
            audio: VecDeque::with_capacity(MAX_AUDIO_PACKETS),
            state: SinkState::Open,
        }),
        notify: Notify::new(),
    });
    (
        ControlSink {
            shared: shared.clone(),
        },
        ControlReceiver {
            shared,
            audio_streak: 0,
            yield_selection_next: false,
        },
    )
}

impl ControlSink {
    /// Enqueues a [`Down`] message according to its bounded slot/queue policy.
    ///
    /// Returns `false` if the sink is already closed or overflowed.
    pub fn send(&self, msg: Down) -> bool {
        let mut g = self.shared.inner.lock();
        if g.state != SinkState::Open {
            return false;
        }
        match msg {
            Down::Cursor(c) => {
                g.cursor = Some(c);
            }
            Down::Selection(s) => {
                g.selection = Some(s);
            }
            Down::Audio(pkt) => {
                if g.audio.len() >= MAX_AUDIO_PACKETS {
                    g.audio.pop_front();
                }
                g.audio.push_back(pkt);
            }
            other @ (Down::Open(_)
            | Down::LaneAttached
            | Down::OpenTarget(_)
            | Down::Ended(_)
            | Down::AudioStatus(_)
            | Down::MicStatus(_)) => {
                if g.discrete.len() >= MAX_DISCRETE {
                    g.state = SinkState::Overflowed;
                    drop(g);
                    self.shared.notify.notify_one();
                    return false;
                }
                g.discrete.push_back(other);
            }
        }
        drop(g);
        self.shared.notify.notify_one();
        true
    }

    /// Enqueues a final `Down::Ended` (always making room if discrete queue was full) and
    /// closes the sink so the writer flushes it and terminates cleanly.
    pub fn close_with(&self, msg: Down) {
        let mut g = self.shared.inner.lock();
        if g.state != SinkState::Open {
            return;
        }
        if g.discrete.len() >= MAX_DISCRETE {
            g.discrete.pop_front();
        }
        g.discrete.push_back(msg);
        g.state = SinkState::Closing;
        drop(g);
        self.shared.notify.notify_one();
    }

    /// Marks the sink closed so the writer drains any remaining discrete messages and exits.
    pub fn close(&self) {
        let mut g = self.shared.inner.lock();
        if g.state == SinkState::Open {
            g.state = SinkState::Closing;
        }
        drop(g);
        self.shared.notify.notify_one();
    }

    #[cfg(test)]
    pub fn is_overflowed(&self) -> bool {
        self.shared.inner.lock().state == SinkState::Overflowed
    }
}

impl ControlReceiver {
    /// Pops the next outbound message in priority order (discrete control -> audio with fair
    /// yielding to cursor/selection after at most [`MAX_AUDIO_STREAK`] consecutive packets ->
    /// cursor -> selection), or waits until one arrives or the sink closes.
    pub async fn recv(&mut self) -> Option<Down> {
        loop {
            let notified = self.shared.notify.notified();
            {
                let mut g = self.shared.inner.lock();
                if g.state == SinkState::Overflowed {
                    return None;
                }
                if let Some(msg) = g.discrete.pop_front() {
                    return Some(msg);
                }
                if g.state == SinkState::Closing {
                    return None;
                }
                if self.audio_streak >= MAX_AUDIO_STREAK
                    && (g.cursor.is_some() || g.selection.is_some())
                {
                    self.audio_streak = 0;
                    let prefer_selection = self.yield_selection_next;
                    self.yield_selection_next = !self.yield_selection_next;
                    if prefer_selection {
                        if let Some(s) = g.selection.take() {
                            return Some(Down::Selection(s));
                        }
                        if let Some(c) = g.cursor.take() {
                            return Some(Down::Cursor(c));
                        }
                    } else {
                        if let Some(c) = g.cursor.take() {
                            return Some(Down::Cursor(c));
                        }
                        if let Some(s) = g.selection.take() {
                            return Some(Down::Selection(s));
                        }
                    }
                }
                if let Some(pkt) = g.audio.pop_front() {
                    self.audio_streak = self.audio_streak.saturating_add(1);
                    return Some(Down::Audio(pkt));
                }
                self.audio_streak = 0;
                if let Some(c) = g.cursor.take() {
                    return Some(Down::Cursor(c));
                }
                if let Some(s) = g.selection.take() {
                    return Some(Down::Selection(s));
                }
            }
            notified.await;
        }
    }
}
