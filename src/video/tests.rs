//! Tests for video damage, pacing, gate-hold accounting, direct-to-lane encoding,
//! cursor packing, and resize rebuilding.

use super::capture::{rebuilds_for, Resize};
use super::cursor::cursor_from_argb32;
use super::damage::{Band, Damage};
use super::encode::{Job, Stopped, Stream};
use super::pacing::{
    plan, step, Buffer, Encoder, Hold, Look, On, Plan, Planned, Step, Wait, Waited,
    MIN_INTERVAL_SHARE,
};
use crate::av1;
use crate::convert::I420;
use crate::protocol::{Coding, Cursor, DisplayWish, Down, Holds, LaneOpening};
use crate::seat::{Audience, Chain, Desk, Part, Viewer};
use crate::session::link::Gate;
use crate::xorshift::Xorshift;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn test_stream(w: u32, h: u32) -> av1::Stream {
    av1::Stream::new(
        av1::Shape {
            width: w,
            height: h,
        },
        std::num::NonZeroUsize::MIN,
    )
    .unwrap()
}

fn make_job(w: u32, h: u32, frame: Plan, version: u32, rng: &mut Xorshift) -> Job {
    let mut buf = I420::new(w as usize, h as usize);
    for p in &mut buf.y {
        *p = rng.below(256) as u8;
    }
    Job {
        buf: Box::new(buf),
        version,
        frame,
        origin: Instant::now(),
    }
}

#[test]
fn stopped_thread_finishes_before_drop_returns() {
    for steps in 0..32u32 {
        let (tx, rx) = mpsc::channel();
        drop(
            Stopped::spawn("work", move || {
                for i in 0..steps {
                    tx.send(i).unwrap();
                }
            })
            .unwrap(),
        );
        assert_eq!(rx.try_iter().count(), steps as usize);
    }
}

#[test]
fn encode_loop_delivers_directly_into_seated_lane_and_handles_decoder_resync() {
    let (w, h) = (64u32, 64u32);
    let mut rng = Xorshift::new(0x510e_527f_ade6_82d1);
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let mut joined = desk.join().unwrap();
    let Down::Open(open) = futures_util::FutureExt::now_or_never(joined.control_rx.recv())
        .flatten()
        .unwrap()
    else {
        panic!("expected Open");
    };
    desk.attach(&LaneOpening {
        capability: open.capability,
        holds: Holds::Nothing,
    })
    .unwrap();
    desk.watch(joined.token, Holds::Nothing);

    let mut chain = Chain::default();
    let s = Stream::start(&desk, test_stream(w, h)).unwrap();

    // Frame 0: Keyframe.
    assert_eq!(desk.plan(Gate::Open, chain.head), Part::Starts);
    let v0 = chain.name(desk.next_version());
    s.job_tx
        .send(make_job(w, h, Plan::Key, v0, &mut rng))
        .unwrap();
    s.ret_rx.recv().unwrap();

    // Frames 1..5: Deltas.
    for _ in 0..4 {
        assert_eq!(desk.plan(Gate::Open, chain.head), Part::Sent);
        let v = chain.name(desk.next_version());
        s.job_tx
            .send(make_job(w, h, Plan::Motion, v, &mut rng))
            .unwrap();
        s.ret_rx.recv().unwrap();
        let delivered = desk.with_lane_mut(|l| l.delivered(Instant::now())).unwrap();
        assert!(!delivered.is_empty());
    }

    // Viewer reports decoder loss via Watch(Holds::Nothing) without reopening lane!
    desk.watch(joined.token, Holds::Nothing);
    assert_eq!(desk.viewer(), Some(Viewer::Watching(Holds::Nothing)));
    assert_eq!(desk.plan(Gate::Open, chain.head), Part::Starts);
    let v_key = chain.name(desk.next_version());
    s.job_tx
        .send(make_job(w, h, Plan::Key, v_key, &mut rng))
        .unwrap();
    s.ret_rx.recv().unwrap();

    let frames = desk.with_lane_mut(|l| l.delivered(Instant::now())).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].coding(), Coding::Key);
    assert_eq!(frames[0].version(), v_key);
    assert!(frames[0].av1().starts_with(&av1::TEMPORAL_DELIMITER));
    drop(s);

    let stats = desk.stats();
    assert_eq!(stats["encoded"], 6);
    assert_eq!(stats["keyframes"], 2);
}

#[test]
fn pacing_step_and_plan_obey_wait_priorities() {
    let now = Instant::now() + Duration::from_secs(10);
    let interval = Duration::from_secs_f64(1.0 / 60.0);
    let min_interval = interval.mul_f64(MIN_INTERVAL_SHARE);
    let damages = [
        Damage::None,
        Damage::Rows {
            first: now - Duration::from_millis(3),
            y0: 16,
            y1: 48,
        },
    ];
    let encoders = [
        Encoder::Stopped(()),
        Encoder::Running(Buffer::Home(())),
        Encoder::Running(Buffer::Away),
    ];
    let sinces = [
        Duration::ZERO,
        min_interval - Duration::from_nanos(1),
        min_interval,
        Duration::from_secs(1),
    ];

    for damage in damages {
        for since in sinces {
            for audience in [Audience::Nobody, Audience::Chain, Audience::Starting] {
                for encoder in encoders {
                    let look = Look {
                        audience,
                        damage,
                        now,
                        captured: now - since,
                        min_interval,
                    };
                    let got = step(look, encoder);
                    let still = (damage == Damage::None || encoder == Encoder::Stopped(()))
                        && audience == Audience::Chain;
                    let early = (since < min_interval).then(|| min_interval - since);
                    let want = match (audience, still, early, encoder) {
                        (Audience::Nobody, _, _, _) => Step::Wait(Wait::Gate, encoder),
                        (_, true, _, _) => Step::Wait(Wait::Change, encoder),
                        (_, false, Some(rest), _) => Step::Wait(Wait::Interval { rest }, encoder),
                        (_, false, None, Encoder::Running(Buffer::Away)) => {
                            Step::Wait(Wait::Buffer, encoder)
                        }
                        (_, false, None, Encoder::Running(Buffer::Home(()))) => Step::Capture(()),
                        (_, false, None, Encoder::Stopped(())) => Step::Start(()),
                    };
                    assert_eq!(got, want);
                    if let Step::Wait(w, _) = got {
                        let mut polled = None;
                        w.through(|on, t| polled = Some((on, t)));
                        let expected = match w {
                            Wait::Change | Wait::Gate => (On::Event, None),
                            Wait::Interval { rest } => (On::Wake, Some(rest)),
                            Wait::Buffer => (On::Wake, None),
                        };
                        assert_eq!(polled, Some(expected));
                    }
                }
            }
        }
    }

    assert_eq!(plan(true, None), Planned::Send(Plan::Key));
    assert_eq!(
        plan(false, Some(Band { y0: 0, y1: 16 })),
        Planned::Send(Plan::Motion)
    );
    assert_eq!(plan(false, None), Planned::Empty);
}

#[test]
fn damage_widens_to_even_rows_and_clears_on_take() {
    let t0 = Instant::now();
    let mut d = Damage::None;
    d.add(17, 47, t0);
    d.add(9, 20, t0 + Duration::from_millis(2));
    assert_eq!(d.first(), Some(t0));
    assert_eq!(d.take(101), Some(Band { y0: 8, y1: 48 }));
    assert_eq!(d, Damage::None);
}

#[test]
fn hold_excludes_gate_shut_time_from_pipeline_origin() {
    let t0 = Instant::now();
    let mut hold = Hold::new();
    let draw = t0 + Duration::from_millis(5);
    hold.look(Audience::Nobody, Some(draw), t0 + Duration::from_millis(10));
    hold.look(Audience::Chain, Some(draw), t0 + Duration::from_millis(30));
    let waited = hold.take(Some(draw), t0 + Duration::from_millis(35));
    assert_eq!(
        waited,
        Waited {
            gate: Duration::from_millis(20),
            origin: draw + Duration::from_millis(20),
        }
    );
}

#[test]
fn rebuilds_for_only_when_screen_dimensions_actually_change() {
    struct MockScreen((u32, u32));
    impl Resize for MockScreen {
        fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
            self.0 = (wish.width() & !7, wish.height() & !1);
            Ok(self.0)
        }
    }
    let mut screen = MockScreen((1920, 1080));
    assert!(!rebuilds_for(
        &mut screen,
        DisplayWish::new(1920, 1080, 120).unwrap(),
        (1920, 1080)
    ));
    assert!(rebuilds_for(
        &mut screen,
        DisplayWish::new(2388, 1668, 240).unwrap(),
        (1920, 1080)
    ));
}

#[test]
fn cursor_from_argb32_packs_premultiplied_le_bgra8_without_unpremultiplying() {
    assert_eq!(cursor_from_argb32(0, 0, 0, 0, &[]), Some(Cursor::Hidden));
    // ARGB32 word: A=0x80, R=0x40, G=0x20, B=0x10 -> LE bytes [0x10, 0x20, 0x40, 0x80].
    let words = [0x8040_2010u32, 0xFFFF_0080];
    let Some(Cursor::Image(img)) = cursor_from_argb32(2, 1, 9, 9, &words) else {
        panic!("expected Cursor::Image");
    };
    assert_eq!((img.width(), img.height()), (2, 1));
    assert_eq!((img.hot_x(), img.hot_y()), (1, 0));
    assert_eq!(
        img.bgra(),
        &[0x10, 0x20, 0x40, 0x80, 0x80, 0x00, 0xFF, 0xFF]
    );
}
