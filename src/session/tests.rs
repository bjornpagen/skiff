//! End-to-end Unix socket tests for the single-seat protobuf control & lane protocol.

use super::control::connection;
use crate::audio::AudioCommand;
use crate::backend::ClipboardSink;
use crate::event::DesktopInput;
use crate::keys::KeyUsage;
use crate::protocol::{
    Answer, AudioChannels, AudioPacket, AudioSamples, ButtonState, Capability, Coding, ContactPose,
    Deliver, DisplayWish, Down, Ended, Frame, Framer, Holds, HoverPose, Key, KeyState,
    KeyboardEnter, LaneOpening, MimeType, OpenTarget, Opening, Point, Representation, Selection,
    StreamWish, SurfaceAction, SurfaceShow, TabletButton, TabletButtonChange, TabletButtons,
    TabletFrame, TabletGesture, TabletPose, TabletPoses, TabletProximityIn, TabletTool,
    TabletUpdate, Told, Up, Url, WatchState, WireMessage as _,
};
use crate::seat::{Desk, Viewer};
use parking_lot::Mutex;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

struct Peer {
    socket: UnixStream,
    framer: Framer,
}

impl Peer {
    async fn open(desk: &Arc<Desk>) -> Self {
        let (mut client, server) = UnixStream::pair().unwrap();
        tokio::spawn(connection(server, desk.clone()));
        client
            .write_all(&Opening::Join.encode_framed().unwrap())
            .await
            .unwrap();
        Self {
            socket: client,
            framer: Framer::new(),
        }
    }

    async fn next_down(&mut self) -> Option<Down> {
        loop {
            if let Some(payload) = self.framer.next_frame().unwrap() {
                return Some(Down::decode(payload).unwrap());
            }
            let mut buf = [0u8; 4096];
            let n = self.socket.read(&mut buf).await.unwrap();
            if n == 0 {
                return None;
            }
            self.framer.push(&buf[..n]);
        }
    }

    async fn open_greeted(&mut self) -> Capability {
        let Some(Down::Open(open)) = self.next_down().await else {
            panic!("expected Down::Open first");
        };
        assert!(open.schema.is_current());
        open.capability
    }

    async fn send_up(&mut self, up: Up) {
        self.socket
            .write_all(&up.encode_framed().unwrap())
            .await
            .unwrap();
    }

    async fn silent(&mut self) -> bool {
        settle().await;
        let mut buf = [0u8; 1];
        matches!(self.socket.try_read(&mut buf), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
            && self.framer.next_frame().unwrap().is_none()
    }
}

async fn settle() {
    for _ in 0..80 {
        tokio::task::yield_now().await;
    }
}

async fn open_lane(desk: &Arc<Desk>, opening: &LaneOpening) -> UnixStream {
    let (mut client, server) = UnixStream::pair().unwrap();
    tokio::spawn(super::lane::lane(server, desk.clone()));
    client
        .write_all(&opening.encode_framed().unwrap())
        .await
        .unwrap();
    client
}

async fn next_lane_frame(lane: &mut UnixStream, framer: &mut Framer) -> Frame {
    loop {
        if let Some(payload) = framer.next_frame().unwrap() {
            return Frame::decode(payload).unwrap();
        }
        let mut buf = [0u8; 8192];
        let n = lane.read(&mut buf).await.unwrap();
        assert!(n > 0, "lane ended unexpectedly");
        framer.push(&buf[..n]);
    }
}

async fn read_to_eof(stream: &mut UnixStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return out,
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
}

async fn ask_query(desk: &Arc<Desk>, opening: Opening) -> Answer {
    let (mut client, server) = UnixStream::pair().unwrap();
    tokio::spawn(connection(server, desk.clone()));
    client
        .write_all(&opening.encode_framed().unwrap())
        .await
        .unwrap();
    client.shutdown().await.unwrap();
    let raw = read_to_eof(&mut client).await;
    let (ans, rest) = Answer::decode_framed(&raw).unwrap();
    assert!(rest.is_empty());
    ans
}

#[tokio::test]
async fn displacement_flushes_ended_displaced_over_real_socket_and_closes_old_lane() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let (in_tx, in_rx) = mpsc::channel();
    desk.set_input(Some(in_tx));

    let mut first = Peer::open(&desk).await;
    let cap1 = first.open_greeted().await;
    let mut lane1 = open_lane(
        &desk,
        &LaneOpening {
            capability: cap1.clone(),
            holds: Holds::Nothing,
        },
    )
    .await;
    assert_eq!(first.next_down().await, Some(Down::LaneAttached));

    // Press a key on the first session.
    first
        .send_up(Up::KeyboardEnter(
            KeyboardEnter::new(vec![], vec![]).unwrap(),
        ))
        .await;
    first
        .send_up(Up::Key(Key {
            usage: KeyUsage::KeyA,
            state: KeyState::Pressed,
        }))
        .await;
    settle().await;
    assert!(matches!(
        in_rx.try_recv().unwrap(),
        DesktopInput::KeyboardEnter(_)
    ));
    assert!(matches!(in_rx.try_recv().unwrap(), DesktopInput::Key(_)));

    // Second viewer joins -> displaces first!
    let mut second = Peer::open(&desk).await;
    let cap2 = second.open_greeted().await;
    assert_ne!(cap1, cap2);

    // First session receives Down::Ended(Displaced) flushed cleanly, then EOF.
    assert_eq!(first.next_down().await, Some(Down::Ended(Ended::Displaced)));
    assert_eq!(first.next_down().await, None);

    // First session's lane closes cleanly with zero extra bytes.
    assert!(read_to_eof(&mut lane1).await.is_empty());

    // ReleaseAll was delivered synchronously to input thread on displacement.
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::ReleaseAll);

    // Old capability is refused on lane socket.
    let mut stale_lane = open_lane(
        &desk,
        &LaneOpening {
            capability: cap1,
            holds: Holds::Nothing,
        },
    )
    .await;
    assert!(read_to_eof(&mut stale_lane).await.is_empty());
}

#[tokio::test]
async fn protocol_input_violation_flushes_ended_refused_and_releases_inputs() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let (in_tx, in_rx) = mpsc::channel();
    desk.set_input(Some(in_tx));

    let mut peer = Peer::open(&desk).await;
    let _cap = peer.open_greeted().await;

    // Key without KeyboardEnter must be refused cleanly.
    peer.send_up(Up::Key(Key {
        usage: KeyUsage::KeyA,
        state: KeyState::Pressed,
    }))
    .await;

    let Some(Down::Ended(Ended::Refused(detail))) = peer.next_down().await else {
        panic!("expected Down::Ended(Refused)");
    };
    assert_eq!(detail.detail(), "key before keyboard_enter");
    assert_eq!(peer.next_down().await, None);
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::ReleaseAll);
    assert!(desk.is_empty());
}

#[tokio::test]
async fn lane_carries_protobuf_frames_and_took_wakes_capture() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let mut peer = Peer::open(&desk).await;
    let cap = peer.open_greeted().await;
    let mut lane = open_lane(
        &desk,
        &LaneOpening {
            capability: cap,
            holds: Holds::Nothing,
        },
    )
    .await;
    assert_eq!(peer.next_down().await, Some(Down::LaneAttached));

    peer.send_up(Up::Watch(WatchState::Watching(Holds::Nothing)))
        .await;
    settle().await;
    assert_eq!(desk.viewer(), Some(Viewer::Watching(Holds::Nothing)));

    assert_eq!(
        desk.plan(super::link::Gate::Open, None),
        crate::seat::Part::Starts
    );
    assert!(desk
        .deliver_frame(7, Coding::Key, 350, &[0x12, 0x00, 0xAB], true)
        .is_some());

    let mut framer = Framer::new();
    let frame = next_lane_frame(&mut lane, &mut framer).await;
    assert_eq!(frame.version(), 7);
    assert_eq!(frame.coding(), Coding::Key);
    assert_eq!(frame.pipe_us(), 350);
    assert_eq!(frame.av1(), &[0x12, 0x00, 0xAB]);

    desk.drain_wake();
    peer.send_up(Up::Took(7)).await;
    settle().await;
    let mut wake_fd = [nix::poll::PollFd::new(
        desk.waker.waitable(),
        nix::poll::PollFlags::POLLIN,
    )];
    assert!(nix::poll::poll(&mut wake_fd, nix::poll::PollTimeout::ZERO).unwrap() > 0);
}

#[tokio::test(start_paused = true)]
async fn a_still_desktop_sends_nothing_after_open() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let mut peer = Peer::open(&desk).await;
    let cap = peer.open_greeted().await;
    let lane = open_lane(
        &desk,
        &LaneOpening {
            capability: cap,
            holds: Holds::Nothing,
        },
    )
    .await;
    assert_eq!(peer.next_down().await, Some(Down::LaneAttached));
    peer.send_up(Up::Watch(WatchState::Watching(Holds::Nothing)))
        .await;
    assert!(peer.silent().await);
    tokio::time::advance(Duration::from_secs(600)).await;
    assert!(peer.silent().await);
    let mut buf = [0u8; 1];
    assert!(
        matches!(lane.try_read(&mut buf), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[tokio::test]
async fn queries_use_opening_and_answer_and_respect_single_seat() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();

    // Stats with empty seat.
    let Answer::StatsJson(stats_empty) = ask_query(&desk, Opening::Stats).await else {
        panic!("expected StatsJson");
    };
    let parsed: serde_json::Value = serde_json::from_str(stats_empty.as_str()).unwrap();
    assert!(parsed["session"].is_null());

    // Open external with empty seat returns Told::Nobody.
    let external = OpenTarget::External(Url::parse("https://example.com/docs").unwrap());
    assert_eq!(
        ask_query(&desk, Opening::Open(external.clone())).await,
        Answer::Told(Told::Nobody)
    );

    // Open surface with empty seat queues it (Told::Viewer) and delivers automatically on join.
    let queued_surface = OpenTarget::Surface(SurfaceAction::Show(SurfaceShow::url_only(
        Url::parse("http://queued.localhost/brief.html").unwrap(),
    )));
    assert_eq!(
        ask_query(&desk, Opening::Open(queued_surface.clone())).await,
        Answer::Told(Told::Viewer)
    );
    let Answer::StatsJson(stats_queued) = ask_query(&desk, Opening::Stats).await else {
        panic!("expected StatsJson");
    };
    let parsed_queued: serde_json::Value = serde_json::from_str(stats_queued.as_str()).unwrap();
    assert_eq!(parsed_queued["pending_surfaces"], 1);

    // Seat a viewer -> receives the queued surface immediately after Open, then live opens.
    let mut peer = Peer::open(&desk).await;
    let _cap = peer.open_greeted().await;
    assert_eq!(
        peer.next_down().await,
        Some(Down::OpenTarget(queued_surface))
    );
    assert_eq!(
        ask_query(&desk, Opening::Open(external.clone())).await,
        Answer::Told(Told::Viewer)
    );
    assert_eq!(peer.next_down().await, Some(Down::OpenTarget(external)));

    let surface_show = OpenTarget::Surface(SurfaceAction::Show(SurfaceShow::url_only(
        Url::parse("https://example.com/app").unwrap(),
    )));
    assert_eq!(
        ask_query(&desk, Opening::Open(surface_show.clone())).await,
        Answer::Told(Told::Viewer)
    );
    assert_eq!(peer.next_down().await, Some(Down::OpenTarget(surface_show)));

    // Unverified caller target/origin are stripped before reaching the viewer.
    let forged_show = OpenTarget::Surface(SurfaceAction::Show(
        SurfaceShow::new(
            Url::parse("https://example.com/forged").unwrap(),
            std::num::NonZeroU64::new(0xDEAD_BEEF),
            Some("spoofed-title".into()),
        )
        .unwrap(),
    ));
    assert_eq!(
        ask_query(&desk, Opening::Open(forged_show)).await,
        Answer::Told(Told::Viewer)
    );
    assert_eq!(
        peer.next_down().await,
        Some(Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(
            SurfaceShow::url_only(Url::parse("https://example.com/forged").unwrap()),
        ))))
    );

    // Verified WindowResolver translates raw native ID into an opaque reply token + origin title.
    struct MockResolver;
    impl crate::backend::WindowResolver for MockResolver {
        fn resolve_origin(&self, raw_window_id: u64) -> Option<crate::backend::ResolvedWindow> {
            (raw_window_id == 0x0240_0007).then(|| crate::backend::ResolvedWindow {
                native_id: 0x0240_0007,
                title: Some("  agent-1\n— bash  ".into()),
            })
        }
    }
    desk.set_window_resolver(Arc::new(MockResolver));
    let verified_req = OpenTarget::Surface(SurfaceAction::Show(
        SurfaceShow::new(
            Url::parse("https://example.com/origin").unwrap(),
            std::num::NonZeroU64::new(0x0240_0007),
            Some("caller-supplied-ignored".into()),
        )
        .unwrap(),
    ));
    assert_eq!(
        ask_query(&desk, Opening::Open(verified_req)).await,
        Answer::Told(Told::Viewer)
    );
    let Some(Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Show(delivered)))) =
        peer.next_down().await
    else {
        panic!("expected Down::OpenTarget(Surface::Show)");
    };
    assert_eq!(delivered.url().as_str(), "https://example.com/origin");
    let token = delivered.target().expect("opaque daemon reply token");
    assert_ne!(token.get(), 0x0240_0007, "raw native ID must never leak");
    assert_eq!(delivered.origin(), Some("agent-1 — bash"));
    assert_eq!(
        desk.surface_targets().lock().lookup(token),
        Some(0x0240_0007)
    );

    let surface_dismiss = OpenTarget::Surface(SurfaceAction::Dismiss);
    assert_eq!(
        ask_query(&desk, Opening::Open(surface_dismiss.clone())).await,
        Answer::Told(Told::Viewer)
    );
    assert_eq!(
        peer.next_down().await,
        Some(Down::OpenTarget(surface_dismiss))
    );

    // Screenshot answered via capture wake.
    let cap_desk = desk.clone();
    std::thread::spawn(move || {
        let mut wake = [nix::poll::PollFd::new(
            cap_desk.waker.waitable(),
            nix::poll::PollFlags::POLLIN,
        )];
        loop {
            let snaps = std::mem::take(&mut *cap_desk.snapshots.lock());
            if !snaps.is_empty() {
                let shot = Arc::new(super::query::Snapshot {
                    width: 2,
                    height: 2,
                    bgrx: vec![
                        10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 1, 2, 3, 255,
                    ],
                });
                for tx in snaps {
                    let _ = tx.send(shot.clone());
                }
                return;
            }
            let _ = nix::poll::poll(&mut wake, nix::poll::PollTimeout::NONE);
            cap_desk.drain_wake();
        }
    });
    let Answer::Png(png) = ask_query(&desk, Opening::Screenshot).await else {
        panic!("expected Answer::Png");
    };
    assert_eq!(&png.as_bytes()[..8], b"\x89PNG\r\n\x1a\n");
}

#[tokio::test]
async fn audio_and_mic_commands_travel_on_control_stream() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let (au_tx, au_rx) = mpsc::channel();
    desk.set_audio_cmd(Some(au_tx));

    let mut peer = Peer::open(&desk).await;
    let _cap = peer.open_greeted().await;

    peer.send_up(Up::Audio(StreamWish::On)).await;
    peer.send_up(Up::Mic(StreamWish::On)).await;
    let pkt =
        AudioPacket::new(10_000, AudioSamples::Ms20, AudioChannels::Mono, vec![0xF8]).unwrap();
    peer.send_up(Up::MicPacket(pkt.clone())).await;
    peer.send_up(Up::Display(DisplayWish::new(2388, 1668, 240).unwrap()))
        .await;
    settle().await;

    assert!(matches!(
        au_rx.try_recv().unwrap(),
        AudioCommand::SetAudio(_, StreamWish::On)
    ));
    assert!(matches!(
        au_rx.try_recv().unwrap(),
        AudioCommand::SetMic(_, StreamWish::On)
    ));
    assert!(matches!(
        au_rx.try_recv().unwrap(),
        AudioCommand::MicPacket(_, _)
    ));
    assert_eq!(
        desk.begin_resize().map(|request| request.wish),
        Some(DisplayWish::new(2388, 1668, 240).unwrap())
    );
}

#[tokio::test]
async fn control_routes_tablet_through_input_state_and_selection_to_clipboard_sink() {
    struct RecClip(Mutex<Vec<Selection>>);
    impl ClipboardSink for RecClip {
        fn set_selection(&self, selection: Selection) {
            self.0.lock().push(selection);
        }
    }

    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let (in_tx, in_rx) = mpsc::channel();
    desk.set_input(Some(in_tx));
    let clip = Arc::new(RecClip(Mutex::new(Vec::new())));
    desk.set_clipboard(Some(clip.clone()));

    let mut peer = Peer::open(&desk).await;
    let _cap = peer.open_greeted().await;

    let sel = Selection::new(vec![Representation::text(
        MimeType::parse("text/plain").unwrap(),
        "clipboard-via-sink",
    )
    .unwrap()])
    .unwrap();
    peer.send_up(Up::Selection(sel.clone())).await;

    let gesture = TabletFrame::Gesture(TabletGesture::DoubleTap);
    let hover = TabletPose::Hover(
        HoverPose::new(Point::new(1000, 2000).unwrap(), 512, 0, 0, 0, 0).unwrap(),
    );
    let contact = TabletPose::Contact(
        ContactPose::new(Point::new(1024, 2048).unwrap(), 4096, 0, 0, 0, 4_167).unwrap(),
    );
    let prox_in = TabletFrame::ProximityIn(TabletProximityIn {
        tool: TabletTool::Pen,
        pose: hover,
    });
    let update = TabletFrame::Update(TabletUpdate::Poses(
        TabletPoses::new(
            vec![contact],
            vec![TabletButtonChange {
                button: TabletButton::Stylus,
                state: ButtonState::Pressed,
            }],
        )
        .unwrap(),
    ));
    peer.send_up(Up::Tablet(gesture.clone())).await;
    peer.send_up(Up::Tablet(prox_in.clone())).await;
    peer.send_up(Up::Tablet(update.clone())).await;
    settle().await;

    assert_eq!(clip.0.lock().as_slice(), &[sel]);
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::Tablet(gesture));
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::Tablet(prox_in));
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::Tablet(update));

    // Invalid tablet transition (double Stylus press) refuses and releases all inputs.
    peer.send_up(Up::Tablet(TabletFrame::Update(TabletUpdate::Buttons(
        TabletButtons::new(vec![TabletButtonChange {
            button: TabletButton::Stylus,
            state: ButtonState::Pressed,
        }])
        .unwrap(),
    ))))
    .await;
    let Some(Down::Ended(Ended::Refused(detail))) = peer.next_down().await else {
        panic!("expected Down::Ended(Refused)");
    };
    assert_eq!(detail.detail(), "tablet button already held");
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::ReleaseAll);
    assert!(desk.is_empty());
}

#[tokio::test]
async fn selection_synchronizes_before_following_paste_input() {
    struct SyncingClip {
        order: Arc<Mutex<Vec<&'static str>>>,
    }
    impl ClipboardSink for SyncingClip {
        fn set_selection(&self, _selection: Selection) {
            // Simulate backend ownership round-trip before returning.
            std::thread::sleep(Duration::from_millis(15));
            self.order.lock().push("selection_owned");
        }
    }

    let order = Arc::new(Mutex::new(Vec::new()));
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let (in_tx, in_rx) = mpsc::channel();
    desk.set_input(Some(in_tx));
    desk.set_clipboard(Some(Arc::new(SyncingClip {
        order: order.clone(),
    })));

    let input_order = order.clone();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let consumer = std::thread::spawn(move || {
        while let Ok(ev) = in_rx.recv() {
            if matches!(ev, DesktopInput::Key(_)) {
                input_order.lock().push("paste_key");
                let _ = done_tx.send(());
                break;
            }
        }
    });

    let mut peer = Peer::open(&desk).await;
    let _cap = peer.open_greeted().await;

    let sel = Selection::new(vec![Representation::text(
        MimeType::parse("text/plain").unwrap(),
        "fresh-from-safari",
    )
    .unwrap()])
    .unwrap();
    // Send Selection and paste key back-to-back in one write.
    let mut batch = Up::Selection(sel).encode_framed().unwrap();
    batch.extend(
        Up::KeyboardEnter(KeyboardEnter::new(vec![KeyUsage::ControlLeft], vec![]).unwrap())
            .encode_framed()
            .unwrap(),
    );
    batch.extend(
        Up::Key(Key {
            usage: KeyUsage::KeyV,
            state: KeyState::Pressed,
        })
        .encode_framed()
        .unwrap(),
    );
    peer.socket.write_all(&batch).await.unwrap();
    done_rx.await.unwrap();
    consumer.join().unwrap();

    assert_eq!(
        order.lock().as_slice(),
        &["selection_owned", "paste_key"],
        "clipboard ownership must complete before a back-to-back paste key reaches the input thread"
    );
}

#[tokio::test]
async fn deliver_forwards_without_keyboard_enter() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let (in_tx, in_rx) = mpsc::channel();
    desk.set_input(Some(in_tx));

    let mut peer = Peer::open(&desk).await;
    let _cap = peer.open_greeted().await;

    let d_text = Deliver::text("atomic handoff", true).unwrap();
    let d_targeted = Deliver::text("reply to origin", true)
        .unwrap()
        .with_target(std::num::NonZeroU64::new(7));
    let d_png = Deliver::png(vec![0x89, 0x50, 0x4e, 0x47], false).unwrap();
    peer.send_up(Up::Deliver(d_text.clone())).await;
    peer.send_up(Up::Deliver(d_targeted.clone())).await;
    peer.send_up(Up::Deliver(d_png.clone())).await;
    settle().await;

    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::Deliver(d_text));
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::Deliver(d_targeted));
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::Deliver(d_png));
    assert!(!desk.is_empty());
}

#[tokio::test]
async fn control_writer_overflow_vacates_seat_immediately_without_zombie_reader() {
    let desk = Desk::new(crate::seat::tests::test_codec()).unwrap();
    let (in_tx, in_rx) = mpsc::channel();
    desk.set_input(Some(in_tx));

    // Open a control session whose client NEVER reads from the socket.
    let (mut client, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(connection(server, desk.clone()));
    client
        .write_all(&Opening::Join.encode_framed().unwrap())
        .await
        .unwrap();
    settle().await;
    assert!(!desk.is_empty());

    // Overflow the discrete control sink by flooding Down::OpenTarget messages while client stalls.
    // Even if OS socket buffer absorbs some messages, closing client's read half triggers EPIPE
    // or overflow immediately; here we drop the client's read side via write shutdown/flood
    // by sending MAX_DISCRETE + 2 targets synchronously before yielding so ControlSink overflows.
    let target = OpenTarget::External(Url::parse("https://example.com/overflow").unwrap());
    for _ in 0..=crate::seat::sink::MAX_DISCRETE + 4 {
        let _ = desk.open_target(target.clone());
    }

    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("overflowed control session must exit promptly instead of hanging as a zombie")
        .unwrap();
    assert!(desk.is_empty());
    assert_eq!(in_rx.try_recv().unwrap(), DesktopInput::ReleaseAll);
}

#[test]
fn opening_errors_preserve_protocol_and_io_causes() {
    use super::OpeningError;
    use crate::protocol::ProtocolError;
    use std::error::Error;

    let err = OpeningError::from(ProtocolError::UnknownField);
    assert_eq!(
        err.source().unwrap().downcast_ref::<ProtocolError>(),
        Some(&ProtocolError::UnknownField)
    );
    assert_eq!(err.to_string(), "unknown field or closed enum value");
    let io = OpeningError::from(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
    assert!(matches!(io, OpeningError::Io(e) if e.kind() == std::io::ErrorKind::BrokenPipe));
    assert_eq!(OpeningError::ControlEof.to_string(), "EOF before Opening");
    assert_eq!(OpeningError::LaneEof.to_string(), "EOF before LaneOpening");
}

#[tokio::test]
async fn query_ask_rejects_mismatched_answer_variant() {
    let (client, mut server) = UnixStream::pair().unwrap();
    let reply_task = tokio::spawn(async move {
        let mut buf = [0u8; 256];
        let _ = server.read(&mut buf).await;
        let wrong = Answer::Told(Told::Viewer).encode_framed().unwrap();
        server.write_all(&wrong).await.unwrap();
        server.shutdown().await.unwrap();
    });
    let mut out = Vec::new();
    let err = super::query::ask(Opening::Stats, client, &mut out)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    reply_task.await.unwrap();
}

#[test]
fn runtime_folder_validation_and_private_file_permissions() {
    use super::{Runtime, Untrusted};
    use std::os::unix::fs::PermissionsExt;

    let base = std::env::temp_dir().join(format!("skiff-runtime-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir(&base).unwrap();
    let dir = base.join("run");
    std::fs::create_dir(&dir).unwrap();

    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o710)).unwrap();
    let rt = Runtime::open(dir.clone()).unwrap();
    let sockets = rt.sockets();
    assert_eq!(sockets.control, rt.control());
    assert_eq!(sockets.lane, dir.join("lane-stream"));
    super::private_file(&rt.keymap(), b"92 109").unwrap();
    let mode = std::fs::metadata(rt.keymap()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // Symlink target must be rejected via O_NOFOLLOW.
    let target = base.join("target");
    std::fs::write(&target, b"keep").unwrap();
    let sym = dir.join("sym");
    std::os::unix::fs::symlink(&target, &sym).unwrap();
    assert!(super::private_file(&sym, b"overwrite").is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"keep");

    // Group-writable directory must be rejected (0o022 check).
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o730)).unwrap();
    assert!(matches!(
        Runtime::open(dir.clone()),
        Err(Untrusted::OthersWrite(0o730))
    ));

    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
        Runtime::open(dir.clone()),
        Err(Untrusted::OthersWrite(0o777))
    ));
    std::fs::remove_dir_all(&base).unwrap();
}
