//! Tests for single-seat displacement, `Watch` state transitions, bounded `ControlSink`,
//! and synchronous `InputState` reference-model validation.

use super::seat::{MAX_PENDING_SURFACES, PENDING_SURFACE_TTL};
use super::sink::{self, MAX_AUDIO_PACKETS, MAX_AUDIO_STREAK, MAX_DISCRETE};
use super::viewer::{planned, reattached, restarted, stopped, watching, Part, Viewer};
use super::wake::{wait_any, wait_slice, Wake};
use super::{Desk, InputRefused, InputState, OpenDelivery};
use crate::audio::{AudioCommand, AudioSink};
use crate::backend::{ClipboardSink, DesktopSink};
use crate::event::DesktopInput;
use crate::keys::KeyUsage;
use crate::protocol::{
    AudioChannels, AudioPacket, AudioSamples, AudioStatus, Button, ButtonChange, ButtonState,
    Codec, Coding, ContactPose, ContinuousScroll, Cursor, DisplayWish, Down, Ended, Holds,
    HoverPose, Key, KeyState, KeyboardEnter, LaneOpening, Lock, MimeType, OpenTarget, Point,
    PointerEvent, PointerMove, Representation, Scroll, ScrollMove, ScrollMovePhase, ScrollStop,
    Selection, StreamWish, SurfaceAction, SurfaceShow, TabletButton, TabletButtonChange,
    TabletButtons, TabletFrame, TabletGesture, TabletPose, TabletPoses, TabletProximityIn,
    TabletTool, TabletUpdate, Url,
};
use crate::session::link::Gate;
use crate::xorshift::Xorshift;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::num::NonZeroU64;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub(crate) fn test_codec() -> Codec {
    Codec::parse("av01.0.13M.08").unwrap()
}

#[tokio::test]
async fn displacement_flushes_ended_cancels_reader_and_releases_inputs_synchronously() {
    let desk = Desk::new(test_codec()).unwrap();
    let (in_tx, in_rx) = mpsc::channel();
    let (au_tx, au_rx) = mpsc::channel();
    desk.set_input(Some(in_tx));
    desk.set_audio_cmd(Some(au_tx));

    let mut first = desk.join().unwrap();
    let Some(Down::Open(first_open)) = first.control_rx.recv().await else {
        panic!("expected Down::Open");
    };
    assert!(first_open.schema.is_current());

    // Queue a pending resize on first; displacement must clear it synchronously.
    desk.resize(first.token, DisplayWish::new(1280, 720, 120).unwrap());
    assert!(matches!(
        &*desk.seat.lock(),
        super::seat::Seat::Taken(s) if matches!(s.resize, super::resize::Progress::Requested(_))
    ));

    // Displace with a second session.
    let mut second = desk.join().unwrap();

    // ReleaseAll, SessionEnded(first.token), and cleared resize must ALREADY be in place.
    assert!(desk.begin_resize().is_none());
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::ReleaseAll);
    assert!(matches!(
        au_rx.try_recv().unwrap(),
        AudioCommand::SessionEnded(tok) if tok == first.token
    ));

    // First session's reader cancel fires immediately.
    assert!(first.cancel_rx.await.is_err());

    // First session's writer still drains Down::Ended(Displaced) and then closes cleanly.
    assert_eq!(
        first.control_rx.recv().await,
        Some(Down::Ended(Ended::Displaced))
    );
    assert_eq!(first.control_rx.recv().await, None);

    // Second session receives its own Open and is unaffected by stale calls from first.token.
    let Some(Down::Open(second_open)) = second.control_rx.recv().await else {
        panic!("expected second Down::Open");
    };
    assert_ne!(first_open.capability, second_open.capability);

    // Stale token mutations must all be no-ops.
    desk.watch(first.token, Holds::Nothing);
    desk.unwatch(first.token);
    desk.took(first.token, 0);
    desk.resize(first.token, DisplayWish::new(1920, 1080, 120).unwrap());
    desk.send_input(first.token, DesktopInput::ReleaseAll);
    desk.set_audio(first.token, StreamWish::On);
    desk.set_mic(first.token, StreamWish::On);
    desk.refuse(first.token, "stale");
    desk.leave(first.token);

    // Stale AudioSink callbacks tagged with first.token must never reach second!
    let stale_pkt =
        AudioPacket::new(1, AudioSamples::Ms10, AudioChannels::Stereo, vec![0xAA]).unwrap();
    desk.set_audio(second.token, StreamWish::On);
    let _ = au_rx.try_recv();
    desk.on_audio_packet(first.token, stale_pkt);
    desk.on_audio_status(first.token, AudioStatus::Off);
    desk.on_mic_status(first.token, AudioStatus::Off);
    assert_eq!(
        futures_util::FutureExt::now_or_never(second.control_rx.recv()),
        None
    );

    assert!(!desk.is_empty());
    assert!(in_rx.try_recv().is_err());
    assert!(au_rx.try_recv().is_err());
    assert!(desk.begin_resize().is_none());
    assert_eq!(
        desk.open_target(OpenTarget::External(
            Url::parse("https://example.com").unwrap()
        )),
        OpenDelivery::Seated
    );
    assert!(matches!(
        second.control_rx.recv().await,
        Some(Down::OpenTarget(_))
    ));
}

#[test]
fn desktop_sink_and_clipboard_sink_enforce_seat_token() {
    struct RecClip(Mutex<Vec<Selection>>);
    impl ClipboardSink for RecClip {
        fn set_selection(&self, selection: Selection) {
            self.0.lock().push(selection);
        }
    }

    let desk = Desk::new(test_codec()).unwrap();
    let clip = Arc::new(RecClip(Mutex::new(Vec::new())));
    desk.set_clipboard(Some(clip.clone()));

    let first = desk.join().unwrap();
    let mut second = desk.join().unwrap();
    let sel = Selection::new(vec![Representation::text(
        MimeType::parse("text/plain").unwrap(),
        "hello",
    )
    .unwrap()])
    .unwrap();

    // Stale token clipboard write is ignored.
    desk.send_selection(first.token, sel.clone());
    assert!(clip.0.lock().is_empty());

    // Current token clipboard write reaches ClipboardSink.
    desk.send_selection(second.token, sel.clone());
    assert_eq!(clip.0.lock().len(), 1);

    // DesktopSink forwards cursor + selection to the seated viewer.
    let sink: &dyn DesktopSink = desk.as_ref();
    sink.set_cursor(Cursor::Hidden);
    assert!(sink.set_selection(sel.clone()));
    assert!(matches!(
        futures_util::FutureExt::now_or_never(second.control_rx.recv()).flatten(),
        Some(Down::Open(_))
    ));
    assert_eq!(
        futures_util::FutureExt::now_or_never(second.control_rx.recv()).flatten(),
        Some(Down::Cursor(Cursor::Hidden))
    );
    assert_eq!(
        futures_util::FutureExt::now_or_never(second.control_rx.recv()).flatten(),
        Some(Down::Selection(sel))
    );
}

#[test]
fn watch_transitions_from_all_states_including_promised_mid_encode() {
    let all_states = [
        Viewer::NotWatching(Holds::Nothing),
        Viewer::NotWatching(Holds::Through(4)),
        Viewer::Watching(Holds::Nothing),
        Viewer::Watching(Holds::Through(7)),
        Viewer::Promised(0),
        Viewer::Started { through: 9 },
    ];
    for state in all_states {
        for holds in [Holds::Nothing, Holds::Through(42)] {
            assert_eq!(watching(state, holds), Viewer::Watching(holds));
        }
    }

    // Mid-encode Watch(Holds::Nothing) while Promised prevents stale delivery,
    // EVEN when a newer keyframe v1 is immediately planned under 2-slot pipelining!
    let desk = Desk::new(test_codec()).unwrap();
    let joined = desk.join().unwrap();
    let mut rx = joined.control_rx;
    let Down::Open(open) = futures_util::FutureExt::now_or_never(rx.recv())
        .flatten()
        .unwrap()
    else {
        panic!("expected Open");
    };
    let (_tok, _writer) = desk
        .attach(&LaneOpening {
            capability: open.capability,
            holds: Holds::Nothing,
        })
        .unwrap();
    desk.watch(joined.token, Holds::Nothing);
    assert_eq!(desk.plan(Gate::Open, None), Part::Starts);
    assert_eq!(desk.viewer(), Some(Viewer::Promised(0)));

    // Decoder lost mid-encode: viewer sends Watch(Holds::Nothing).
    desk.watch(joined.token, Holds::Nothing);
    assert_eq!(desk.viewer(), Some(Viewer::Watching(Holds::Nothing)));

    // Second slot immediately plans v1 while v0 is still encoding!
    let mut chain = super::Chain { head: Some(0) };
    assert_eq!(chain.audience(desk.look()), super::Audience::Starting);
    assert_eq!(desk.plan(Gate::Open, chain.head), Part::Starts);
    assert_eq!(desk.viewer(), Some(Viewer::Promised(1)));

    // Stale in-flight v0 keyframe finishes AFTER v1 was promised: must NOT promote or deliver!
    assert_eq!(
        desk.deliver_frame(0, Coding::Key, 100, &[0x12, 0x00, 0x01], true),
        None
    );
    assert_eq!(desk.viewer(), Some(Viewer::Promised(1)));

    // Now v1 finishes encoding: delivers cleanly and promotes to Started { through: 1 }.
    let v1 = chain.name(1);
    assert!(desk
        .deliver_frame(v1, Coding::Key, 120, &[0x12, 0x00, 0x02], true)
        .is_some());
    assert_eq!(desk.viewer(), Some(Viewer::Started { through: 1 }));
    assert_eq!(chain.audience(desk.look()), super::Audience::Chain);

    // Resolution rebuild restarts the seated viewer to Watching(Nothing).
    desk.restart();
    assert_eq!(desk.viewer(), Some(Viewer::Watching(Holds::Nothing)));

    // Cursor updates are cached and replayed to newly joined sessions.
    desk.set_cursor(Cursor::Hidden);
    let mut next_session = desk.join().unwrap();
    assert!(matches!(
        futures_util::FutureExt::now_or_never(next_session.control_rx.recv()).flatten(),
        Some(Down::Open(_))
    ));
    assert_eq!(
        futures_util::FutureExt::now_or_never(next_session.control_rx.recv()).flatten(),
        Some(Down::Cursor(Cursor::Hidden))
    );
}

#[test]
fn viewer_pure_transitions_match_single_seat_contract() {
    assert_eq!(
        restarted(Viewer::Started { through: 5 }),
        Viewer::Watching(Holds::Nothing)
    );
    assert_eq!(
        restarted(Viewer::NotWatching(Holds::Through(5))),
        Viewer::NotWatching(Holds::Nothing)
    );
    assert_eq!(
        reattached(Viewer::Started { through: 5 }, Holds::Through(3)),
        Viewer::Watching(Holds::Through(3))
    );
    assert_eq!(
        stopped(Viewer::Started { through: 5 }),
        Viewer::NotWatching(Holds::Through(5))
    );
    assert_eq!(
        stopped(Viewer::Promised(3)),
        Viewer::NotWatching(Holds::Nothing)
    );
    assert_eq!(
        planned(Viewer::Watching(Holds::Through(5)), Gate::Open, Some(5)),
        (Part::Sent, Viewer::Started { through: 5 })
    );
    assert_eq!(
        planned(Viewer::Watching(Holds::Through(4)), Gate::Open, Some(5)),
        (Part::Starts, Viewer::Promised(6))
    );
    assert_eq!(
        planned(Viewer::Started { through: 5 }, Gate::Late, Some(5)),
        (Part::Skipped, Viewer::Watching(Holds::Through(5)))
    );
}

#[tokio::test]
async fn control_sink_coalesces_cursor_selection_caps_audio_and_bounds_discrete() {
    let (tx, mut rx) = sink::channel();

    // Cursor coalesces to latest.
    tx.send(Down::Cursor(Cursor::Hidden));
    tx.send(Down::Cursor(Cursor::Hidden));

    // Selection coalesces to latest.
    let s1 = Selection::new(vec![Representation::text(
        MimeType::parse("text/plain").unwrap(),
        "first",
    )
    .unwrap()])
    .unwrap();
    let s2 = Selection::new(vec![Representation::text(
        MimeType::parse("text/plain").unwrap(),
        "second",
    )
    .unwrap()])
    .unwrap();
    tx.send(Down::Selection(s1));
    tx.send(Down::Selection(s2.clone()));

    // Audio ring drops oldest past MAX_AUDIO_PACKETS.
    for i in 0..(MAX_AUDIO_PACKETS as u64 + 4) {
        let pkt = AudioPacket::new(i, AudioSamples::Ms10, AudioChannels::Stereo, vec![1]).unwrap();
        tx.send(Down::Audio(pkt));
    }

    // Drain audio with fairness yielding: after MAX_AUDIO_STREAK (4) audio packets, cursor
    // yields, then 4 more audio packets, then selection. Oldest 4 audio packets were shed.
    for expected_pts in 4..(4 + u64::from(MAX_AUDIO_STREAK)) {
        let Some(Down::Audio(pkt)) = rx.recv().await else {
            panic!("expected audio packet");
        };
        assert_eq!(pkt.pts_us(), expected_pts);
    }
    assert_eq!(rx.recv().await, Some(Down::Cursor(Cursor::Hidden)));
    for expected_pts in (4 + u64::from(MAX_AUDIO_STREAK))..(MAX_AUDIO_PACKETS as u64 + 4) {
        let Some(Down::Audio(pkt)) = rx.recv().await else {
            panic!("expected audio packet");
        };
        assert_eq!(pkt.pts_us(), expected_pts);
    }
    assert_eq!(rx.recv().await, Some(Down::Selection(s2.clone())));

    // Sustained audio + continuous cursor updates must not starve selection:
    // the next yield emits cursor, and even if cursor is replenished immediately alongside
    // another burst of audio, the alternating yield delivers selection.
    tx.send(Down::Cursor(Cursor::Hidden));
    tx.send(Down::Selection(s2.clone()));
    for i in 0..u64::from(MAX_AUDIO_STREAK) {
        let pkt = AudioPacket::new(i, AudioSamples::Ms10, AudioChannels::Stereo, vec![2]).unwrap();
        tx.send(Down::Audio(pkt));
    }
    for _ in 0..MAX_AUDIO_STREAK {
        assert!(matches!(rx.recv().await, Some(Down::Audio(_))));
    }
    assert_eq!(rx.recv().await, Some(Down::Cursor(Cursor::Hidden)));

    tx.send(Down::Cursor(Cursor::Hidden));
    for i in 0..u64::from(MAX_AUDIO_STREAK) {
        let pkt = AudioPacket::new(i, AudioSamples::Ms10, AudioChannels::Stereo, vec![3]).unwrap();
        tx.send(Down::Audio(pkt));
    }
    for _ in 0..MAX_AUDIO_STREAK {
        assert!(matches!(rx.recv().await, Some(Down::Audio(_))));
    }
    assert_eq!(rx.recv().await, Some(Down::Selection(s2)));
    assert_eq!(rx.recv().await, Some(Down::Cursor(Cursor::Hidden)));

    // Discrete overflow disconnects stalled viewer.
    for _ in 0..MAX_DISCRETE {
        assert!(tx.send(Down::LaneAttached));
    }
    assert!(!tx.send(Down::LaneAttached));
    assert!(tx.is_overflowed());
    assert_eq!(rx.recv().await, None);
}

#[test]
fn input_state_matches_reference_model_and_refuses_atomically() {
    let keys = [
        KeyUsage::KeyA,
        KeyUsage::KeyB,
        KeyUsage::ShiftLeft,
        KeyUsage::ControlLeft,
    ];
    let buttons = [
        Button::Primary,
        Button::Secondary,
        Button::Tertiary,
        Button::Back,
        Button::Forward,
    ];
    let mut rng = Xorshift::new(0xD1CE_5EAF_1234_5678);

    for _ in 0..300 {
        let mut st = InputState::new();
        let mut model_focused = false;
        let mut model_keys: HashSet<KeyUsage> = HashSet::new();
        let mut model_buttons: HashSet<Button> = HashSet::new();

        for _ in 0..80 {
            let snapshot = st.clone();
            match rng.below(7) {
                0 => {
                    let mut pressed = Vec::new();
                    for &k in &keys {
                        if rng.below(3) == 0 {
                            pressed.push(k);
                        }
                    }
                    let mut locked = Vec::new();
                    if rng.below(2) == 0 {
                        locked.push(Lock::Caps);
                    }
                    if rng.below(2) == 0 {
                        locked.push(Lock::Num);
                    }
                    let enter = KeyboardEnter::new(pressed.clone(), locked.clone()).unwrap();
                    let res = st.on_keyboard_enter(&enter);
                    if model_focused {
                        assert_eq!(res, Err(InputRefused::KeyboardAlreadyEntered));
                        assert_eq!(st, snapshot);
                    } else {
                        assert_eq!(res, Ok(()));
                        assert_eq!(st.is_lock_active(Lock::Caps), locked.contains(&Lock::Caps));
                        assert_eq!(st.is_lock_active(Lock::Num), locked.contains(&Lock::Num));
                        model_focused = true;
                        model_keys = pressed.into_iter().collect();
                    }
                }
                1..=3 => {
                    let usage = keys[rng.below(keys.len() as u64) as usize];
                    let state = match rng.below(3) {
                        0 => KeyState::Pressed,
                        1 => KeyState::Repeated,
                        2.. => KeyState::Released,
                    };
                    let res = st.on_key(Key { usage, state });
                    let expected = if !model_focused {
                        Err(InputRefused::KeyBeforeEnter)
                    } else {
                        match (state, model_keys.contains(&usage)) {
                            (KeyState::Pressed, true) => Err(InputRefused::KeyAlreadyHeld),
                            (KeyState::Pressed, false) => {
                                model_keys.insert(usage);
                                Ok(())
                            }
                            (KeyState::Repeated, false) => Err(InputRefused::RepeatUnheldKey),
                            (KeyState::Repeated, true) => Ok(()),
                            (KeyState::Released, false) => Err(InputRefused::ReleaseUnheldKey),
                            (KeyState::Released, true) => {
                                model_keys.remove(&usage);
                                Ok(())
                            }
                        }
                    };
                    assert_eq!(res, expected);
                    if res.is_err() {
                        assert_eq!(st, snapshot);
                    }
                }
                4..=5 => {
                    // Build a PointerEvent::Move with 1..=3 distinct buttons and optional scroll.
                    let mut changes = Vec::new();
                    let mut chosen = HashSet::new();
                    for _ in 0..rng.range(1, 4) {
                        let b = buttons[rng.below(buttons.len() as u64) as usize];
                        if chosen.insert(b) {
                            let state = if rng.below(2) == 0 {
                                ButtonState::Pressed
                            } else {
                                ButtonState::Released
                            };
                            changes.push(ButtonChange { button: b, state });
                        }
                    }
                    let scroll = if rng.below(2) == 0 {
                        let cs = match rng.below(4) {
                            0 => ContinuousScroll::Move(
                                ScrollMove::new(10, -20, Some(ScrollMovePhase::Began)).unwrap(),
                            ),
                            1 => ContinuousScroll::Move(
                                ScrollMove::new(10, -20, Some(ScrollMovePhase::Changed)).unwrap(),
                            ),
                            2 => ContinuousScroll::Stop(ScrollStop::Ended),
                            3.. => ContinuousScroll::Stop(ScrollStop::Cancelled),
                        };
                        Some(Scroll::Continuous(cs))
                    } else {
                        None
                    };
                    let event = PointerEvent::Move(
                        PointerMove::new(Point::new(512, 256).unwrap(), changes.clone(), scroll)
                            .unwrap(),
                    );
                    let res = st.on_pointer(&event);

                    let mut next_buttons = model_buttons.clone();
                    let mut expected = Ok(());
                    for ch in &changes {
                        match (ch.state, next_buttons.contains(&ch.button)) {
                            (ButtonState::Pressed, true) => {
                                expected = Err(InputRefused::ButtonAlreadyHeld);
                                break;
                            }
                            (ButtonState::Pressed, false) => {
                                next_buttons.insert(ch.button);
                            }
                            (ButtonState::Released, false) => {
                                expected = Err(InputRefused::ReleaseUnheldButton);
                                break;
                            }
                            (ButtonState::Released, true) => {
                                next_buttons.remove(&ch.button);
                            }
                        }
                    }
                    assert_eq!(res, expected);
                    match expected {
                        Ok(()) => model_buttons = next_buttons,
                        // Atomic refusal: nothing mutated!
                        Err(_) => assert_eq!(st, snapshot),
                    }
                }
                6.. => {
                    st.on_leave();
                    model_focused = false;
                    model_keys.clear();
                    model_buttons.clear();
                    assert!(!st.is_scroll_active());
                }
            }
            assert_eq!(st.is_focused(), model_focused);
            assert_eq!(st.held_keys(), model_keys);
            for b in buttons {
                assert_eq!(st.is_button_held(b), model_buttons.contains(&b));
            }
        }
    }
}

#[test]
fn input_state_validates_tablet_proximity_poses_buttons_gesture_and_resets_on_leave() {
    let hover = TabletPose::Hover(
        HoverPose::new(Point::new(512, 768).unwrap(), 1000, 128, -256, 512, 0).unwrap(),
    );
    let contact = TabletPose::Contact(
        ContactPose::new(Point::new(520, 770).unwrap(), 2000, 128, -256, 512, 4_167).unwrap(),
    );
    let mut st = InputState::new();

    // Gesture is valid out of proximity without mutating state.
    assert_eq!(
        st.on_tablet(&TabletFrame::Gesture(TabletGesture::DoubleTap)),
        Ok(())
    );
    assert!(!st.is_tablet_in_proximity());

    // Update & ProximityOut outside proximity are refused atomically.
    let update_hover = TabletFrame::Update(TabletUpdate::Poses(
        TabletPoses::new(vec![hover], vec![]).unwrap(),
    ));
    assert_eq!(
        st.on_tablet(&update_hover),
        Err(InputRefused::UpdateOutsideProximity)
    );
    assert_eq!(
        st.on_tablet(&TabletFrame::ProximityOut),
        Err(InputRefused::UnexpectedProximityOut)
    );

    // Enter proximity -> hover (tip up, no buttons).
    let prox_in = TabletFrame::ProximityIn(TabletProximityIn {
        tool: TabletTool::Pen,
        pose: hover,
    });
    assert_eq!(st.on_tablet(&prox_in), Ok(()));
    assert!(st.is_tablet_in_proximity());
    assert_eq!(st.tablet_tool(), Some(TabletTool::Pen));
    assert!(!st.is_tablet_tip_down());

    // Gesture is also valid in proximity without disturbing state.
    assert_eq!(
        st.on_tablet(&TabletFrame::Gesture(TabletGesture::DoubleTap)),
        Ok(())
    );
    assert!(st.is_tablet_in_proximity());

    // Duplicate ProximityIn refused.
    assert_eq!(
        st.on_tablet(&prox_in),
        Err(InputRefused::AlreadyInProximity)
    );

    // Contact pose + Stylus press succeeds and sets tip_down.
    let contact_btn = TabletFrame::Update(TabletUpdate::Poses(
        TabletPoses::new(
            vec![contact],
            vec![TabletButtonChange {
                button: TabletButton::Stylus,
                state: ButtonState::Pressed,
            }],
        )
        .unwrap(),
    ));
    assert_eq!(st.on_tablet(&contact_btn), Ok(()));
    assert!(st.is_tablet_tip_down());
    assert!(st.is_tablet_button_held(TabletButton::Stylus));

    // Atomic refusal: hover pose paired with invalid unheld Stylus2 release mutates NOTHING.
    let snap = st.clone();
    let bad_atomic = TabletFrame::Update(TabletUpdate::Poses(
        TabletPoses::new(
            vec![hover],
            vec![TabletButtonChange {
                button: TabletButton::Stylus2,
                state: ButtonState::Released,
            }],
        )
        .unwrap(),
    ));
    assert_eq!(
        st.on_tablet(&bad_atomic),
        Err(InputRefused::ReleaseUnheldTabletButton)
    );
    assert_eq!(st, snap);

    // Duplicate Stylus press refused.
    let dup_press = TabletFrame::Update(TabletUpdate::Buttons(
        TabletButtons::new(vec![TabletButtonChange {
            button: TabletButton::Stylus,
            state: ButtonState::Pressed,
        }])
        .unwrap(),
    ));
    assert_eq!(
        st.on_tablet(&dup_press),
        Err(InputRefused::TabletButtonAlreadyHeld)
    );

    // Hover pose lifts tip while keeping Stylus button held.
    assert_eq!(st.on_tablet(&update_hover), Ok(()));
    assert!(!st.is_tablet_tip_down());
    assert!(st.is_tablet_button_held(TabletButton::Stylus));

    // ProximityOut clears tip and held buttons cleanly.
    assert_eq!(st.on_tablet(&TabletFrame::ProximityOut), Ok(()));
    assert!(!st.is_tablet_in_proximity());
    assert!(!st.is_tablet_tip_down());
    assert!(!st.is_tablet_button_held(TabletButton::Stylus));

    // ProximityIn directly with Contact sets tip_down = true; Leave resets cleanly.
    let prox_in_contact = TabletFrame::ProximityIn(TabletProximityIn {
        tool: TabletTool::Eraser,
        pose: contact,
    });
    assert_eq!(st.on_tablet(&prox_in_contact), Ok(()));
    assert!(st.is_tablet_tip_down());
    st.on_leave();
    assert!(!st.is_tablet_in_proximity());
    assert!(!st.is_tablet_tip_down());
    assert!(!st.is_tablet_button_held(TabletButton::Stylus));
}

#[test]
fn wake_wait_any_and_wait_slice_return_on_signal_and_timeout() {
    let wake = Wake::new().unwrap();
    // Timeout path returns Ok.
    wait_any([wake.waitable()], Some(Duration::from_millis(2))).unwrap();
    wait_slice(&[wake.waitable()], Some(Duration::from_millis(2))).unwrap();
    // Signaled path returns immediately without blocking.
    wake.signal();
    wait_slice(&[wake.waitable()], Some(Duration::from_secs(5))).unwrap();
    wake.drain();
}

#[tokio::test]
async fn pending_surfaces_queue_dedup_cap_expire_dismiss_and_drain_on_join() {
    let desk = Desk::new(test_codec()).unwrap();
    let t0 = Instant::now();
    let show = |n: usize, token: Option<u64>, origin: Option<&str>| {
        SurfaceShow::new(
            Url::parse(format!("http://cap{n}.localhost/page-{n}.html")).unwrap(),
            token.and_then(NonZeroU64::new),
            origin.map(String::from),
        )
        .unwrap()
    };

    // External URLs and dismiss on empty inbox never queue and return Nobody.
    assert_eq!(
        desk.open_target_at(
            OpenTarget::External(Url::parse("https://example.com").unwrap()),
            t0
        ),
        OpenDelivery::Nobody
    );
    assert_eq!(
        desk.open_target_at(OpenTarget::Surface(SurfaceAction::Dismiss), t0),
        OpenDelivery::Nobody
    );

    // Queue 10 distinct surfaces -> capped at MAX_PENDING_SURFACES (8), oldest 0 & 1 evicted.
    for i in 0..(MAX_PENDING_SURFACES + 2) {
        let expected_len = (i + 1).min(MAX_PENDING_SURFACES);
        assert_eq!(
            desk.open_target_at(
                OpenTarget::Surface(SurfaceAction::Show(show(i, Some(i as u64 + 1), None))),
                t0 + Duration::from_secs(i as u64)
            ),
            OpenDelivery::Queued {
                pending: expected_len
            }
        );
    }

    // Re-opening URL #3 deduplicates and refreshes its position to newest with updated metadata.
    let refreshed_3 = show(3, Some(99), Some("agent-3"));
    assert_eq!(
        desk.open_target_at(
            OpenTarget::Surface(SurfaceAction::Show(refreshed_3.clone())),
            t0 + Duration::from_secs(100)
        ),
        OpenDelivery::Queued {
            pending: MAX_PENDING_SURFACES
        }
    );

    // Join drains all 8 in chronological FIFO order (oldest first, refreshed #3 last).
    let mut joined = desk.join_at(t0 + Duration::from_secs(120)).unwrap();
    assert!(matches!(
        joined.control_rx.recv().await,
        Some(Down::Open(_))
    ));
    let expected_order = [2usize, 4, 5, 6, 7, 8, 9, 3];
    for expected_n in expected_order {
        let Some(Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(got)))) =
            joined.control_rx.recv().await
        else {
            panic!("expected queued SurfaceShow for {expected_n}");
        };
        assert_eq!(
            got.url().as_str(),
            format!("http://cap{expected_n}.localhost/page-{expected_n}.html")
        );
        if expected_n == 3 {
            assert_eq!(got, refreshed_3);
        }
    }
    assert_eq!(
        futures_util::FutureExt::now_or_never(joined.control_rx.recv()),
        None
    );

    // While seated, open delivers immediately and never queues.
    let live_show = show(42, Some(42), Some("live"));
    assert_eq!(
        desk.open_target_at(
            OpenTarget::Surface(SurfaceAction::Show(live_show.clone())),
            t0 + Duration::from_secs(130)
        ),
        OpenDelivery::Seated
    );
    assert_eq!(
        joined.control_rx.recv().await,
        Some(Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(
            live_show
        ))))
    );

    // Leave empties the seat; next join sees nothing left over.
    desk.leave(joined.token);
    let mut clean = desk.join_at(t0 + Duration::from_secs(140)).unwrap();
    assert!(matches!(clean.control_rx.recv().await, Some(Down::Open(_))));
    assert_eq!(
        futures_util::FutureExt::now_or_never(clean.control_rx.recv()),
        None
    );
    desk.leave(clean.token);

    // Dismiss clears live queued surfaces and reports ClearedPending.
    assert_eq!(
        desk.open_target_at(
            OpenTarget::Surface(SurfaceAction::Show(show(50, None, None))),
            t0 + Duration::from_secs(200)
        ),
        OpenDelivery::Queued { pending: 1 }
    );
    assert_eq!(
        desk.open_target_at(
            OpenTarget::Surface(SurfaceAction::Dismiss),
            t0 + Duration::from_secs(201)
        ),
        OpenDelivery::ClearedPending { cleared: 1 }
    );
    assert_eq!(
        desk.open_target_at(
            OpenTarget::Surface(SurfaceAction::Dismiss),
            t0 + Duration::from_secs(202)
        ),
        OpenDelivery::Nobody
    );

    // TTL expiry: entries >= PENDING_SURFACE_TTL old are dropped before join drains.
    let expired_at = t0 + Duration::from_secs(300);
    let fresh_at = expired_at + Duration::from_secs(60);
    assert_eq!(
        desk.open_target_at(
            OpenTarget::Surface(SurfaceAction::Show(show(60, None, None))),
            expired_at
        ),
        OpenDelivery::Queued { pending: 1 }
    );
    assert_eq!(
        desk.open_target_at(
            OpenTarget::Surface(SurfaceAction::Show(show(61, None, None))),
            fresh_at
        ),
        OpenDelivery::Queued { pending: 2 }
    );
    let mut after_ttl = desk.join_at(expired_at + PENDING_SURFACE_TTL).unwrap();
    assert!(matches!(
        after_ttl.control_rx.recv().await,
        Some(Down::Open(_))
    ));
    let Some(Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(only_fresh)))) =
        after_ttl.control_rx.recv().await
    else {
        panic!("expected only the non-expired surface");
    };
    assert_eq!(
        only_fresh.url().as_str(),
        "http://cap61.localhost/page-61.html"
    );
    assert_eq!(
        futures_util::FutureExt::now_or_never(after_ttl.control_rx.recv()),
        None
    );
}

#[test]
fn resize_rejects_stale_backend_completions_even_for_identical_wishes() {
    use super::resize::{Mode, Progress};
    let desk = Desk::new(test_codec()).unwrap();
    let first = desk.join().unwrap();
    let wish = DisplayWish::new(1024, 768, 120).unwrap();
    desk.resize(first.token, wish);
    let old = desk.begin_resize().unwrap();
    let joined = desk.join().unwrap();
    desk.resize(joined.token, wish);
    let earlier = desk.begin_resize().unwrap();
    // Interleave a replacement while backend work is in flight. Its wake must
    // remain readable even before the older completion is reported.
    desk.drain_wake();
    desk.resize(joined.token, wish);
    assert_eq!(nix::unistd::read(desk.waker.waitable(), &mut [0]), Ok(1));
    let current = desk.begin_resize().unwrap();
    for stale in [old, earlier] {
        desk.applied_resize(stale, Mode::Rebuild);
        desk.restart();
        assert!(
            matches!(&*desk.seat.lock(), super::seat::Seat::Taken(s) if matches!(s.resize, Progress::Applying(_)))
        );
    }
    desk.applied_resize(current, Mode::Unchanged);
    assert!(
        matches!(&*desk.seat.lock(), super::seat::Seat::Taken(s) if matches!(s.resize, Progress::Idle))
    );
    desk.resize(joined.token, wish);
    let failed = desk.begin_resize().unwrap();
    desk.applied_resize(failed, Mode::Failed);
    assert!(
        matches!(&*desk.seat.lock(), super::seat::Seat::Taken(s) if matches!(s.resize, Progress::Idle))
    );
}

#[tokio::test]
async fn resize_traces_only_the_rebuilt_key_and_stops_on_supersession_or_viewer_change() {
    use super::resize::Mode;
    let desk = Desk::new(test_codec()).unwrap();
    let mut joined = desk.join().unwrap();
    let Some(Down::Open(open)) = joined.control_rx.recv().await else {
        panic!("no open")
    };
    let lane_open = LaneOpening {
        capability: open.capability,
        holds: Holds::Nothing,
    };
    let (token, writer) = desk.attach(&lane_open).unwrap();
    let lane = desk.lane_for_writer(token, &writer).unwrap();
    desk.watch(token, Holds::Nothing);
    let resize = || {
        desk.resize(token, DisplayWish::new(1024, 768, 120).unwrap());
        let request = desk.begin_resize().unwrap();
        desk.applied_resize(request, Mode::Rebuild);
    };
    let key = || {
        assert_eq!(desk.plan(Gate::Open, None), Part::Starts);
        let v = desk.next_version();
        assert!(desk.deliver_frame(v, Coding::Key, 5, &[1], true).is_some());
        v
    };
    resize();
    key(); // Old encoder finishing before restart.
    assert_eq!(lane.lock().resize_version(), None);
    desk.restart();
    let first = key();
    assert_eq!(lane.lock().resize_version(), Some(first));
    resize();
    assert_eq!(lane.lock().resize_version(), None);
    desk.restart();
    let second = key();
    desk.took(token, first);
    assert_eq!(lane.lock().resize_version(), Some(second));
    let _next = desk.join().unwrap();
    // A writer may retain a handle while its viewer is displaced.
    assert_eq!(lane.lock().resize_version(), None);
    assert!(desk.begin_resize().is_none());
}
