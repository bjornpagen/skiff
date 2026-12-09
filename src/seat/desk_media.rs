//! Media producer & query hooks on [`Desk`] (video, cursor, clipboard, audio, stats).

use super::desk::Desk;
use super::seat::Seat;
use super::viewer::{Part, Viewer};
use crate::audio::AudioSink;
use crate::protocol::{
    AudioPacket, AudioStatus, AudioWish, Coding, Cursor, Down, Link as WebLink, Selection, Told,
};
use crate::session::link::Gate;
#[cfg(test)]
use crate::session::sender::Lane;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

impl Desk {
    /// One capture-loop look at the seated viewer (zero allocations).
    pub fn look(&self) -> Option<(Viewer, Gate)> {
        let seat = self.seat.lock();
        match &*seat {
            Seat::Empty => None,
            Seat::Taken(s) => s.link.look(Instant::now()),
        }
    }

    /// Plans the seated viewer's part in a capture.
    pub fn plan(&self, gate: Gate, head: Option<u32>) -> Part {
        let mut seat = self.seat.lock();
        match &mut *seat {
            Seat::Empty => Part::Skipped,
            Seat::Taken(s) => s.link.plan(gate, head),
        }
    }

    /// Writes a newly encoded AV1 frame directly into the seated lane's spare buffer.
    pub fn deliver_frame(
        &self,
        version: u32,
        coding: Coding,
        pipe_us: u32,
        av1: &[u8],
        was_key_for_seat: bool,
    ) -> Option<usize> {
        let mut seat = self.seat.lock();
        match &mut *seat {
            Seat::Empty => None,
            Seat::Taken(s) => s.link.deliver_frame(
                version,
                coding,
                pipe_us,
                av1,
                was_key_for_seat,
                Instant::now(),
            ),
        }
    }

    /// Resets the seated viewer after a resolution rebuild.
    pub fn restart(&self) {
        let mut seat = self.seat.lock();
        if let Seat::Taken(s) = &mut *seat {
            s.link.restart();
        }
    }

    /// Updates cached cursor and pushes to the seated session's latest-cursor slot.
    pub fn set_cursor(&self, cursor: Cursor) {
        *self.latest_cursor.lock() = Some(cursor.clone());
        let seat = self.seat.lock();
        if let Seat::Taken(s) = &*seat {
            s.control.send(Down::Cursor(cursor));
        }
    }

    /// Pushes a clipboard selection update to the seated session's latest-selection slot,
    /// returning `true` iff a viewer was seated and accepted it.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn set_selection(&self, selection: Selection) -> bool {
        let seat = self.seat.lock();
        match &*seat {
            Seat::Taken(s) => s.control.send(Down::Selection(selection)),
            Seat::Empty => false,
        }
    }

    /// Forwards `voxl open` link to the seated viewer (if any).
    pub fn open_link(&self, link: WebLink) -> Told {
        let seat = self.seat.lock();
        match &*seat {
            Seat::Taken(s) if s.control.send(Down::Link(link)) => Told::Viewer,
            Seat::Taken(_) | Seat::Empty => Told::Nobody,
        }
    }

    /// Returns JSON stats for `voxl stats`.
    pub fn stats(&self) -> serde_json::Value {
        let st = &self.stats;
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let session = match &*self.seat.lock() {
            Seat::Empty => serde_json::Value::Null,
            Seat::Taken(s) => s.stats(Instant::now()),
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
        })
    }

    #[cfg(test)]
    pub fn viewer(&self) -> Option<Viewer> {
        match &*self.seat.lock() {
            Seat::Taken(s) => s.link.viewer(),
            Seat::Empty => None,
        }
    }

    #[cfg(test)]
    pub fn with_lane_mut<R>(&self, f: impl FnOnce(&mut Lane) -> R) -> Option<R> {
        let mut seat = self.seat.lock();
        let Seat::Taken(s) = &mut *seat else {
            return None;
        };
        s.link.lane_mut().map(f)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        matches!(&*self.seat.lock(), Seat::Empty)
    }
}

impl AudioSink for Desk {
    fn on_audio_packet(&self, packet: AudioPacket) {
        let seat = self.seat.lock();
        if let Seat::Taken(s) = &*seat {
            if s.audio == AudioWish::On {
                s.control.send(Down::Audio(packet));
            }
        }
    }

    fn on_audio_status(&self, status: AudioStatus) {
        let seat = self.seat.lock();
        if let Seat::Taken(s) = &*seat {
            s.control.send(Down::AudioStatus(status));
        }
    }

    fn on_mic_status(&self, status: AudioStatus) {
        let seat = self.seat.lock();
        if let Seat::Taken(s) = &*seat {
            s.control.send(Down::MicStatus(status));
        }
    }
}
