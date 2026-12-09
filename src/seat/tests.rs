//! Tests for single-seat displacement, `Watch` state transitions, bounded `ControlSink`,
//! and synchronous `InputState` reference-model validation.

use super::sink::{self, MAX_AUDIO_PACKETS, MAX_DISCRETE};
use super::viewer::{planned, reattached, restarted, stopped, watching, Part, Viewer};
use super::{Desk, InputRefused, InputState};
use crate::audio::AudioCommand;
use crate::event::DesktopInput;
use crate::keys::KeyUsage;
use crate::protocol::{
    AudioChannels, AudioPacket, AudioSamples, AudioWish, Button, ButtonChange, ButtonState, Codec,
    Coding, ContinuousScroll, Cursor, DisplayWish, Down, Ended, Holds, Key, KeyState,
    KeyboardEnter, LaneOpening, Link as WebLink, Lock, MicWish, MimeType, Point, PointerFrame,
    Representation, Scroll, ScrollPhase, Selection, Told,
};
use crate::session::link::Gate;
use crate::xorshift::Xorshift;
use std::collections::HashSet;
use std::sync::mpsc;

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

    // Displace with a second session.
    let mut second = desk.join().unwrap();

    // ReleaseAll and SessionEnded must ALREADY be queued synchronously before second acts.
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::ReleaseAll);
    assert!(matches!(
        au_rx.try_recv().unwrap(),
        AudioCommand::SessionEnded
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
    desk.set_audio(first.token, AudioWish::On);
    desk.set_mic(first.token, MicWish::On);
    desk.refuse(first.token, "stale");
    desk.leave(first.token);

    assert!(!desk.is_empty());
    assert!(in_rx.try_recv().is_err());
    assert!(au_rx.try_recv().is_err());
    assert!(desk.resize_req.lock().is_none());
    assert_eq!(
        desk.open_link(WebLink::parse("https://example.com").unwrap()),
        Told::Viewer
    );
    assert!(matches!(
        second.control_rx.recv().await,
        Some(Down::Link(_))
    ));
}

#[test]
fn watch_transitions_from_all_states_including_promised_mid_encode() {
    let all_states = [
        Viewer::NotWatching(Holds::Nothing),
        Viewer::NotWatching(Holds::Through(4)),
        Viewer::Watching(Holds::Nothing),
        Viewer::Watching(Holds::Through(7)),
        Viewer::Promised,
        Viewer::Started { through: 9 },
    ];
    for state in all_states {
        for holds in [Holds::Nothing, Holds::Through(42)] {
            assert_eq!(watching(state, holds), Viewer::Watching(holds));
        }
    }

    // Mid-encode Watch(Holds::Nothing) while Promised prevents stale delivery.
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
    assert_eq!(desk.viewer(), Some(Viewer::Promised));

    // Decoder lost mid-encode: viewer sends Watch(Holds::Nothing).
    desk.watch(joined.token, Holds::Nothing);
    assert_eq!(desk.viewer(), Some(Viewer::Watching(Holds::Nothing)));

    // Stale in-flight keyframe/delta completes: must NOT promote or deliver!
    assert_eq!(
        desk.deliver_frame(0, Coding::Key, 100, &[0x12, 0x00, 0x01], true),
        None
    );
    assert_eq!(desk.viewer(), Some(Viewer::Watching(Holds::Nothing)));

    // Next capture plans a fresh keyframe and delivers it cleanly.
    let mut chain = super::Chain { head: Some(0) };
    assert_eq!(chain.audience(desk.look()), super::Audience::Starting);
    assert_eq!(desk.plan(Gate::Open, chain.head), Part::Starts);
    assert_eq!(desk.viewer(), Some(Viewer::Promised));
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
        stopped(Viewer::Promised),
        Viewer::NotWatching(Holds::Nothing)
    );
    assert_eq!(
        planned(Viewer::Watching(Holds::Through(5)), Gate::Open, Some(5)),
        (Part::Sent, Viewer::Started { through: 5 })
    );
    assert_eq!(
        planned(Viewer::Watching(Holds::Through(4)), Gate::Open, Some(5)),
        (Part::Starts, Viewer::Promised)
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

    // Drain audio first (priority over cursor/selection), verifying oldest 4 were shed.
    for expected_pts in 4..(MAX_AUDIO_PACKETS as u64 + 4) {
        let Some(Down::Audio(pkt)) = rx.recv().await else {
            panic!("expected audio packet");
        };
        assert_eq!(pkt.pts_us(), expected_pts);
    }
    assert_eq!(rx.recv().await, Some(Down::Cursor(Cursor::Hidden)));
    assert_eq!(rx.recv().await, Some(Down::Selection(s2)));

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
                        assert_eq!(res, Err(InputRefused("keyboard already entered")));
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
                        Err(InputRefused("key before keyboard_enter"))
                    } else {
                        match (state, model_keys.contains(&usage)) {
                            (KeyState::Pressed, true) => Err(InputRefused("key already held")),
                            (KeyState::Pressed, false) => {
                                model_keys.insert(usage);
                                Ok(())
                            }
                            (KeyState::Repeated, false) => {
                                Err(InputRefused("repeat of unheld key"))
                            }
                            (KeyState::Repeated, true) => Ok(()),
                            (KeyState::Released, false) => {
                                Err(InputRefused("release of unheld key"))
                            }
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
                    // Build a PointerFrame with 1..=3 distinct buttons and optional scroll phase.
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
                        let phase = match rng.below(4) {
                            0 => Some(ScrollPhase::Began),
                            1 => Some(ScrollPhase::Changed),
                            2 => Some(ScrollPhase::Ended),
                            3.. => Some(ScrollPhase::Cancelled),
                        };
                        Some(Scroll::Continuous(
                            ContinuousScroll::new(10, -20, phase).unwrap(),
                        ))
                    } else {
                        None
                    };
                    let frame = PointerFrame::new(
                        Some(Point::new(512, 256).unwrap()),
                        changes.clone(),
                        scroll,
                    )
                    .unwrap();
                    let res = st.on_pointer(&frame);

                    let mut next_buttons = model_buttons.clone();
                    let mut expected = Ok(());
                    for ch in &changes {
                        match (ch.state, next_buttons.contains(&ch.button)) {
                            (ButtonState::Pressed, true) => {
                                expected = Err(InputRefused("button already held"));
                                break;
                            }
                            (ButtonState::Pressed, false) => {
                                next_buttons.insert(ch.button);
                            }
                            (ButtonState::Released, false) => {
                                expected = Err(InputRefused("release of unheld button"));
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
            assert_eq!(st.held_keys(), &model_keys);
            for b in buttons {
                assert_eq!(st.is_button_held(b), model_buttons.contains(&b));
            }
        }
    }
}
