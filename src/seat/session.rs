//! The one seated session (`Session`) and its race-free displacement/close transitions.

use super::link::Link;
use super::sink::ControlSink;
use super::token::SeatToken;
use crate::protocol::{AudioWish, Capability, Down, Ended, Failure, MicWish};
use std::time::Instant;
use tokio::sync::oneshot;

/// Active session holding the daemon's single seat.
pub struct Session {
    pub token: SeatToken,
    pub control: ControlSink,
    /// Dropped on displacement to stop the old control reader immediately without aborting
    /// the old control writer (which flushes `Down::Ended(Displaced)` before closing).
    pub cancel: oneshot::Sender<()>,
    pub capability: Capability,
    pub link: Link,
    pub audio: AudioWish,
    pub mic: MicWish,
}

impl Session {
    pub fn new(
        token: SeatToken,
        control: ControlSink,
        cancel: oneshot::Sender<()>,
        capability: Capability,
    ) -> Self {
        Self {
            token,
            control,
            cancel,
            capability,
            link: Link::new(),
            audio: AudioWish::Off,
            mic: MicWish::Off,
        }
    }

    /// Displaces this session: enqueues `Down::Ended(Displaced)`, closes `control` so the
    /// writer flushes and exits cleanly, and drops `cancel` so the old reader stops at once.
    pub fn displace(self) {
        self.control.close_with(Down::Ended(Ended::Displaced));
        drop(self.cancel);
    }

    /// Refuses this session: enqueues `Down::Ended(Refused(detail))`, closes `control` so
    /// the writer flushes and exits cleanly, and drops `cancel`.
    pub fn refuse(self, detail: Failure) {
        self.control.close_with(Down::Ended(Ended::Refused(detail)));
        drop(self.cancel);
    }

    /// Clean disconnect: closes `control` and drops `cancel`.
    pub fn close(self) {
        self.control.close();
        drop(self.cancel);
    }

    pub fn stats(&self, now: Instant) -> serde_json::Value {
        serde_json::json!({
            "audio": self.audio == AudioWish::On,
            "mic": self.mic == MicWish::On,
            "link": self.link.stats(now),
        })
    }
}
