//! Media producer & query hooks on [`Desk`] (video, cursor, clipboard, audio, stats).

use super::desk::Desk;
use super::seat::Seat;
use super::token::SeatToken;
use super::viewer::{Part, Viewer};
use crate::audio::AudioSink;
use crate::backend::DesktopSink;
use crate::protocol::{
    AudioPacket, AudioStatus, Coding, Cursor, Down, OpenTarget, Selection, StreamWish,
    SurfaceAction, Told,
};
use crate::session::link::Gate;
use crate::session::sender::encode_framed_video;
#[cfg(test)]
use crate::session::sender::Lane;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Result of delivering an [`OpenTarget`] through [`Desk`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenDelivery {
    /// Delivered immediately to the currently seated viewer.
    Seated,
    /// Held in [`Seat::Empty`]'s pending-surface inbox for automatic delivery on next join.
    Queued { pending: usize },
    /// Cleared live queued surfaces from [`Seat::Empty`]'s pending-surface inbox.
    ClearedPending { cleared: usize },
    /// Neither delivered nor queued (external link while empty, dismiss with nothing queued, or
    /// seated viewer's control sink already closed/overflowed).
    Nobody,
}

impl OpenDelivery {
    /// Projects into wire-level [`Told`] without changing `proto/skiff.proto`.
    pub fn into_told(self) -> Told {
        match self {
            OpenDelivery::Seated
            | OpenDelivery::Queued { .. }
            | OpenDelivery::ClearedPending { .. } => Told::Viewer,
            OpenDelivery::Nobody => Told::Nobody,
        }
    }
}

impl Desk {
    /// One capture-loop look at the seated viewer (zero allocations).
    pub fn look(&self) -> Option<(Viewer, Gate)> {
        let seat = self.seat.lock();
        match &*seat {
            Seat::Empty(_) => None,
            Seat::Taken(s) => s.link.look(Instant::now()),
        }
    }

    /// Plans the seated viewer's part in a capture.
    pub fn plan(&self, gate: Gate, head: Option<u32>) -> Part {
        let next_ver = self.peek_version();
        let mut seat = self.seat.lock();
        match &mut *seat {
            Seat::Empty(_) => Part::Skipped,
            Seat::Taken(s) => {
                let part = s.link.plan(gate, head, next_ver);
                if part == Part::Starts {
                    s.resize.planned(next_ver);
                }
                part
            }
        }
    }

    /// Writes a newly encoded AV1 frame directly into a recycled lane spare buffer without
    /// holding `Desk::seat` (or `Lane`) across the keyframe/delta wire-framing memcpy.
    pub fn deliver_frame(
        &self,
        version: u32,
        coding: Coding,
        pipe_us: u32,
        av1: &[u8],
        was_key_for_seat: bool,
    ) -> Option<usize> {
        // 1. Check eligibility and clone the attached lane handle under a brief seat lock.
        let (token, lane_arc) = {
            let seat = self.seat.lock();
            let Seat::Taken(s) = &*seat else {
                return None;
            };
            let lane = s.link.target_lane_for_frame(version, was_key_for_seat)?;
            (s.token, lane)
        };

        // 2. Encode the varint-framed protobuf Frame outside every lock.
        let mut buf = lane_arc.lock().take_spare();
        buf.clear();
        let body_len = encode_framed_video(version, coding, pipe_us, av1, &mut buf);

        // 3. Re-verify seat, lane, and viewer state before committing the pre-encoded buffer.
        let committed = {
            let mut seat = self.seat.lock();
            match seat.matching(token) {
                Some(s) => s.link.commit_encoded_frame(
                    &mut s.resize,
                    &lane_arc,
                    version,
                    coding,
                    body_len,
                    buf,
                    was_key_for_seat,
                    Instant::now(),
                ),
                None => Err(buf),
            }
        };
        match committed {
            Ok(written) => Some(written),
            Err(unused_buf) => {
                lane_arc.lock().recycle_spare(unused_buf);
                None
            }
        }
    }

    /// Resets the seated viewer after a resolution rebuild.
    pub fn restart(&self) {
        let mut seat = self.seat.lock();
        if let Seat::Taken(s) = &mut *seat {
            s.link.restart();
            s.resize
                .rebuilt(s.link.look(Instant::now()).map(|(_, gate)| gate));
        }
    }

    /// Updates cached cursor and pushes to the seated session's latest-cursor slot under the
    /// canonical `seat -> latest_cursor` lock order so `join()` never misses a cursor update.
    pub fn set_cursor(&self, cursor: Cursor) {
        let seat = self.seat.lock();
        *self.latest_cursor.lock() = Some(cursor.clone());
        if let Seat::Taken(s) = &*seat {
            s.control.send(Down::Cursor(cursor));
        }
    }

    /// Pushes a clipboard selection update to the seated session's latest-selection slot,
    /// returning `true` iff a viewer was seated and accepted it.
    pub fn set_selection(&self, selection: Selection) -> bool {
        let seat = self.seat.lock();
        match &*seat {
            Seat::Taken(s) => s.control.send(Down::Selection(selection)),
            Seat::Empty(_) => false,
        }
    }

    /// Forwards `skiff open` target to the seated viewer, or queues local `Surface::Show`
    /// targets inside [`Seat::Empty`] until the next viewer joins.
    pub fn open_target(&self, target: OpenTarget) -> OpenDelivery {
        self.open_target_at(target, Instant::now())
    }

    pub(crate) fn open_target_at(&self, target: OpenTarget, now: Instant) -> OpenDelivery {
        let mut seat = self.seat.lock();
        match &mut *seat {
            Seat::Taken(s) => {
                if s.control.send(Down::OpenTarget(target)) {
                    OpenDelivery::Seated
                } else {
                    OpenDelivery::Nobody
                }
            }
            Seat::Empty(pending) => match target {
                OpenTarget::Surface(SurfaceAction::Show(show)) => OpenDelivery::Queued {
                    pending: pending.push(show, now),
                },
                OpenTarget::Surface(SurfaceAction::Dismiss) => {
                    let cleared = pending.clear(now);
                    if cleared > 0 {
                        OpenDelivery::ClearedPending { cleared }
                    } else {
                        OpenDelivery::Nobody
                    }
                }
                OpenTarget::External(_) => OpenDelivery::Nobody,
            },
        }
    }

    /// Returns JSON stats for `skiff stats`.
    pub fn stats(&self) -> serde_json::Value {
        let st = &self.stats;
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let now = Instant::now();
        let (session, pending_surfaces) = match &*self.seat.lock() {
            Seat::Empty(pending) => (serde_json::Value::Null, pending.live_len(now)),
            Seat::Taken(s) => (s.stats(now), 0),
        };
        serde_json::json!({
            "uptime_us": self.start.elapsed().as_micros() as u64,
            "captured": n(&st.captured),
            "encoded": n(&st.encoded),
            "bytes": n(&st.bytes),
            "keyframes": n(&st.keyframes),
            "gate_wait": st.gate_wait.stats(),
            "capture_wait": st.capture_wait.stats(),
            "grab": st.grab.stats(),
            "convert": st.convert.stats(),
            "encode": st.encode.stats(),
            "send": st.send.stats(),
            "update_bytes": {
                "key": st.update_bytes.key.stats(),
                "delta": st.update_bytes.delta.stats(),
            },
            "took": st.took.video.stats(),
            "took_update": {
                "key": st.took.key.stats(),
                "delta": st.took.delta.stats(),
            },
            "session": session,
            "pending_surfaces": pending_surfaces,
        })
    }

    #[cfg(test)]
    pub fn viewer(&self) -> Option<Viewer> {
        match &*self.seat.lock() {
            Seat::Taken(s) => s.link.viewer(),
            Seat::Empty(_) => None,
        }
    }

    #[cfg(test)]
    pub fn with_lane_mut<R>(&self, f: impl FnOnce(&mut Lane) -> R) -> Option<R> {
        let lane = {
            let seat = self.seat.lock();
            match &*seat {
                Seat::Taken(s) => s.link.lane_arc(),
                Seat::Empty(_) => None,
            }
        }?;
        let mut g = lane.lock();
        Some(f(&mut g))
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        matches!(&*self.seat.lock(), Seat::Empty(_))
    }
}

impl DesktopSink for Desk {
    fn set_cursor(&self, cursor: Cursor) {
        Desk::set_cursor(self, cursor);
    }

    fn set_selection(&self, selection: Selection) -> bool {
        Desk::set_selection(self, selection)
    }
}

impl AudioSink for Desk {
    fn on_audio_packet(&self, token: SeatToken, packet: AudioPacket) {
        let seat = self.seat.lock();
        if let Seat::Taken(s) = &*seat {
            if s.token == token && s.audio == StreamWish::On {
                s.control.send(Down::Audio(packet));
            }
        }
    }

    fn on_audio_status(&self, token: SeatToken, status: AudioStatus) {
        let seat = self.seat.lock();
        if let Seat::Taken(s) = &*seat {
            if s.token == token {
                s.control.send(Down::AudioStatus(status));
            }
        }
    }

    fn on_mic_status(&self, token: SeatToken, status: AudioStatus) {
        let seat = self.seat.lock();
        if let Seat::Taken(s) = &*seat {
            if s.token == token {
                s.control.send(Down::MicStatus(status));
            }
        }
    }
}
