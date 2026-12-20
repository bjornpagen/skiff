//! Platform-neutral desktop input events and dedicated input-injection thread.
//!
//! All coordinates, key usages, scroll events, text commits, and MIME clipboards here
//! are Quartz/Wayland-native domain types from [`crate::protocol`]; X11 quirks stay
//! strictly behind `src/x11/`.

use crate::backend::BackendError;
use crate::protocol::{
    Deliver, Key, KeyboardEnter, PointerEvent, TabletFrame, TextCommit, TextDelete,
};
use std::sync::mpsc;

/// On or off switch used by the single-seat link when no lane is attached yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
}

/// Platform-neutral input events forwarded from the validated control reader to the
/// desktop backend's input thread. Clipboard transfers are handled separately via
/// [`crate::backend::ClipboardSink`] so 16 MiB payloads never stall interactive input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopInput {
    Pointer(PointerEvent),
    Tablet(TabletFrame),
    KeyboardEnter(KeyboardEnter),
    Key(Key),
    TextCommit(TextCommit),
    TextDelete(TextDelete),
    Deliver(Deliver),
    ReleaseAll,
}

impl DesktopInput {
    /// Whether this event is a pure pointer motion frame (no button changes, no scroll)
    /// that can be safely superseded by a following pure pointer motion frame.
    ///
    /// `DesktopInput::Tablet(_)` is NEVER coalesced so 100% of 240 Hz Apple Pencil Pro
    /// stylus samples reach the desktop backend intact.
    fn is_pure_motion(&self) -> bool {
        match self {
            DesktopInput::Pointer(event) => event.is_pure_motion(),
            DesktopInput::Tablet(_)
            | DesktopInput::KeyboardEnter(_)
            | DesktopInput::Key(_)
            | DesktopInput::TextCommit(_)
            | DesktopInput::TextDelete(_)
            | DesktopInput::Deliver(_)
            | DesktopInput::ReleaseAll => false,
        }
    }
}

/// A desktop backend's input injector, driven exclusively by the input thread.
pub trait Inject {
    /// Applies one validated input event to the desktop.
    fn inject(&mut self, ev: DesktopInput);
    /// Flushes a batch of injected events to the desktop.
    fn flush(&mut self);
    /// Releases every held key/button and restores any desktop state changed by skiff.
    fn finish(&mut self);
}

/// Handle to the running input thread: dropping `events` stops the thread, which runs
/// [`Inject::finish`] and then signals `finished`.
pub struct Input {
    pub events: mpsc::Sender<DesktopInput>,
    pub finished: tokio::sync::oneshot::Receiver<()>,
}

/// Spawns the input thread, constructing its [`Inject`] implementation on that thread.
pub fn spawn<I: Inject>(start: impl FnOnce() -> I + Send + 'static) -> Result<Input, BackendError> {
    let (events, rx) = mpsc::channel::<DesktopInput>();
    let (done, finished) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("input".into())
        .spawn(move || {
            run(&rx, &mut start());
            if done.send(()).is_err() {
                log::info!("the daemon stopped before the input was let go");
            }
        })
        .map_err(|source| BackendError::Spawn {
            name: "input",
            source,
        })?;
    Ok(Input { events, finished })
}

fn run(rx: &mpsc::Receiver<DesktopInput>, inj: &mut impl Inject) {
    while let Ok(first) = rx.recv() {
        for ev in coalesce(std::iter::once(first).chain(rx.try_iter())) {
            inj.inject(ev);
        }
        inj.flush();
    }
    inj.finish();
}

/// Drops intermediate pure-motion pointer frames whenever another pure-motion frame
/// immediately follows in the same batch; preserves every other event in order.
fn coalesce(events: impl Iterator<Item = DesktopInput>) -> impl Iterator<Item = DesktopInput> {
    let mut events = events.peekable();
    std::iter::from_fn(move || loop {
        let ev = events.next()?;
        let next_moves = events.peek().is_some_and(DesktopInput::is_pure_motion);
        match (ev.is_pure_motion(), next_moves) {
            (true, true) => {}
            (true, false) | (false, true | false) => return Some(ev),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyUsage;
    use crate::protocol::{
        Button, ButtonChange, ButtonState, ContactPose, KeyState, Point, PointerButtons,
        PointerMove, TabletPose, TabletPoses, TabletUpdate,
    };

    fn motion(x: u32, y: u32) -> DesktopInput {
        DesktopInput::Pointer(PointerEvent::Move(
            PointerMove::new(Point::new(x, y).unwrap(), Vec::new(), None).unwrap(),
        ))
    }

    fn tablet_motion(x: u32, y: u32) -> DesktopInput {
        let pose = TabletPose::Contact(
            ContactPose::new(Point::new(x, y).unwrap(), 1024, 0, 0, 0, 4_167).unwrap(),
        );
        DesktopInput::Tablet(TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(vec![pose], vec![]).unwrap(),
        )))
    }

    fn event(r: u64) -> DesktopInput {
        let (x, y) = ((r >> 8) as u32 & 0xFFFF, (r >> 24) as u32 & 0xFFFF);
        match r % 11 {
            0..=5 => motion(x, y),
            6 => DesktopInput::Pointer(PointerEvent::Buttons(
                PointerButtons::new(
                    vec![ButtonChange {
                        button: Button::Primary,
                        state: if r & 1 == 0 {
                            ButtonState::Pressed
                        } else {
                            ButtonState::Released
                        },
                    }],
                    None,
                )
                .unwrap(),
            )),
            7 => DesktopInput::Key(Key {
                usage: KeyUsage::KeyA,
                state: KeyState::Pressed,
            }),
            8 => tablet_motion(x, y),
            9 => DesktopInput::TextCommit(TextCommit::new("ok").unwrap()),
            10.. => DesktopInput::ReleaseAll,
        }
    }

    #[test]
    fn tablet_frames_are_never_coalesced() {
        let batch: Vec<DesktopInput> = (0..10).map(|i| tablet_motion(i * 256, i * 128)).collect();
        let out: Vec<DesktopInput> = coalesce(batch.iter().cloned()).collect();
        assert_eq!(out, batch);
    }

    #[test]
    fn deliver_events_are_never_coalesced() {
        let d1 = DesktopInput::Deliver(Deliver::text("first", true).unwrap());
        let d2 = DesktopInput::Deliver(Deliver::text("second", false).unwrap());
        let batch = vec![motion(10, 10), d1.clone(), motion(20, 20), d2.clone()];
        let out: Vec<DesktopInput> = coalesce(batch.iter().cloned()).collect();
        assert_eq!(out, batch);
    }

    #[test]
    fn pure_motion_runs_coalesce_to_their_last_frame() {
        let mut rng = crate::xorshift::Xorshift::new(0x2545_F491_4F6C_DD1D);
        let mut dropped = 0;
        for _ in 0..2_000 {
            let n = rng.below(40);
            let sent: Vec<DesktopInput> = (0..n).map(|_| event(rng.next())).collect();
            let model: Vec<DesktopInput> = sent
                .chunk_by(|a, b| a.is_pure_motion() && b.is_pure_motion())
                .flat_map(|run| {
                    if run[0].is_pure_motion() {
                        &run[run.len() - 1..]
                    } else {
                        run
                    }
                })
                .cloned()
                .collect();
            let out: Vec<DesktopInput> = coalesce(sent.iter().cloned()).collect();
            assert_eq!(out, model);
            dropped += sent.len() - out.len();
        }
        assert!(dropped >= 5_000, "{dropped} pure motion frames coalesced");
    }

    struct Recorder(std::sync::Arc<parking_lot::Mutex<Vec<String>>>);

    impl Inject for Recorder {
        fn inject(&mut self, ev: DesktopInput) {
            self.0.lock().push(format!("{ev:?}"));
        }
        fn flush(&mut self) {
            self.0.lock().push("flush".into());
        }
        fn finish(&mut self) {
            self.0.lock().push("finish".into());
        }
    }

    #[test]
    fn input_thread_flushes_and_finishes_when_sender_drops() {
        let given = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let rec = Recorder(given.clone());
        let Input { events, finished } = spawn(move || rec).unwrap();
        events.send(motion(256, 512)).unwrap();
        events.send(DesktopInput::ReleaseAll).unwrap();
        drop(events);
        finished.blocking_recv().unwrap();
        let log = given.lock();
        assert_eq!(log.last().map(String::as_str), Some("finish"));
        assert_eq!(log.iter().filter(|s| *s == "finish").count(), 1);
    }
}
