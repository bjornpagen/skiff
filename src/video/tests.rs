//! Tests for video damage, 16x16 active maps, pacing, commit decision (no damage loss on
//! `Part::Skipped`), gate-hold accounting, direct-to-lane encoding, cursor packing, and resize.

use super::capture::{rebuilds_for, Resize};
use super::cursor::cursor_from_argb32;
use super::damage::{ActiveMap, Band, Damage, Pending};
use super::encode::{FramePlan, FrameSlot, Job, Stopped, Stream};
use super::pacing::{
    decide, step, Buffer, CaptureAction, ContinueWork, Decision, Encoder, Hold, Look, On, Step,
    Wait, Waited, MIN_INTERVAL_SHARE,
};
use crate::av1;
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

fn make_job(
    w: u32,
    h: u32,
    plan: FramePlan,
    partial_rect: Option<(u32, u32, u32, u32)>,
    version: u32,
    rng: &mut Xorshift,
) -> Job {
    let mut slot = FrameSlot::new(w, h);
    for p in &mut slot.i420.y {
        *p = rng.below(256) as u8;
    }
    if let Some((l, t, r, b)) = partial_rect {
        slot.active_map.mark_rect(l, t, r, b);
    } else {
        slot.active_map.mark_rect(0, 0, w, h);
    }
    Job {
        slot: Box::new(slot),
        version,
        plan,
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
        .send(make_job(w, h, FramePlan::Key, None, v0, &mut rng))
        .unwrap();
    s.ret_rx.recv().unwrap();

    // Frames 1..5: mix of partial active-map deltas and full-screen deltas.
    for i in 0..4 {
        assert_eq!(desk.plan(Gate::Open, chain.head), Part::Sent);
        let v = chain.name(desk.next_version());
        let rect = if i % 2 == 0 {
            Some((0, 0, 32, 32))
        } else {
            None
        };
        s.job_tx
            .send(make_job(w, h, FramePlan::Delta, rect, v, &mut rng))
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
        .send(make_job(w, h, FramePlan::Key, None, v_key, &mut rng))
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
fn pacing_step_and_decide_obey_wait_priorities_and_preserve_damage_on_skip() {
    let now = Instant::now() + Duration::from_secs(10);
    let interval = Duration::from_secs_f64(1.0 / f64::from(super::FRAMERATE));
    let min_interval = interval.mul_f64(MIN_INTERVAL_SHARE);
    let dirty = Pending::Dirty {
        first: now - Duration::from_millis(3),
    };
    let pendings = [Pending::Clean, dirty];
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

    for pending in pendings {
        for since in sinces {
            for audience in [Audience::Nobody, Audience::Chain, Audience::Starting] {
                for encoder in encoders {
                    let look = Look {
                        audience,
                        pending,
                        now,
                        captured: now - since,
                        min_interval,
                    };
                    let got = step(look, encoder);
                    let still = (pending == Pending::Clean || encoder == Encoder::Stopped(()))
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

    // Exhaustive `decide` verification: `Part::Skipped` ALWAYS aborts without taking damage!
    assert_eq!(
        decide::<()>(CaptureAction::Start, Part::Starts, Pending::Clean),
        Decision::StartKey
    );
    assert_eq!(
        decide::<()>(CaptureAction::Start, Part::Starts, dirty),
        Decision::StartKey
    );
    assert_eq!(
        decide::<()>(CaptureAction::Start, Part::Skipped, dirty),
        Decision::Abort(Encoder::Stopped(()))
    );
    assert_eq!(
        decide::<()>(CaptureAction::Start, Part::Sent, dirty),
        Decision::Abort(Encoder::Stopped(()))
    );
    assert_eq!(
        decide(CaptureAction::Continue(42u32), Part::Skipped, dirty),
        Decision::Abort(Encoder::Running(Buffer::Home(42u32)))
    );
    assert_eq!(
        decide(CaptureAction::Continue(42u32), Part::Sent, Pending::Clean),
        Decision::Abort(Encoder::Running(Buffer::Home(42u32)))
    );
    assert_eq!(
        decide(CaptureAction::Continue(42u32), Part::Starts, Pending::Clean),
        Decision::Continue(42u32, ContinueWork::KeyClean)
    );
    assert_eq!(
        decide(CaptureAction::Continue(42u32), Part::Starts, dirty),
        Decision::Continue(42u32, ContinueWork::KeyWithDamage)
    );
    assert_eq!(
        decide(CaptureAction::Continue(42u32), Part::Sent, dirty),
        Decision::Continue(42u32, ContinueWork::Delta)
    );
}

#[test]
fn damage_populates_16x16_activemap_coalesces_dirty_bands_and_swaps_zero_alloc() {
    let t0 = Instant::now();
    // Non-multiple-of-16 height (100 = 6*16 + 4 -> 7 MB rows) and width (96 = 6 MB cols).
    let mut d = Damage::new(96, 100);
    let mut slot_map = ActiveMap::new(96, 100);
    assert_eq!(d.pending(), Pending::Clean);

    // Two disjoint rects: top-left (rows 17..30 -> MB row 1) and bottom-right (rows 85..100 -> MB rows 5..7).
    d.add_rect(5, 17, 20, 30, t0);
    d.add_rect(80, 85, 96, 100, t0 + Duration::from_millis(2));
    assert_eq!(d.pending(), Pending::Dirty { first: t0 });

    let taken = d.take_into(&mut slot_map);
    assert_eq!(taken, Pending::Dirty { first: t0 });
    assert_eq!(d.pending(), Pending::Clean);
    assert!(!slot_map.is_empty());
    assert!(!slot_map.is_full());

    // Dirty bands stay disjoint (skipping untouched middle rows 32..80!) and clamp at height.
    let bands: Vec<Band> = slot_map.dirty_bands().collect();
    assert_eq!(
        bands,
        vec![Band { y0: 16, y1: 32 }, Band { y0: 80, y1: 100 }]
    );

    // Exact 16x16 active map cells: cols=6, rows=7.
    let m = slot_map.as_ref();
    assert_eq!((m.cols, m.rows), (6, 7));
    let cell = |r: usize, c: usize| m.cells[r * 6 + c];
    // Rect 1: x in 5..20 -> cols 0..2, y in 17..30 -> row 1.
    assert_eq!(cell(1, 0), 1);
    assert_eq!(cell(1, 1), 1);
    assert_eq!(cell(1, 2), 0);
    // Untouched middle row 3 is all zero.
    assert!(m.cells[3 * 6..4 * 6].iter().all(|&b| b == 0));
    // Rect 2: x in 80..96 -> col 5, y in 85..100 -> rows 5..7.
    assert_eq!(cell(5, 5), 1);
    assert_eq!(cell(6, 5), 1);
    assert_eq!(cell(5, 4), 0);

    // Clear resets pending damage cleanly without allocating.
    d.add_rect(0, 0, 16, 16, t0 + Duration::from_millis(3));
    assert_eq!(
        d.pending(),
        Pending::Dirty {
            first: t0 + Duration::from_millis(3)
        }
    );
    d.clear();
    assert_eq!(d.pending(), Pending::Clean);

    // Full-screen damage marks `is_full()` and collapses to one band `0..height`.
    d.add_rect(0, 0, 96, 100, t0 + Duration::from_millis(5));
    d.take_into(&mut slot_map);
    assert!(slot_map.is_full());
    assert_eq!(
        slot_map.dirty_bands().collect::<Vec<_>>(),
        vec![Band { y0: 0, y1: 100 }]
    );
}

#[test]
fn hold_excludes_gate_shut_time_from_pipeline_origin() {
    let t0 = Instant::now();
    let mut hold = Hold::new();
    let draw = Pending::Dirty {
        first: t0 + Duration::from_millis(5),
    };
    hold.look(Audience::Nobody, draw, t0 + Duration::from_millis(10));
    hold.look(Audience::Chain, draw, t0 + Duration::from_millis(30));
    let waited = hold.take(draw, t0 + Duration::from_millis(35));
    assert_eq!(
        waited,
        Waited {
            gate: Duration::from_millis(20),
            origin: t0 + Duration::from_millis(25),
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
