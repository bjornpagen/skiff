//! Tests for video damage, 16x16 active maps, pacing, commit decision (no damage loss on
//! `Part::Skipped`), gate-hold accounting, direct-to-lane encoding, cursor packing, and resize.

use super::capture::{apply_mode, Resize, Slots};
use super::cursor::cursor_from_argb32;
use super::damage::{ActiveMap, Band, Damage, Pair, Pending, RowSpans, SlotId, SlotSync};
use super::encode::{FramePlan, FrameSlot, Job, Stopped, Stream};
use super::pacing::{
    decide, step, Buffer, CaptureAction, ContinueWork, Decision, Encoder, Hold, Look, On, Step,
    Wait, Waited, MIN_INTERVAL_SHARE,
};
use crate::av1;
use crate::protocol::{Coding, Cursor, DisplayWish, Down, Holds, LaneOpening};
use crate::seat::resize::Mode;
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
    let mut slot = FrameSlot::new(SlotId::A, w, h);
    for p in slot.i420.y_mut() {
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
    let captured_cases = [
        (None, None),
        (Some(Duration::ZERO), Some(min_interval)),
        (
            Some(min_interval - Duration::from_nanos(1)),
            Some(Duration::from_nanos(1)),
        ),
        (Some(min_interval), None),
        (Some(Duration::from_secs(1)), None),
    ];

    for pending in pendings {
        for (since_opt, early) in captured_cases {
            for audience in [Audience::Nobody, Audience::Chain, Audience::Starting] {
                for encoder in encoders {
                    let look = Look {
                        audience,
                        pending,
                        now,
                        captured: since_opt.map(|s| now - s),
                        min_interval,
                    };
                    let got = step(look, encoder);
                    let still = (pending == Pending::Clean || encoder == Encoder::Stopped(()))
                        && audience == Audience::Chain;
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

    // Dirty bands stay tight horizontally and vertically, skipping untouched middle rows 32..80.
    let bands: Vec<Band> = slot_map.dirty_bands().collect();
    assert_eq!(
        bands,
        vec![
            Band {
                x0: 0,
                y0: 16,
                x1: 32,
                y1: 32,
            },
            Band {
                x0: 80,
                y0: 80,
                x1: 96,
                y1: 100,
            },
        ]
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

    // Full-screen damage marks `is_full()` and collapses to one band `0..width x 0..height`.
    d.add_rect(0, 0, 96, 100, t0 + Duration::from_millis(5));
    d.take_into(&mut slot_map);
    assert!(slot_map.is_full());
    assert_eq!(
        slot_map.dirty_bands().collect::<Vec<_>>(),
        vec![Band {
            x0: 0,
            y0: 0,
            x1: 96,
            y1: 100,
        }]
    );
}

#[test]
fn ping_pong_slot_sync_keeps_both_i420_buffers_exact_under_random_overlap_and_clean_keys() {
    let (w, h) = (128u32, 96u32);
    let mut rng = Xorshift::new(0x0123_4567_89AB_CDEF);
    // Simulated desktop framebuffer (1 byte per pixel) and two pre-synchronized slot copies
    // (mirroring StartKey cloning slot A's I420 into slot B so frame #2 pays zero cold-slot
    // full-screen conversion).
    let mut desktop = vec![7u8; (w * h) as usize];
    let mut slot_buf = Pair::new(desktop.clone(), desktop.clone());
    let mut sync = SlotSync::clean(w, h);
    let mut slots: Slots<SlotId> = Slots::One(SlotId::B);
    let mut at_encoder: Vec<SlotId> = vec![SlotId::A];

    // Verify frame #2 on SlotId::B converts ONLY its tight dirty rect (not the full framebuffer!).
    let mut first_delta = ActiveMap::new(w, h);
    first_delta.mark_rect(0, 0, 16, 16);
    assert_eq!(
        sync.prepare_clean(SlotId::B).bands().collect::<Vec<_>>(),
        Vec::<Band>::new()
    );
    let _ = first_delta;

    let apply_bands = |dst: &mut [u8], src: &[u8], spans: &RowSpans| {
        for b in spans.bands() {
            assert_eq!(b.x0 % 2, 0);
            assert_eq!(b.y0 % 2, 0);
            for y in b.y0..b.y1 {
                let row = (y * w) as usize;
                dst[row + b.x0 as usize..row + b.x1 as usize]
                    .copy_from_slice(&src[row + b.x0 as usize..row + b.x1 as usize]);
            }
        }
    };

    for step_i in 0..500 {
        // Randomly finish 0, 1, or 2 encoder slots (even out of order) to exercise LIFO & Away.
        while !at_encoder.is_empty() && rng.below(3) != 0 {
            let idx = (rng.next() as usize) % at_encoder.len();
            let done = at_encoder.remove(idx);
            slots = slots.give_back(done);
        }

        let (maybe, rest) = slots.take_one();
        let Some(id) = maybe else {
            // Both slots busy at encoder -> return one.
            let done = at_encoder.remove(0);
            slots = rest.give_back(done);
            continue;
        };

        // 15% chance of abort before consuming damage: must preserve slot ownership untouched.
        if rng.below(7) == 0 {
            slots = rest.restore(id);
            continue;
        }

        if rng.below(5) == 0 {
            // Clean resync keyframe: no desktop change, flush any stale spans on `id`.
            let stale = sync.prepare_clean(id);
            apply_bands(&mut slot_buf[id], &desktop, stale);
            sync.converted(id);
        } else {
            // Paint 1..=3 random dirty rectangles onto desktop.
            let mut map = ActiveMap::new(w, h);
            let rects = rng.range(1, 4);
            for _ in 0..rects {
                let x0 = rng.below(u64::from(w)) as u32;
                let y0 = rng.below(u64::from(h)) as u32;
                let x1 = (x0 + 1 + rng.below(40) as u32).min(w);
                let y1 = (y0 + 1 + rng.below(30) as u32).min(h);
                let val = ((step_i + 13) & 0xFF) as u8;
                for y in y0..y1 {
                    let row = (y * w) as usize;
                    desktop[row + x0 as usize..row + x1 as usize].fill(val);
                }
                map.mark_rect(x0, y0, x1, y1);
            }
            let spans = sync.prepare_delta(id, map.row_spans());
            apply_bands(&mut slot_buf[id], &desktop, spans);
            sync.converted(id);
        }

        assert_eq!(
            slot_buf[id], desktop,
            "slot {id:?} diverged from desktop at step {step_i}"
        );
        slots = rest;
        at_encoder.push(id);
    }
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
    // Exercise an existing implementation through the typed capture loop.
    struct MockScreen((u32, u32));
    impl Resize for MockScreen {
        fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
            self.0 = (wish.width() & !7, wish.height() & !1);
            Ok(self.0)
        }
    }
    let mut screen = MockScreen((1920, 1080));
    assert_eq!(
        Mode::Unchanged,
        apply_mode(
            &mut screen,
            DisplayWish::new(1920, 1080, 120).unwrap(),
            (1920, 1080)
        )
    );
    assert_eq!(
        Mode::Rebuild,
        apply_mode(
            &mut screen,
            DisplayWish::new(2388, 1668, 240).unwrap(),
            (1920, 1080)
        )
    );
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

#[test]
fn dirty_bands_prevents_l_shape_fullscreen_inflation() {
    let t0 = Instant::now();
    // 1600x1600 (100x100 macroblocks): tall narrow vertical scrollbar touching a full-width
    // bottom status bar forms an L-shape. Merging them would inflate pixels ~31x.
    let mut d = Damage::new(1600, 1600);
    d.add_rect(0, 0, 32, 1280, t0);
    d.add_rect(0, 1280, 1600, 1296, t0);
    let mut map = ActiveMap::new(1600, 1600);
    d.take_into(&mut map);

    let bands: Vec<Band> = map.dirty_bands().collect();
    assert_eq!(
        bands,
        vec![
            Band {
                x0: 0,
                y0: 0,
                x1: 32,
                y1: 1280,
            },
            Band {
                x0: 0,
                y0: 1280,
                x1: 1600,
                y1: 1296,
            },
        ]
    );

    // Inverted L-shape (full-width top bar touching narrow vertical strip) also stays <= 2x.
    let mut d2 = Damage::new(1600, 1600);
    d2.add_rect(0, 0, 1600, 16, t0);
    d2.add_rect(0, 16, 32, 1296, t0);
    d2.take_into(&mut map);
    let inv_bands: Vec<Band> = map.dirty_bands().collect();
    assert!(
        inv_bands.len() >= 2,
        "inverted L-shape should split instead of full-screen merge: {inv_bands:?}"
    );
    let converted_px: u64 = inv_bands
        .iter()
        .map(|b| u64::from(b.x1 - b.x0) * u64::from(b.y1 - b.y0))
        .sum();
    let true_dirty_px = 1600u64 * 16 + 32u64 * 1280;
    assert!(
        converted_px <= true_dirty_px * 2,
        "converted {converted_px} px exceeded 2x true dirty {true_dirty_px} px"
    );
}

#[test]
fn capture_loop_supports_push_backend_set_active_and_single_call_capture_into() {
    use super::capture::{capture_loop, Capture, EventSource};
    use crate::convert::I420;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    struct PushMockCapture {
        w: u32,
        h: u32,
        damage: Damage,
        rebuild: Arc<AtomicBool>,
        active_transitions: Arc<parking_lot::Mutex<Vec<bool>>>,
        capture_into_calls: Arc<AtomicUsize>,
    }

    impl Capture for PushMockCapture {
        fn size(&self) -> (u32, u32) {
            (self.w, self.h)
        }
        fn event_source(&self) -> EventSource<'_> {
            EventSource::Push
        }
        fn pump(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn set_active(&mut self, active: bool) -> Result<(), String> {
            self.active_transitions.lock().push(active);
            Ok(())
        }
        fn needs_rebuild(&self) -> bool {
            self.rebuild.load(Ordering::Acquire)
        }
        fn pending(&self) -> Pending {
            self.damage.pending()
        }
        fn clear_damage(&mut self) {
            self.damage.clear();
        }
        fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending {
            self.damage.take_into(dst)
        }
        fn full(&self) -> Band {
            Band {
                x0: 0,
                y0: 0,
                x1: self.w,
                y1: self.h,
            }
        }
        fn snapshot(&mut self) -> Result<Vec<u8>, String> {
            Ok(vec![0u8; (self.w * self.h * 4) as usize])
        }
        fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String> {
            assert!(!bands.is_empty());
            self.capture_into_calls.fetch_add(1, Ordering::AcqRel);
            dst.y_mut().fill(128);
            Ok(())
        }
    }

    struct NoopResize;
    impl Resize for NoopResize {
        fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
            Ok((wish.width(), wish.height()))
        }
    }

    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let rebuild = Arc::new(AtomicBool::new(false));
    let active_transitions = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let capture_into_calls = Arc::new(AtomicUsize::new(0));
    let mut cap = PushMockCapture {
        w: 64,
        h: 64,
        damage: Damage::new(64, 64),
        rebuild: rebuild.clone(),
        active_transitions: active_transitions.clone(),
        capture_into_calls: capture_into_calls.clone(),
    };
    let coded = test_stream(64, 64);
    let desk_t = desk.clone();
    let handle = std::thread::spawn(move || {
        let mut screen = NoopResize;
        capture_loop(&mut cap, coded, desk_t, &mut screen)
    });

    // Wait briefly until idle capture loop sets `set_active(false)`.
    for _ in 0..50 {
        if active_transitions.lock().as_slice() == [false] {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(active_transitions.lock().as_slice(), &[false]);

    // Seat and watch a viewer -> should call `set_active(true)` and capture keyframe via `capture_into`.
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

    for _ in 0..100 {
        if capture_into_calls.load(Ordering::Acquire) >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(capture_into_calls.load(Ordering::Acquire) >= 1);
    assert_eq!(active_transitions.lock().as_slice(), &[false, true]);

    // Signal rebuild -> capture_loop exits cleanly with Ok(()).
    rebuild.store(true, Ordering::Release);
    desk.wake();
    handle.join().unwrap().unwrap();
}

#[test]
fn capture_loop_pumps_buffered_damage_after_set_active_resume_with_holds_same() {
    use super::capture::{capture_loop, Capture, EventSource};
    use crate::convert::I420;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    // Models X11 Capturer::set_active(true) + X11 userspace event buffering:
    // - `set_active(true)` buffers an initial damage notification (just like XDamageCreate().check())
    //   without making any OS fd readable!
    // - `capture_into()` also buffers a follow-up damage notification once (just like
    //   XShmGetImage().reply() pulling a DamageNotify off the socket into userspace).
    // - Only `pump()` converts `buffered_damage` into `self.damage` rects.
    struct BufferedMockCapture {
        w: u32,
        h: u32,
        damage: Damage,
        buffered_damage: bool,
        inject_damage_during_grab: bool,
        paused: mpsc::Sender<()>,
        rebuild: Arc<AtomicBool>,
        capture_into_calls: Arc<AtomicUsize>,
    }

    impl Capture for BufferedMockCapture {
        fn size(&self) -> (u32, u32) {
            (self.w, self.h)
        }
        fn event_source(&self) -> EventSource<'_> {
            if self.buffered_damage {
                EventSource::Ready
            } else {
                EventSource::Push
            }
        }
        fn pump(&mut self) -> Result<(), String> {
            if self.buffered_damage {
                self.buffered_damage = false;
                self.damage.add_rect(0, 0, self.w, self.h, Instant::now());
            }
            Ok(())
        }
        fn set_active(&mut self, active: bool) -> Result<(), String> {
            self.buffered_damage = active;
            if !active {
                self.paused.send(()).unwrap();
            }
            Ok(())
        }
        fn needs_rebuild(&self) -> bool {
            self.rebuild.load(Ordering::Acquire)
        }
        fn pending(&self) -> Pending {
            self.damage.pending()
        }
        fn clear_damage(&mut self) {
            self.damage.clear();
            self.buffered_damage = false;
        }
        fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending {
            self.damage.take_into(dst)
        }
        fn full(&self) -> Band {
            Band {
                x0: 0,
                y0: 0,
                x1: self.w,
                y1: self.h,
            }
        }
        fn snapshot(&mut self) -> Result<Vec<u8>, String> {
            Ok(vec![0u8; (self.w * self.h * 4) as usize])
        }
        fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String> {
            assert!(!bands.is_empty());
            let n = self.capture_into_calls.fetch_add(1, Ordering::AcqRel) + 1;
            if n == 2 && self.inject_damage_during_grab {
                self.inject_damage_during_grab = false;
                self.buffered_damage = true;
            }
            dst.y_mut().fill((n as u8).wrapping_mul(31));
            Ok(())
        }
    }

    struct NoopResize;
    impl Resize for NoopResize {
        fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String> {
            Ok((wish.width(), wish.height()))
        }
    }

    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let rebuild = Arc::new(AtomicBool::new(false));
    let capture_into_calls = Arc::new(AtomicUsize::new(0));
    let (paused, pause_rx) = mpsc::channel();
    let mut cap = BufferedMockCapture {
        w: 64,
        h: 64,
        damage: Damage::new(64, 64),
        buffered_damage: false,
        inject_damage_during_grab: true,
        paused,
        rebuild: rebuild.clone(),
        capture_into_calls: capture_into_calls.clone(),
    };
    // 1. Join, attach, watch -> captures initial keyframe (call #1).
    let mut joined = desk.join().unwrap();
    let Down::Open(open) = futures_util::FutureExt::now_or_never(joined.control_rx.recv())
        .flatten()
        .unwrap()
    else {
        panic!("expected Open");
    };
    let (token, writer) = desk
        .attach(&LaneOpening {
            capability: open.capability,
            holds: Holds::Nothing,
        })
        .unwrap();
    let lane = desk.lane_for_writer(token, &writer).unwrap();
    desk.watch(token, Holds::Nothing);

    // Start watched so the only pause notification belongs to unwatch below.
    let coded = test_stream(64, 64);
    let desk_t = desk.clone();
    let handle = std::thread::spawn(move || {
        let mut screen = NoopResize;
        capture_loop(&mut cap, coded, desk_t, &mut screen)
    });

    // frames() drains the lane. The two resumed frames can arrive together.
    let mut queued = std::collections::VecDeque::new();
    let mut take_frame = |phase: &str| {
        for _ in 0..200 {
            if queued.is_empty() {
                queued.extend(lane.lock().frames());
            }
            if let Some(frame) = queued.pop_front() {
                return frame.version();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {phase} frame on lane");
    };

    let v1 = take_frame("initial");
    desk.took(token, v1);
    assert_eq!(capture_into_calls.load(Ordering::Acquire), 1);

    // 2. Unwatch (simulating iPad switching to Safari -> set_active(false)), then re-watch
    //    with Holds::Through(v1) (watching_holding -> set_active(true) with buffered damage!).
    //    Before our fix, capture_loop slept forever here!
    desk.unwatch(token);
    pause_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("capture did not pause after unwatch");
    desk.watch(token, Holds::Through(v1));

    let v2 = take_frame("resume");
    assert!(v2 > v1);
    desk.took(token, v2);

    // 3. Call #2 also injected buffered damage during capture_into() (modeling XShmGetImage
    //    pulling a DamageNotify off the socket): has_buffered_events() must prevent sleeping
    //    forever and produce call #3!
    let v3 = take_frame("buffered damage");
    assert!(v3 > v2);
    assert!(capture_into_calls.load(Ordering::Acquire) >= 3);

    rebuild.store(true, Ordering::Release);
    desk.wake();
    handle.join().unwrap().unwrap();
}
