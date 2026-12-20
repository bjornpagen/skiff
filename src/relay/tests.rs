//! Comprehensive unit, property, security, and end-to-end tests for `skiff relay`.

use super::{access, envelope, headers, http, lane, session, ssh, ws, Flags, FLAGS};
use crate::protocol::{
    decode_from_page, decode_to_page, encode_down, encode_frame, encode_from_page,
    encode_lane_opening, encode_to_page, encode_up, encode_varint, read_frame, write_frame,
    AudioChannels, AudioPacket, AudioSamples, AudioStatus, Capability, Codec, Coding, Cursor,
    Deliver, Down, Ended, Failure, Frame, FromPage, Holds, LaneOpening, MimeType, Open, OpenTarget,
    ProtocolError, RelayEnded, Representation, SchemaDigest, Selection, StreamWish, SurfaceAction,
    TabletFrame, ToPage, Up, Url, WatchState, WireMessage, MAX_MESSAGE,
};
use crate::xorshift::Xorshift;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use futures_util::stream;
use std::collections::HashMap;
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot, Mutex};

// ---------------------------------------------------------------------------
// Test helpers: temp dir, mock control, minimal RFC 6455 WebSocket client.

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "skiff-relay-test-{prefix}-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockControl {
    rx: DuplexStream,
}

impl MockControl {
    fn new(rx: DuplexStream) -> Self {
        Self { rx }
    }
}

impl session::Control for MockControl {
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.rx.read(buf).await
    }

    async fn on_eof(&mut self, stage: session::ControlStage) -> ssh::ControlError {
        use std::os::unix::process::ExitStatusExt;
        match stage {
            session::ControlStage::Unopened => ssh::ControlError::Exited {
                status: std::process::ExitStatus::from_raw(255 << 8),
                write: None,
            },
            session::ControlStage::Opened => ssh::ControlError::MockEof,
        }
    }

    async fn on_write_error(
        &mut self,
        stage: session::ControlStage,
        err: std::io::Error,
    ) -> ssh::ControlError {
        ssh::ControlError::Write {
            stream: stage.stream(),
            source: err,
            wait: None,
        }
    }
}

#[derive(Clone)]
struct MockDoor {
    tx: mpsc::UnboundedSender<oneshot::Sender<DuplexStream>>,
}

impl lane::Door for MockDoor {
    type Stream = DuplexStream;

    async fn connect(self) -> Result<DuplexStream, std::io::Error> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(reply)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::ConnectionRefused))?;
        rx.await
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::ConnectionRefused))
    }
}

struct ChannelPage(mpsc::Sender<Message>);

impl ws::Page for ChannelPage {
    async fn send(&mut self, msg: Message) -> Result<(), session::SessionEnd> {
        self.0
            .send(msg)
            .await
            .map_err(|_| session::SessionEnd::PageClosed)
    }
}

const TIMEOUT: Duration = Duration::from_secs(5);

async fn within<T>(label: &str, fut: impl Future<Output = T>) -> T {
    tokio::time::timeout(TIMEOUT, fut)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for: {label}"))
}

async fn write_framed_msg<M: WireMessage>(w: &mut (impl AsyncWriteExt + Unpin), msg: &M) {
    let mut buf = Vec::new();
    write_frame(msg, &mut buf).expect("frame wire message");
    w.write_all(&buf).await.expect("write framed message");
    w.flush().await.expect("flush framed message");
}

async fn read_framed_msg<M: WireMessage>(r: &mut (impl AsyncReadExt + Unpin)) -> M {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = within("read framed message", r.read(&mut byte))
            .await
            .expect("read byte");
        assert!(n > 0, "unexpected EOF while reading framed message");
        buf.push(byte[0]);
        match read_frame::<M>(&buf) {
            Ok((msg, rest)) => {
                assert!(rest.is_empty());
                return msg;
            }
            Err(ProtocolError::Truncated) => continue,
            Err(e) => panic!("unexpected framing decode error: {e}"),
        }
    }
}

/// Minimal RFC 6455 client over raw TCP for real HTTP + WebSocket end-to-end testing.
struct TestWsClient {
    tcp: TcpStream,
    buf: Vec<u8>,
    headers: HashMap<String, String>,
}

#[derive(Debug, PartialEq, Eq)]
enum WsFrame {
    Binary(Vec<u8>),
    Text(String),
    Close,
    Eof,
}

async fn read_http_head(tcp: &mut TcpStream) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = within("read HTTP response head", tcp.read(&mut chunk))
            .await
            .expect("read tcp");
        assert!(n > 0, "EOF before end of HTTP headers");
        raw.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&raw[..head_end]).expect("UTF-8 HTTP head");
    let mut lines = head.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("u16 status code");
    let mut map = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let leftover = raw.split_off(head_end);
    (status, map, leftover)
}

async fn http_get(
    addr: SocketAddr,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut tcp = within("connect http", TcpStream::connect(addr))
        .await
        .expect("tcp connect");
    let mut req = format!("GET {path} HTTP/1.1\r\n");
    if let Some(h) = host {
        req.push_str(&format!("Host: {h}\r\n"));
    }
    if let Some(o) = origin {
        req.push_str(&format!("Origin: {o}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    tcp.write_all(req.as_bytes()).await.expect("write request");
    let (status, headers, mut body) = read_http_head(&mut tcp).await;
    let _ = within("read http body", tcp.read_to_end(&mut body)).await;
    (status, headers, body)
}

impl TestWsClient {
    async fn connect(
        addr: SocketAddr,
        host: &str,
        origin: Option<&str>,
    ) -> Result<Self, (u16, HashMap<String, String>)> {
        let mut tcp = within("connect ws", TcpStream::connect(addr))
            .await
            .expect("tcp connect");
        let mut req = format!(
            "GET /ws HTTP/1.1\r\n\
             Host: {host}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n"
        );
        if let Some(o) = origin {
            req.push_str(&format!("Origin: {o}\r\n"));
        }
        req.push_str("\r\n");
        tcp.write_all(req.as_bytes())
            .await
            .expect("write ws upgrade");
        let (status, headers, leftover) = read_http_head(&mut tcp).await;
        if status != 101 {
            return Err((status, headers));
        }
        Ok(Self {
            tcp,
            buf: leftover,
            headers,
        })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    async fn send_frame(&mut self, opcode: u8, payload: &[u8]) {
        let mask = [0x37u8, 0xFA, 0x21, 0x3D];
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0F));
        if payload.len() < 126 {
            frame.push(0x80 | (payload.len() as u8));
        } else if payload.len() <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.tcp.write_all(&frame).await.expect("write ws frame");
        self.tcp.flush().await.expect("flush ws frame");
    }

    async fn send_binary(&mut self, payload: &[u8]) {
        self.send_frame(0x2, payload).await;
    }

    async fn send_text(&mut self, text: &str) {
        self.send_frame(0x1, text.as_bytes()).await;
    }

    async fn send_close(&mut self) {
        self.send_frame(0x8, &[]).await;
    }

    async fn send_from_page(&mut self, msg: &FromPage) {
        self.send_binary(&encode_from_page(msg)).await;
    }

    async fn fill(&mut self, need: usize) -> bool {
        let mut chunk = [0u8; 4096];
        while self.buf.len() < need {
            let n = within("read ws bytes", self.tcp.read(&mut chunk))
                .await
                .expect("read ws tcp");
            if n == 0 {
                return false;
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
        true
    }

    async fn recv(&mut self) -> WsFrame {
        loop {
            if !self.fill(2).await {
                return WsFrame::Eof;
            }
            let opcode = self.buf[0] & 0x0F;
            let masked = (self.buf[1] & 0x80) != 0;
            assert!(!masked, "server WebSocket frames must not be masked");
            let mut offset = 2usize;
            let len = match self.buf[1] & 0x7F {
                n @ 0..=125 => usize::from(n),
                126 => {
                    assert!(self.fill(4).await, "truncated 16-bit ws length");
                    offset = 4;
                    usize::from(u16::from_be_bytes([self.buf[2], self.buf[3]]))
                }
                127 => {
                    assert!(self.fill(10).await, "truncated 64-bit ws length");
                    offset = 10;
                    usize::try_from(u64::from_be_bytes(self.buf[2..10].try_into().unwrap()))
                        .expect("frame fits usize")
                }
                128.. => unreachable!(),
            };
            assert!(self.fill(offset + len).await, "truncated ws payload");
            let payload: Vec<u8> = self.buf[offset..offset + len].to_vec();
            self.buf.drain(..offset + len);
            match opcode {
                0x1 => return WsFrame::Text(String::from_utf8(payload).expect("UTF-8 ws text")),
                0x2 => return WsFrame::Binary(payload),
                0x8 => return WsFrame::Close,
                0x9 => self.send_frame(0xA, &payload).await,
                0xA => continue,
                other => panic!("unexpected ws opcode {other}"),
            }
        }
    }

    async fn recv_to_page(&mut self) -> ToPage {
        match self.recv().await {
            WsFrame::Binary(bytes) => decode_to_page(&bytes).expect("valid ToPage binary frame"),
            other @ (WsFrame::Text(_) | WsFrame::Close | WsFrame::Eof) => {
                panic!("expected binary ToPage frame, got {other:?}")
            }
        }
    }

    async fn expect_closed(&mut self) {
        match self.recv().await {
            WsFrame::Close | WsFrame::Eof => {}
            other @ (WsFrame::Binary(_) | WsFrame::Text(_)) => {
                panic!("expected WebSocket close or EOF, got {other:?}")
            }
        }
    }
}

/// Shared state mounted into `http::router_with` for end-to-end integration tests.
#[derive(Clone)]
struct TestServerState {
    lane: lane::Socket,
    control: Arc<Mutex<Option<(MockControl, DuplexStream)>>>,
    ended: Arc<Mutex<Option<oneshot::Sender<session::SessionEnd>>>>,
}

async fn test_ws_upgrade(ws: WebSocketUpgrade, State(state): State<TestServerState>) -> Response {
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| async move {
            let (control, to_daemon) = state
                .control
                .lock()
                .await
                .take()
                .expect("test server accepts one WebSocket session");
            let end =
                session::run_with(socket, lane::Socketed(&state.lane), control, to_daemon).await;
            if let Some(tx) = state.ended.lock().await.take() {
                let _ = tx.send(end);
            }
        })
}

struct E2eHarness {
    _dir: TempDir,
    addr: SocketAddr,
    lane_listener: Option<UnixListener>,
    control_tx: DuplexStream,
    control_rx: DuplexStream,
    ended_rx: oneshot::Receiver<session::SessionEnd>,
    server: tokio::task::JoinHandle<()>,
}

impl E2eHarness {
    async fn start(bind_lane_socket: bool) -> Self {
        let dir = TempDir::new("e2e");
        let lane_path = dir.join("lane.sock");
        let lane_listener = match bind_lane_socket {
            true => Some(UnixListener::bind(&lane_path).expect("bind Unix lane listener")),
            false => None,
        };
        let lane_socket = lane::Socket::parse(lane_path.to_str().unwrap()).expect("socket path");

        let (control_tx, control_in) = tokio::io::duplex(1 << 18);
        let (to_daemon, control_rx) = tokio::io::duplex(1 << 18);
        let (ended_tx, ended_rx) = oneshot::channel();

        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind ephemeral loopback port");
        let addr = tcp.local_addr().expect("local_addr");
        let state = TestServerState {
            lane: lane_socket,
            control: Arc::new(Mutex::new(Some((MockControl::new(control_in), to_daemon)))),
            ended: Arc::new(Mutex::new(Some(ended_tx))),
        };
        let app = http::router_with(state, addr.port(), test_ws_upgrade);
        let server = tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });

        Self {
            _dir: dir,
            addr,
            lane_listener,
            control_tx,
            control_rx,
            ended_rx,
            server,
        }
    }

    async fn connect_ws(&self) -> TestWsClient {
        let host = format!("127.0.0.1:{}", self.addr.port());
        let origin = format!("http://{host}");
        TestWsClient::connect(self.addr, &host, Some(&origin))
            .await
            .expect("WebSocket upgrade succeeds")
    }

    async fn accept_lane(&self) -> UnixStream {
        let listener = self
            .lane_listener
            .as_ref()
            .expect("lane listener was bound");
        let (stream, _) = within("accept Unix lane connection", listener.accept())
            .await
            .expect("accept Unix lane");
        stream
    }

    async fn ended(&mut self, label: &str) -> session::SessionEnd {
        within(label, &mut self.ended_rx)
            .await
            .expect("session end sent")
    }
}

impl Drop for E2eHarness {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn sample_open() -> (Capability, Down) {
    let cap = Capability::from_bytes([0x5Au8; 32]);
    let open = Open {
        capability: cap.clone(),
        codec: Codec::parse("av01.0.08M.08").unwrap(),
        schema: SchemaDigest::CURRENT,
    };
    (cap, Down::Open(open))
}

fn sample_frame(version: u32, coding: Coding) -> Frame {
    Frame::new(version, coding, 1234, vec![0x12, 0x00, version as u8, 0xAA]).unwrap()
}

fn sample_audio(pts_us: u64, samples: AudioSamples, channels: AudioChannels) -> AudioPacket {
    AudioPacket::new(pts_us, samples, channels, vec![0xFC, (pts_us & 0xFF) as u8]).unwrap()
}

fn append_varint_field(field: u32, value: u64, out: &mut Vec<u8>) {
    encode_varint(u64::from(field) << 3, out);
    encode_varint(value, out);
}

fn append_len_field(field: u32, payload: &[u8], out: &mut Vec<u8>) {
    encode_varint((u64::from(field) << 3) | 2, out);
    encode_varint(payload.len() as u64, out);
    out.extend_from_slice(payload);
}

// ---------------------------------------------------------------------------
// 1. End-to-End Tests over real WebSocket + real Unix lane + mock control.

#[tokio::test]
async fn e2e_handshake_lane_frames_and_took() {
    let mut h = E2eHarness::start(true).await;
    let mut ws = h.connect_ws().await;

    // Encode a real 64x64 AV1 keyframe to verify real bitstream bytes traverse the lane verbatim.
    let shape = crate::av1::Shape {
        width: 64,
        height: 64,
    };
    let stream = crate::av1::Stream::new(shape, std::num::NonZeroUsize::MIN).expect("av1 stream");
    let y = vec![128u8; 64 * 64];
    let uv = vec![128u8; 32 * 32];
    let planes = crate::av1::Planes {
        y: &y,
        u: &uv,
        v: &uv,
        stride_y: 64,
        stride_uv: 32,
    };
    let mut key_av1 = Vec::new();
    let encoder = crate::av1::Encoder::start(&stream, &planes, &mut key_av1).expect("encode key");
    assert_eq!(
        format!("av01.0.{:02}M.08", encoder.configuration().level.index()),
        stream.codec()
    );

    let cap = Capability::from_bytes([0x5Au8; 32]);
    let open = Down::Open(Open {
        capability: cap.clone(),
        codec: Codec::parse(stream.codec()).unwrap(),
        schema: SchemaDigest::CURRENT,
    });
    write_framed_msg(&mut h.control_tx, &open).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Down(open));

    let opening = LaneOpening {
        capability: cap,
        holds: Holds::Nothing,
    };
    ws.send_from_page(&FromPage::OpenLane(opening.clone()))
        .await;

    let mut lane_unix = h.accept_lane().await;
    let got_opening: LaneOpening = read_framed_msg(&mut lane_unix).await;
    assert_eq!(got_opening, opening);

    write_framed_msg(&mut h.control_tx, &Down::LaneAttached).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Down(Down::LaneAttached));

    let f1 = Frame::new(1, Coding::Key, 900, key_av1).unwrap();
    let f2 = sample_frame(2, Coding::Delta);
    write_framed_msg(&mut lane_unix, &f1).await;
    write_framed_msg(&mut lane_unix, &f2).await;

    // 1-frame gate: only f1 arrives until Took(1) is sent.
    assert_eq!(ws.recv_to_page().await, ToPage::Frame(f1));
    ws.send_from_page(&FromPage::Up(Up::Took(1))).await;
    assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, Up::Took(1));

    assert_eq!(ws.recv_to_page().await, ToPage::Frame(f2));
    ws.send_from_page(&FromPage::Up(Up::Took(2))).await;
    assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, Up::Took(2));

    ws.send_close().await;
    let end = h.ended("session end").await;
    assert!(matches!(end, session::SessionEnd::PageClosed));
}

#[tokio::test]
async fn e2e_audio_flows_unobstructed_while_video_frame_is_in_flight() {
    let mut h = E2eHarness::start(true).await;
    let mut ws = h.connect_ws().await;

    let (cap, open) = sample_open();
    write_framed_msg(&mut h.control_tx, &open).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Down(open));

    ws.send_from_page(&FromPage::OpenLane(LaneOpening {
        capability: cap,
        holds: Holds::Nothing,
    }))
    .await;
    let mut lane_unix = h.accept_lane().await;
    let _: LaneOpening = read_framed_msg(&mut lane_unix).await;

    // Put video frame 1 in flight AND queue video frame 2 behind it on the Unix lane.
    let f1 = sample_frame(10, Coding::Key);
    let f2 = sample_frame(11, Coding::Delta);
    write_framed_msg(&mut lane_unix, &f1).await;
    write_framed_msg(&mut lane_unix, &f2).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Frame(f1));

    // While f1 is NOT yet taken (1-frame gate armed!), stream desktop audio & status down
    // and mic wishes & Opus packets up — every single one must pass immediately without f2
    // jumping ahead.
    let down_msgs = vec![
        Down::AudioStatus(AudioStatus::Active),
        Down::MicStatus(AudioStatus::Active),
        Down::Audio(sample_audio(
            1_000,
            AudioSamples::Ms2_5,
            AudioChannels::Mono,
        )),
        Down::Audio(sample_audio(
            3_500,
            AudioSamples::Ms10,
            AudioChannels::Stereo,
        )),
        Down::Audio(sample_audio(
            13_500,
            AudioSamples::Ms20,
            AudioChannels::Stereo,
        )),
        Down::Audio(sample_audio(
            33_500,
            AudioSamples::Ms40,
            AudioChannels::Mono,
        )),
        Down::Audio(sample_audio(
            73_500,
            AudioSamples::Ms60,
            AudioChannels::Stereo,
        )),
        Down::AudioStatus(AudioStatus::Unavailable(ws::failure("sink paused"))),
        Down::MicStatus(AudioStatus::Off),
    ];
    for msg in &down_msgs {
        write_framed_msg(&mut h.control_tx, msg).await;
    }
    for want in &down_msgs {
        assert_eq!(ws.recv_to_page().await, ToPage::Down(want.clone()));
    }

    let up_msgs = vec![
        Up::Audio(StreamWish::On),
        Up::Mic(StreamWish::On),
        Up::MicPacket(sample_audio(2_000, AudioSamples::Ms20, AudioChannels::Mono)),
        Up::MicPacket(sample_audio(
            22_000,
            AudioSamples::Ms20,
            AudioChannels::Mono,
        )),
        Up::Mic(StreamWish::Off),
        Up::Audio(StreamWish::Off),
    ];
    for msg in &up_msgs {
        ws.send_from_page(&FromPage::Up(msg.clone())).await;
    }
    for want in &up_msgs {
        assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, *want);
    }

    // Now release the 1-frame gate: f2 arrives immediately after Took(10).
    ws.send_from_page(&FromPage::Up(Up::Took(10))).await;
    assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, Up::Took(10));
    assert_eq!(ws.recv_to_page().await, ToPage::Frame(f2));

    ws.send_close().await;
    let end = h.ended("session end").await;
    assert!(matches!(end, session::SessionEnd::PageClosed));
}

#[tokio::test]
async fn e2e_stale_took_after_lane_eof_does_not_fail_session() {
    let mut h = E2eHarness::start(true).await;
    let mut ws = h.connect_ws().await;

    let (cap, open) = sample_open();
    write_framed_msg(&mut h.control_tx, &open).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Down(open));

    // Open lane 1, receive frame 1, release gate, then drop lane 1.
    ws.send_from_page(&FromPage::OpenLane(LaneOpening {
        capability: cap.clone(),
        holds: Holds::Nothing,
    }))
    .await;
    let mut lane1 = h.accept_lane().await;
    let _: LaneOpening = read_framed_msg(&mut lane1).await;

    let f1 = sample_frame(1, Coding::Key);
    write_framed_msg(&mut lane1, &f1).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Frame(f1));
    ws.send_from_page(&FromPage::Up(Up::Took(1))).await;
    assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, Up::Took(1));

    drop(lane1);
    assert_eq!(ws.recv_to_page().await, ToPage::LaneEnded);

    // Send stale Took messages while Lane::Closed — must forward cleanly without closing session!
    for stale in [1u32, 999u32] {
        let up = Up::Took(stale);
        ws.send_from_page(&FromPage::Up(up.clone())).await;
        assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, up);
    }

    // Reopen lane 2 holding Through(1), deliver f2 + f3, test mismatched Took while f2 in flight.
    let reopen = LaneOpening {
        capability: cap,
        holds: Holds::Through(1),
    };
    ws.send_from_page(&FromPage::OpenLane(reopen.clone())).await;
    let mut lane2 = h.accept_lane().await;
    assert_eq!(read_framed_msg::<LaneOpening>(&mut lane2).await, reopen);

    let f2 = sample_frame(2, Coding::Delta);
    let f3 = sample_frame(3, Coding::Delta);
    write_framed_msg(&mut lane2, &f2).await;
    write_framed_msg(&mut lane2, &f3).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Frame(f2));

    // Mismatched Took(1) while waiting for Took(2): forwarded, does not fail, does not unlock f3.
    ws.send_from_page(&FromPage::Up(Up::Took(1))).await;
    assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, Up::Took(1));
    let ping_down = Down::AudioStatus(AudioStatus::Off);
    write_framed_msg(&mut h.control_tx, &ping_down).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Down(ping_down));

    // Matching Took(2) unlocks f3.
    ws.send_from_page(&FromPage::Up(Up::Took(2))).await;
    assert_eq!(read_framed_msg::<Up>(&mut h.control_rx).await, Up::Took(2));
    assert_eq!(ws.recv_to_page().await, ToPage::Frame(f3));

    ws.send_close().await;
    let end = h.ended("session end").await;
    assert!(matches!(end, session::SessionEnd::PageClosed));
}

#[tokio::test]
async fn e2e_invalid_protobuf_and_unknown_fields_refused_cleanly() {
    enum BadInput {
        Binary(Vec<u8>),
        Text(&'static str),
        DuplicateOpenLane,
    }

    let (cap, _) = sample_open();
    let valid_up = encode_up(&Up::Leave);
    let valid_open_lane = encode_lane_opening(&LaneOpening {
        capability: cap.clone(),
        holds: Holds::Nothing,
    });

    // Build invalid FromPage payloads systematically.
    let mut unknown_from_page = Vec::new();
    append_varint_field(99, 1, &mut unknown_from_page);

    let mut both_arms = Vec::new();
    append_len_field(1, &valid_up, &mut both_arms);
    append_len_field(2, &valid_open_lane, &mut both_arms);

    let mut unknown_up_inner = Vec::new();
    append_varint_field(99, 7, &mut unknown_up_inner);
    let mut unknown_up = Vec::new();
    append_len_field(1, &unknown_up_inner, &mut unknown_up);

    let mut empty_up = Vec::new();
    append_len_field(1, &[], &mut empty_up);

    let mut unknown_took_inner = Vec::new();
    append_varint_field(1, 5, &mut unknown_took_inner);
    append_varint_field(99, 1, &mut unknown_took_inner);
    let mut up_unknown_took = Vec::new();
    append_len_field(10, &unknown_took_inner, &mut up_unknown_took);
    let mut from_page_unknown_took = Vec::new();
    append_len_field(1, &up_unknown_took, &mut from_page_unknown_took);

    let mut up_empty_took = Vec::new();
    append_len_field(10, &[], &mut up_empty_took);
    let mut from_page_empty_took = Vec::new();
    append_len_field(1, &up_empty_took, &mut from_page_empty_took);

    let mut up_unknown_audio_enum = Vec::new();
    append_varint_field(11, 99, &mut up_unknown_audio_enum);
    let mut from_page_unknown_audio_enum = Vec::new();
    append_len_field(1, &up_unknown_audio_enum, &mut from_page_unknown_audio_enum);

    let mut bad_lane_unknown = valid_open_lane.clone();
    append_varint_field(99, 1, &mut bad_lane_unknown);
    let mut from_page_bad_lane_unknown = Vec::new();
    append_len_field(2, &bad_lane_unknown, &mut from_page_bad_lane_unknown);

    let mut bad_lane_short_cap = Vec::new();
    append_len_field(1, &[0xAA; 16], &mut bad_lane_short_cap);
    append_len_field(2, &[0x0A, 0x00], &mut bad_lane_short_cap);
    let mut from_page_bad_lane_cap = Vec::new();
    append_len_field(2, &bad_lane_short_cap, &mut from_page_bad_lane_cap);

    let cases = [
        ("garbage", BadInput::Binary(vec![0xFF, 0xFF, 0xFF, 0xFF])),
        ("empty_oneof", BadInput::Binary(vec![])),
        (
            "unknown_from_page_field",
            BadInput::Binary(unknown_from_page),
        ),
        ("both_from_page_arms", BadInput::Binary(both_arms)),
        ("unknown_up_field", BadInput::Binary(unknown_up)),
        ("empty_up_oneof", BadInput::Binary(empty_up)),
        (
            "unknown_took_field",
            BadInput::Binary(from_page_unknown_took),
        ),
        (
            "missing_took_version",
            BadInput::Binary(from_page_empty_took),
        ),
        (
            "unknown_stream_wish_enum",
            BadInput::Binary(from_page_unknown_audio_enum),
        ),
        (
            "unknown_lane_opening_field",
            BadInput::Binary(from_page_bad_lane_unknown),
        ),
        (
            "short_lane_opening_capability",
            BadInput::Binary(from_page_bad_lane_cap),
        ),
        ("text_ws_frame", BadInput::Text("not allowed")),
        ("open_lane_twice", BadInput::DuplicateOpenLane),
    ];

    for (name, input) in cases {
        let mut h = E2eHarness::start(true).await;
        let mut ws = h.connect_ws().await;
        let (_, open) = sample_open();
        write_framed_msg(&mut h.control_tx, &open).await;
        assert_eq!(ws.recv_to_page().await, ToPage::Down(open), "{name}");

        let _kept_lane = match input {
            BadInput::Binary(bytes) => {
                ws.send_binary(&bytes).await;
                None
            }
            BadInput::Text(text) => {
                ws.send_text(text).await;
                None
            }
            BadInput::DuplicateOpenLane => {
                let opening = LaneOpening {
                    capability: cap.clone(),
                    holds: Holds::Nothing,
                };
                ws.send_from_page(&FromPage::OpenLane(opening.clone()))
                    .await;
                let mut lane1 = h.accept_lane().await;
                let _: LaneOpening = read_framed_msg(&mut lane1).await;
                ws.send_from_page(&FromPage::OpenLane(opening)).await;
                Some(lane1)
            }
        };

        let got = ws.recv_to_page().await;
        assert!(
            matches!(got, ToPage::Ended(RelayEnded::Malformed(_))),
            "{name}: expected RelayEnded::Malformed, got {got:?}"
        );
        ws.expect_closed().await;
        let end = h.ended(name).await;
        assert!(
            matches!(end, session::SessionEnd::Relay(ref e) if matches!(e.wire(), RelayEnded::Malformed(_))),
            "{name}: ended with {end:?}"
        );
    }
}

#[tokio::test]
async fn e2e_lane_refused_when_unix_socket_missing() {
    let mut h = E2eHarness::start(false).await;
    let mut ws = h.connect_ws().await;
    let (cap, open) = sample_open();
    write_framed_msg(&mut h.control_tx, &open).await;
    assert_eq!(ws.recv_to_page().await, ToPage::Down(open));

    ws.send_from_page(&FromPage::OpenLane(LaneOpening {
        capability: cap,
        holds: Holds::Nothing,
    }))
    .await;

    let got = ws.recv_to_page().await;
    assert!(
        matches!(got, ToPage::Ended(RelayEnded::LaneRefused(_))),
        "expected LaneRefused, got {got:?}"
    );
    ws.expect_closed().await;
}

#[tokio::test]
async fn e2e_http_coop_coep_headers_and_host_origin_checks() {
    let h = E2eHarness::start(true).await;
    let port = h.addr.port();
    let host_ip = format!("127.0.0.1:{port}");
    let host_local = format!("localhost:{port}");

    // Embedded routes serve 200 with COOP/COEP + no-cache.
    for path in [
        "/",
        "/index.html",
        "/client.js",
        "/worker.js",
        "/audio.js",
        "/mic.js",
        "/favicon.ico",
    ] {
        let (status, hdrs, body) = http_get(h.addr, path, Some(&host_ip), None).await;
        assert_eq!(status, 200, "GET {path}");
        assert!(!body.is_empty(), "empty body for {path}");
        assert_eq!(
            hdrs.get(headers::COOP_NAME).map(String::as_str),
            Some(headers::COOP_VALUE),
            "COOP missing on {path}"
        );
        assert_eq!(
            hdrs.get(headers::COEP_NAME).map(String::as_str),
            Some(headers::COEP_VALUE),
            "COEP missing on {path}"
        );
        assert_eq!(
            hdrs.get(headers::CORP_NAME).map(String::as_str),
            Some(headers::CORP_VALUE),
            "CORP missing on {path}"
        );
        assert_eq!(
            hdrs.get(headers::XFO_NAME).map(String::as_str),
            Some(headers::XFO_VALUE),
            "X-Frame-Options missing on {path}"
        );
        assert_eq!(
            hdrs.get(headers::XCTO_NAME).map(String::as_str),
            Some(headers::XCTO_VALUE),
            "X-Content-Type-Options missing on {path}"
        );
        assert_eq!(
            hdrs.get(headers::REFERRER_NAME).map(String::as_str),
            Some(headers::REFERRER_VALUE),
            "Referrer-Policy missing on {path}"
        );
        assert_eq!(
            hdrs.get(headers::CSP_NAME).map(String::as_str),
            Some(headers::CSP_VALUE),
            "CSP missing on {path}"
        );
        if path.ends_with(".js") {
            assert_eq!(
                hdrs.get("content-type").map(String::as_str),
                Some("text/javascript; charset=utf-8"),
                "JS charset missing on {path}"
            );
        }
        assert_eq!(
            hdrs.get("cache-control").map(String::as_str),
            Some(headers::NO_CACHE),
            "Cache-Control missing on {path}"
        );
    }

    // Valid localhost Host + same-origin Origin allowed.
    let origin_local = format!("http://{host_local}");
    let (status, hdrs, _) = http_get(h.addr, "/", Some(&host_local), Some(&origin_local)).await;
    assert_eq!(status, 200);
    assert_eq!(
        hdrs.get(headers::COOP_NAME).map(String::as_str),
        Some(headers::COOP_VALUE)
    );
    assert_eq!(
        hdrs.get(headers::COEP_NAME).map(String::as_str),
        Some(headers::COEP_VALUE)
    );

    // Bad Host headers and cross-origin requests return 403 Forbidden.
    let wrong_port = format!("127.0.0.1:{}", port.wrapping_add(1));
    let sub_local = format!("app.localhost:{port}");
    let rebound = format!("evil.example:{port}");
    for (host, origin) in [
        (rebound.as_str(), None),
        (sub_local.as_str(), None),
        (wrong_port.as_str(), None),
        (host_ip.as_str(), Some("http://evil.example")),
        (host_ip.as_str(), Some("null")),
        (host_ip.as_str(), Some(origin_local.as_str())),
    ] {
        let (status, _, _) = http_get(h.addr, "/", Some(host), origin).await;
        assert_eq!(
            status, 403,
            "expected 403 for Host={host} Origin={origin:?}"
        );
    }

    // WebSocket upgrade enforces the same Host/Origin checks and emits COOP/COEP on 101.
    assert_eq!(
        TestWsClient::connect(h.addr, &rebound, None)
            .await
            .err()
            .map(|(s, _)| s),
        Some(403)
    );
    assert_eq!(
        TestWsClient::connect(h.addr, &host_ip, Some("http://evil.example"))
            .await
            .err()
            .map(|(s, _)| s),
        Some(403)
    );
    let ws = h.connect_ws().await;
    assert_eq!(ws.header(headers::COOP_NAME), Some(headers::COOP_VALUE));
    assert_eq!(ws.header(headers::COEP_NAME), Some(headers::COEP_VALUE));

    // Duplicate Origin headers must be rejected with 403.
    let mut tcp = within("connect dup origin", TcpStream::connect(h.addr))
        .await
        .expect("tcp connect");
    let req = format!(
        "GET / HTTP/1.1\r\nHost: {host_ip}\r\nOrigin: http://{host_ip}\r\nOrigin: http://evil.example\r\nConnection: close\r\n\r\n"
    );
    tcp.write_all(req.as_bytes()).await.unwrap();
    let (status, _, _) = read_http_head(&mut tcp).await;
    assert_eq!(status, 403, "duplicate Origin header must be refused");
}

// ---------------------------------------------------------------------------
// 2. Deterministic `biased;` select and fault-classification tests.

async fn yield_many() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn lane_is_backpressured_while_video_frame_in_flight_and_audio_flows() {
    use std::sync::atomic::AtomicBool;

    let (door_tx, mut asks) = mpsc::unbounded_channel();
    let (mut control_tx, control_in) = tokio::io::duplex(64 << 10);
    let (to_daemon, mut control_rx) = tokio::io::duplex(64 << 10);
    let (page_tx, mut page_rx) = mpsc::channel(16);
    let (says_tx, says_rx) = mpsc::unbounded_channel();
    let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
        rx.recv().await.map(|m| (m, rx))
    }));

    let handle = tokio::spawn(async move {
        let mut page = ChannelPage(page_tx);
        session::converse(
            MockDoor { tx: door_tx },
            MockControl::new(control_in),
            to_daemon,
            from_page,
            &mut page,
        )
        .await
    });

    let (cap, open) = sample_open();
    write_framed_msg(&mut control_tx, &open).await;
    let _ = page_rx.recv().await.unwrap();

    let open_lane = FromPage::OpenLane(LaneOpening {
        capability: cap,
        holds: Holds::Nothing,
    });
    says_tx
        .send(Ok(Message::Binary(encode_from_page(&open_lane).into())))
        .unwrap();

    // Small duplex pipe (16 KiB) so writing > pipe + READ_BUF blocks unless the relay keeps reading.
    let (relay_lane, mut daemon_lane) = tokio::io::duplex(16 << 10);
    asks.recv().await.unwrap().send(relay_lane).unwrap();
    let _: LaneOpening = read_framed_msg(&mut daemon_lane).await;

    let f1 = sample_frame(1, Coding::Key);
    let big_f2 = Frame::new(2, Coding::Delta, 500, vec![0xAB; 256 << 10]).unwrap();
    let writer_finished = Arc::new(AtomicBool::new(false));
    let writer_done = writer_finished.clone();
    let big_f2_clone = big_f2.clone();
    let f1_clone = f1.clone();
    let writer = tokio::spawn(async move {
        write_framed_msg(&mut daemon_lane, &f1_clone).await;
        write_framed_msg(&mut daemon_lane, &big_f2_clone).await;
        writer_done.store(true, Ordering::SeqCst);
        daemon_lane
    });

    // f1 arrives; relay pauses lane reads while waiting for Took(1).
    let Message::Binary(m1) = page_rx.recv().await.unwrap() else {
        panic!("expected frame 1");
    };
    assert_eq!(decode_to_page(&m1).unwrap(), ToPage::Frame(f1));
    yield_many().await;
    assert!(
        !writer_finished.load(Ordering::SeqCst),
        "lane socket was drained while video frame 1 was in flight"
    );

    // Audio both ways still flows completely unobstructed while video lane writer is stalled!
    let audio_down = Down::Audio(sample_audio(
        5000,
        AudioSamples::Ms20,
        AudioChannels::Stereo,
    ));
    write_framed_msg(&mut control_tx, &audio_down).await;
    let Message::Binary(ma) = page_rx.recv().await.unwrap() else {
        panic!("expected audio down");
    };
    assert_eq!(decode_to_page(&ma).unwrap(), ToPage::Down(audio_down));

    let mic_up = Up::MicPacket(sample_audio(6000, AudioSamples::Ms20, AudioChannels::Mono));
    says_tx
        .send(Ok(Message::Binary(
            encode_from_page(&FromPage::Up(mic_up.clone())).into(),
        )))
        .unwrap();
    assert_eq!(read_framed_msg::<Up>(&mut control_rx).await, mic_up);

    // Sending Took(1) unblocks lane reads, completes the stalled writer, and delivers big_f2.
    says_tx
        .send(Ok(Message::Binary(
            encode_from_page(&FromPage::Up(Up::Took(1))).into(),
        )))
        .unwrap();
    assert_eq!(read_framed_msg::<Up>(&mut control_rx).await, Up::Took(1));
    let Message::Binary(m2) = page_rx.recv().await.unwrap() else {
        panic!("expected frame 2");
    };
    assert_eq!(decode_to_page(&m2).unwrap(), ToPage::Frame(big_f2));
    let _daemon_lane = writer.await.unwrap();
    assert!(writer_finished.load(Ordering::SeqCst));

    drop(says_tx);
    assert!(matches!(
        handle.await.unwrap(),
        session::SessionEnd::PageClosed
    ));
}

#[tokio::test(start_paused = true)]
async fn biased_select_delivers_down_ended_before_lane_eof() {
    for _ in 0..50 {
        let (door_tx, mut asks) = mpsc::unbounded_channel();
        let (mut control_tx, control_in) = tokio::io::duplex(64 << 10);
        let (to_daemon, _control_rx) = tokio::io::duplex(64 << 10);
        let (page_tx, mut page_rx) = mpsc::channel(16);
        let (says_tx, says_rx) = mpsc::unbounded_channel();
        let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
            rx.recv().await.map(|m| (m, rx))
        }));

        let handle = tokio::spawn(async move {
            let mut page = ChannelPage(page_tx);
            session::converse(
                MockDoor { tx: door_tx },
                MockControl::new(control_in),
                to_daemon,
                from_page,
                &mut page,
            )
            .await
        });

        let (cap, open) = sample_open();
        write_framed_msg(&mut control_tx, &open).await;
        let Message::Binary(first) = page_rx.recv().await.unwrap() else {
            panic!("expected binary Down::Open");
        };
        assert_eq!(decode_to_page(&first).unwrap(), ToPage::Down(open));

        // Open lane and wait until relay has accepted it and entered select! with Gate::Ready.
        let open_lane = FromPage::OpenLane(LaneOpening {
            capability: cap,
            holds: Holds::Nothing,
        });
        says_tx
            .send(Ok(Message::Binary(encode_from_page(&open_lane).into())))
            .unwrap();
        let (relay_lane, mut daemon_lane) = tokio::io::duplex(64 << 10);
        asks.recv().await.unwrap().send(relay_lane).unwrap();
        let _: LaneOpening = read_framed_msg(&mut daemon_lane).await;
        yield_many().await;

        // Make BOTH Down::Ended(Displaced) AND lane EOF ready simultaneously before yielding!
        write_framed_msg(&mut control_tx, &Down::Ended(Ended::Displaced)).await;
        drop(daemon_lane);
        drop(control_tx);

        let end = handle.await.unwrap();
        assert!(matches!(end, session::SessionEnd::DaemonEnded));

        // Page must receive Down::Ended(Displaced) and NEVER a spurious LaneEnded or ControlEnded.
        let mut received = Vec::new();
        while let Some(Message::Binary(b)) = page_rx.recv().await {
            received.push(decode_to_page(&b).unwrap());
        }
        assert_eq!(received, vec![ToPage::Down(Down::Ended(Ended::Displaced))]);
    }
}

#[tokio::test(start_paused = true)]
async fn biased_select_delivers_lane_attached_before_lane_eof() {
    for _ in 0..50 {
        let (door_tx, mut asks) = mpsc::unbounded_channel();
        let (mut control_tx, control_in) = tokio::io::duplex(64 << 10);
        let (to_daemon, _control_rx) = tokio::io::duplex(64 << 10);
        let (page_tx, mut page_rx) = mpsc::channel(16);
        let (says_tx, says_rx) = mpsc::unbounded_channel();
        let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
            rx.recv().await.map(|m| (m, rx))
        }));

        let handle = tokio::spawn(async move {
            let mut page = ChannelPage(page_tx);
            session::converse(
                MockDoor { tx: door_tx },
                MockControl::new(control_in),
                to_daemon,
                from_page,
                &mut page,
            )
            .await
        });

        let (cap, open) = sample_open();
        write_framed_msg(&mut control_tx, &open).await;
        let _ = page_rx.recv().await.unwrap();

        let open_lane = FromPage::OpenLane(LaneOpening {
            capability: cap,
            holds: Holds::Nothing,
        });
        says_tx
            .send(Ok(Message::Binary(encode_from_page(&open_lane).into())))
            .unwrap();
        let (relay_lane, mut daemon_lane) = tokio::io::duplex(64 << 10);
        asks.recv().await.unwrap().send(relay_lane).unwrap();
        let _: LaneOpening = read_framed_msg(&mut daemon_lane).await;
        yield_many().await;

        // Simultaneously deliver Down::LaneAttached and drop the lane stream.
        write_framed_msg(&mut control_tx, &Down::LaneAttached).await;
        drop(daemon_lane);

        let Message::Binary(m1) = page_rx.recv().await.unwrap() else {
            panic!("expected binary");
        };
        let Message::Binary(m2) = page_rx.recv().await.unwrap() else {
            panic!("expected binary");
        };
        assert_eq!(
            decode_to_page(&m1).unwrap(),
            ToPage::Down(Down::LaneAttached)
        );
        assert_eq!(decode_to_page(&m2).unwrap(), ToPage::LaneEnded);

        drop(says_tx);
        assert!(matches!(
            handle.await.unwrap(),
            session::SessionEnd::PageClosed
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn control_eof_and_lane_malformed_classification() {
    // 1. Unopened EOF -> NoDoor.
    {
        let (door_tx, _asks) = mpsc::unbounded_channel();
        let (control_tx, control_in) = tokio::io::duplex(1024);
        let (to_daemon, _rx) = tokio::io::duplex(1024);
        let (page_tx, _page_rx) = mpsc::channel(4);
        let (_says_tx, says_rx) = mpsc::unbounded_channel::<Result<Message, axum::Error>>();
        let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
            rx.recv().await.map(|m| (m, rx))
        }));
        drop(control_tx);
        let mut page = ChannelPage(page_tx);
        let end = session::converse(
            MockDoor { tx: door_tx },
            MockControl::new(control_in),
            to_daemon,
            from_page,
            &mut page,
        )
        .await;
        assert!(matches!(
            end,
            session::SessionEnd::Relay(ref e) if matches!(e.wire(), RelayEnded::NoDoor)
        ));
    }

    // 2. Opened EOF without Down::Ended -> ControlEnded.
    {
        let (door_tx, _asks) = mpsc::unbounded_channel();
        let (mut control_tx, control_in) = tokio::io::duplex(4096);
        let (to_daemon, _rx) = tokio::io::duplex(1024);
        let (page_tx, mut page_rx) = mpsc::channel(4);
        let (_says_tx, says_rx) = mpsc::unbounded_channel::<Result<Message, axum::Error>>();
        let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
            rx.recv().await.map(|m| (m, rx))
        }));
        let (_, open) = sample_open();
        write_framed_msg(&mut control_tx, &open).await;
        drop(control_tx);
        let mut page = ChannelPage(page_tx);
        let end = session::converse(
            MockDoor { tx: door_tx },
            MockControl::new(control_in),
            to_daemon,
            from_page,
            &mut page,
        )
        .await;
        let _ = page_rx.recv().await;
        assert!(matches!(
            end,
            session::SessionEnd::Relay(ref e) if matches!(e.wire(), RelayEnded::ControlEnded(_))
        ));
    }

    // 3. Truncated control frame at EOF -> Malformed.
    {
        let (door_tx, _asks) = mpsc::unbounded_channel();
        let (mut control_tx, control_in) = tokio::io::duplex(1024);
        let (to_daemon, _rx) = tokio::io::duplex(1024);
        let (page_tx, _page_rx) = mpsc::channel(4);
        let (_says_tx, says_rx) = mpsc::unbounded_channel::<Result<Message, axum::Error>>();
        let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
            rx.recv().await.map(|m| (m, rx))
        }));
        // Length prefix 10 followed by only 3 bytes.
        control_tx.write_all(&[10, 1, 2, 3]).await.unwrap();
        drop(control_tx);
        let mut page = ChannelPage(page_tx);
        let end = session::converse(
            MockDoor { tx: door_tx },
            MockControl::new(control_in),
            to_daemon,
            from_page,
            &mut page,
        )
        .await;
        assert!(matches!(
            end,
            session::SessionEnd::Relay(ref e) if matches!(e.wire(), RelayEnded::Malformed(_))
        ));
    }

    // 4. Malformed Frame on lane (unknown Coding = 3) -> Malformed.
    {
        let (door_tx, mut asks) = mpsc::unbounded_channel();
        let (mut control_tx, control_in) = tokio::io::duplex(4096);
        let (to_daemon, _rx) = tokio::io::duplex(4096);
        let (page_tx, mut page_rx) = mpsc::channel(4);
        let (says_tx, says_rx) = mpsc::unbounded_channel();
        let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
            rx.recv().await.map(|m| (m, rx))
        }));

        let handle = tokio::spawn(async move {
            let mut page = ChannelPage(page_tx);
            session::converse(
                MockDoor { tx: door_tx },
                MockControl::new(control_in),
                to_daemon,
                from_page,
                &mut page,
            )
            .await
        });

        let (cap, open) = sample_open();
        write_framed_msg(&mut control_tx, &open).await;
        let _ = page_rx.recv().await.unwrap();
        let open_lane = FromPage::OpenLane(LaneOpening {
            capability: cap,
            holds: Holds::Nothing,
        });
        says_tx
            .send(Ok(Message::Binary(encode_from_page(&open_lane).into())))
            .unwrap();
        let (relay_lane, mut daemon_lane) = tokio::io::duplex(4096);
        asks.recv().await.unwrap().send(relay_lane).unwrap();
        let _: LaneOpening = read_framed_msg(&mut daemon_lane).await;

        let mut bad_frame = Vec::new();
        append_varint_field(1, 1, &mut bad_frame);
        append_varint_field(2, 3, &mut bad_frame); // unknown Coding value
        append_varint_field(3, 50, &mut bad_frame);
        append_len_field(4, &[0x12, 0x00], &mut bad_frame);
        let framed = crate::protocol::frame_bytes(&bad_frame).unwrap();
        daemon_lane.write_all(&framed).await.unwrap();

        let end = handle.await.unwrap();
        assert!(matches!(
            end,
            session::SessionEnd::Relay(ref e) if matches!(e.wire(), RelayEnded::Malformed(_))
        ));
    }
}

// ---------------------------------------------------------------------------
// 3. Zero-copy envelope equivalence with `crate::protocol`.

#[test]
fn zero_copy_wrappers_match_protocol_encoders_byte_for_byte() {
    let (_, open) = sample_open();
    let selection = Selection::new(vec![Representation::text(
        MimeType::parse("text/plain").unwrap(),
        "hello",
    )
    .unwrap()])
    .unwrap();
    let downs = [
        open,
        Down::LaneAttached,
        Down::Cursor(Cursor::Hidden),
        Down::Selection(selection),
        Down::OpenTarget(OpenTarget::External(
            Url::parse("https://example.com/path").unwrap(),
        )),
        Down::OpenTarget(OpenTarget::Surface(SurfaceAction::Dismiss)),
        Down::Ended(Ended::Displaced),
        Down::Ended(Ended::Refused(Failure::new("bad input").unwrap())),
        Down::Audio(sample_audio(42, AudioSamples::Ms20, AudioChannels::Stereo)),
        Down::AudioStatus(AudioStatus::Active),
        Down::MicStatus(AudioStatus::Unavailable(Failure::new("busy").unwrap())),
    ];
    for down in downs {
        let raw = encode_down(&down);
        let kind = envelope::inspect_down(&raw).expect("inspect_down accepts valid Down");
        match &down {
            Down::Open(_) => assert_eq!(kind, envelope::DownKind::Open),
            Down::Ended(_) => assert_eq!(kind, envelope::DownKind::Ended),
            Down::LaneAttached
            | Down::Cursor(_)
            | Down::Selection(_)
            | Down::OpenTarget(_)
            | Down::Audio(_)
            | Down::AudioStatus(_)
            | Down::MicStatus(_) => assert_eq!(kind, envelope::DownKind::Other),
        }
        assert_eq!(
            envelope::wrap_to_page_down(&raw).unwrap().as_ref(),
            encode_to_page(&ToPage::Down(down)).as_slice()
        );
    }

    for (version, coding) in [
        (0, Coding::Key),
        (1, Coding::Delta),
        (u32::MAX, Coding::Key),
    ] {
        let frame = sample_frame(version, coding);
        let raw = encode_frame(&frame);
        assert_eq!(envelope::inspect_frame(&raw), Ok(version));
        assert_eq!(
            envelope::wrap_to_page_frame(&raw).unwrap().as_ref(),
            encode_to_page(&ToPage::Frame(frame)).as_slice()
        );
    }

    // Verify FromPage parsing agrees with `decode_from_page` for Up::Took, audio Up, Tablet, and OpenLane.
    let (cap, _) = sample_open();
    let from_pages = [
        FromPage::Up(Up::Watch(WatchState::Off)),
        FromPage::Up(Up::Took(77)),
        FromPage::Up(Up::Audio(StreamWish::On)),
        FromPage::Up(Up::Mic(StreamWish::Off)),
        FromPage::Up(Up::MicPacket(sample_audio(
            99,
            AudioSamples::Ms10,
            AudioChannels::Mono,
        ))),
        FromPage::Up(Up::Tablet(TabletFrame::ProximityOut)),
        FromPage::Up(Up::Deliver(Deliver::text("relay handoff", true).unwrap())),
        FromPage::OpenLane(LaneOpening {
            capability: cap,
            holds: Holds::Through(77),
        }),
    ];
    for msg in from_pages {
        let encoded = encode_from_page(&msg);
        assert_eq!(decode_from_page(&encoded).unwrap(), msg);
        match (envelope::parse_from_page(&encoded).unwrap(), msg) {
            (envelope::PageFrame::Up { raw, took }, FromPage::Up(up)) => {
                assert_eq!(raw, encode_up(&up).as_slice());
                match up {
                    Up::Took(ver) => assert_eq!(took, Some(ver)),
                    Up::Pointer(_)
                    | Up::KeyboardEnter(_)
                    | Up::Key(_)
                    | Up::Leave
                    | Up::TextCommit(_)
                    | Up::TextDelete(_)
                    | Up::Selection(_)
                    | Up::Display(_)
                    | Up::Watch(_)
                    | Up::Audio(_)
                    | Up::Mic(_)
                    | Up::MicPacket(_)
                    | Up::Tablet(_)
                    | Up::Deliver(_) => assert_eq!(took, None),
                }
            }
            (envelope::PageFrame::OpenLane { raw }, FromPage::OpenLane(lo)) => {
                assert_eq!(raw, encode_lane_opening(&lo).as_slice());
            }
            (got, want) => panic!("mismatched parse_from_page: {got:?} vs {want:?}"),
        }
    }

    // Verify `failure()` always produces a valid Failure for empty and over-long strings.
    assert!(!ws::failure("").detail().is_empty());
    let long = "x".repeat(Failure::MAX_LEN + 500);
    assert_eq!(
        ws::failure(&long).detail().chars().count(),
        Failure::MAX_LEN
    );

    // Reject non-canonical (overlong) varints and >u32::MAX values in inspect_frame / parse_from_page.
    // Overlong varint for frame.version = 1 (`0x81, 0x00`).
    let mut overlong_frame = vec![1 << 3, 0x81, 0x00];
    append_varint_field(2, 1, &mut overlong_frame);
    append_varint_field(3, 50, &mut overlong_frame);
    append_len_field(4, &[0x12, 0x00], &mut overlong_frame);
    assert_eq!(
        envelope::inspect_frame(&overlong_frame),
        Err(envelope::EnvelopeError::Protocol(
            ProtocolError::OverlongVarint
        ))
    );

    // Overflowing u32 frame.version (`u64::from(u32::MAX) + 1`).
    let mut overflow_frame = Vec::new();
    append_varint_field(1, u64::from(u32::MAX) + 1, &mut overflow_frame);
    append_varint_field(2, 1, &mut overflow_frame);
    append_varint_field(3, 50, &mut overflow_frame);
    append_len_field(4, &[0x12, 0x00], &mut overflow_frame);
    assert!(matches!(
        envelope::inspect_frame(&overflow_frame),
        Err(envelope::EnvelopeError::FieldRange { .. })
    ));

    // Overflowing u32 took.version inside FromPage -> Up -> Took (field 10).
    let mut overflow_took = Vec::new();
    append_varint_field(1, u64::from(u32::MAX) + 1, &mut overflow_took);
    let mut up_took = Vec::new();
    append_len_field(10, &overflow_took, &mut up_took);
    let mut from_page_took = Vec::new();
    append_len_field(1, &up_took, &mut from_page_took);
    assert!(matches!(
        envelope::parse_from_page(&from_page_took),
        Err(envelope::EnvelopeError::FieldRange { .. })
    ));
}

// ---------------------------------------------------------------------------
// 4. Property tests for CLI flags, Host/Origin access, and ssh quoting.

#[test]
fn the_relay_takes_exactly_its_flags() {
    let mut rng = Xorshift::new(0xC6A4A7935BD1E995);
    let sockets = [
        "/tmp/tunnel/skiff.sock",
        "/tmp/a b",
        "skiff.sock",
        "./skiff.sock",
        "",
    ];
    let dests = ["desk", "a.example", "-oProxyCommand=x", "a b", ""];
    let ports = ["6901", "1", "65535", "0", "65536", "-1", "x", ""];
    let runtimes = ["/run/skiff", "/run/skiff-test/3", "a b", "--x", "x=y", ""];
    let mut read = 0;
    for _ in 0..40_000 {
        let mut given: [Vec<String>; 4] = Default::default();
        let mut words: Vec<Vec<String>> = Vec::new();
        for (f, name) in FLAGS.into_iter().enumerate() {
            let times = [0, 1, 1, 1, 1, 1, 2];
            for _ in 0..times[rng.below(times.len() as u64) as usize] {
                let v = match f {
                    0 => sockets[rng.below(sockets.len() as u64) as usize],
                    1 => dests[rng.below(dests.len() as u64) as usize],
                    2 => ports[rng.below(ports.len() as u64) as usize],
                    3.. => runtimes[rng.below(runtimes.len() as u64) as usize],
                }
                .to_string();
                given[f].push(v.clone());
                words.push(match rng.below(2) {
                    0 => vec![format!("{name}={v}")],
                    1.. => vec![name.to_string(), v],
                });
            }
        }
        let unknown = rng.below(10) == 0;
        if unknown {
            words.push(vec!["--title".into(), "x".into()]);
        }
        for i in (1..words.len()).rev() {
            let j = rng.below(i as u64 + 1) as usize;
            words.swap(i, j);
        }
        let cut = rng.below(10) == 0 && words.last().is_some_and(|w| w.len() == 2);
        let mut args: Vec<String> = words.concat();
        if cut {
            args.pop();
        }
        let [socket, dest, port, runtime] = &given;
        let valid = socket.len() == 1
            && dest.len() == 1
            && port.len() == 1
            && runtime.len() <= 1
            && !unknown
            && !cut
            && std::path::Path::new(&socket[0]).is_absolute()
            && ssh::Destination::parse(&dest[0]).is_ok()
            && port[0].parse::<u16>().is_ok_and(|p| p != 0)
            && runtime.iter().all(|r| !r.is_empty());
        match Flags::parse(&args) {
            Ok(flags) => {
                assert!(valid, "{args:?} read");
                read += 1;
                assert_eq!(flags.lane, lane::Socket::parse(&socket[0]).unwrap());
                assert_eq!(flags.ssh, ssh::Destination::parse(&dest[0]).unwrap());
                assert_eq!(flags.port.to_string(), port[0]);
                assert_eq!(
                    flags.daemon,
                    runtime
                        .first()
                        .map_or(ssh::Daemon::Default, |r| ssh::Daemon::In(
                            ssh::Runtime::parse(r).unwrap()
                        ))
                );
            }
            Err(_) => assert!(!valid, "{args:?} refused"),
        }
    }
    assert!(read > 40, "{read} lines read");
}

#[test]
fn relay_flag_errors_keep_the_rejected_argument() {
    use super::RelayFlagError;
    assert_eq!(
        ssh::Destination::parse("-v"),
        Err(RelayFlagError::Destination("-v".into()))
    );
    let err = lane::Socket::parse("relative").unwrap_err();
    assert_eq!(err, RelayFlagError::RelativeSocket("relative".into()));
    assert_eq!(
        err.to_string(),
        "--lane-socket \"relative\": not an absolute path"
    );
    let args = ["--lane-socket=/tmp/lane", "--ssh=host", "--port=0"].map(String::from);
    let error = Flags::parse(&args).unwrap_err();
    assert!(matches!(&error, RelayFlagError::Port(value, _) if value == "0"));
    let source = std::error::Error::source(&error)
        .unwrap()
        .downcast_ref::<std::num::ParseIntError>()
        .unwrap();
    assert_eq!(source.kind(), &std::num::IntErrorKind::Zero);
    assert_eq!(error.to_string(), "--port 0: not a port from 1 to 65535");
}

#[test]
fn only_the_relays_own_page_is_answered() {
    use access::{admit, Header, Page, HTTP_PORT};

    const RELAY_PORTS: [u16; 2] = [80, 6901];
    let label = |rng: &mut Xorshift| -> String {
        const BASE32: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
        const NAME: &[u8] = b"abcXYZ019-";
        let (alphabet, len) = match rng.below(2) {
            0 => (BASE32, 61),
            1.. => (NAME, 1 + rng.below(20)),
        };
        (0..len)
            .map(|_| char::from(alphabet[rng.below(alphabet.len() as u64) as usize]))
            .collect()
    };

    let mut rng = Xorshift::new(0x9E3779B97F4A7C15);
    for _ in 0..100_000 {
        let relay = RELAY_PORTS[rng.below(2) as usize];
        let page = Page { port: relay };
        let (name, pages): (String, bool) = match rng.below(8) {
            0 => ("127.0.0.1".into(), true),
            1 => (
                ["localhost", "LocalHost", "localhost."][rng.below(3) as usize].into(),
                true,
            ),
            2 => (Ipv4Addr::from(rng.next() as u32).to_string(), false),
            3 => (
                format!(
                    "[{}]",
                    std::net::Ipv6Addr::from(u128::from(rng.next()) << rng.below(64))
                ),
                false,
            ),
            4 => (format!("{}.localhost", label(&mut rng)), false),
            5 => (format!("rebound{}.example", rng.below(100)), false),
            6 => (
                format!("{}.{}.example", rng.below(256), rng.below(256)),
                false,
            ),
            7.. => (
                ["127.0.0.2", "127.1", "[::1]", "0.0.0.0"][rng.below(4) as usize].into(),
                false,
            ),
        };
        let port: Option<u16> = match rng.below(3) {
            0 => None,
            1 => Some(relay),
            2.. => Some(rng.below(65536) as u16),
        };
        let (host, at_page) = match (rng.below(8), port) {
            (0, Some(_) | None) => (format!("{name}:x"), false),
            (1.., Some(p)) => (format!("{name}:{p}"), pages && p == relay),
            (1.., None) => (name.clone(), pages && relay == HTTP_PORT),
        };
        let schemes = [
            ("http", 80, true),
            ("ws", 80, true),
            ("https", 443, false),
            ("wss", 443, false),
        ];
        let (scheme, default, scheme_ok) = schemes[rng.below(4) as usize];
        let (origin, own) = match rng.below(7) {
            0 => (None, true),
            1 => {
                let p = port.unwrap_or(HTTP_PORT);
                match (port.is_none() || p == default) && rng.below(2) == 0 {
                    true => (
                        Some(format!("{scheme}://{name}")),
                        scheme_ok && default == relay,
                    ),
                    false => (
                        Some(format!("{scheme}://{name}:{p}")),
                        scheme_ok && p == relay,
                    ),
                }
            }
            2 => (
                Some(format!(
                    "{scheme}://{name}:{}",
                    port.unwrap_or(default).wrapping_add(1)
                )),
                false,
            ),
            3 => (Some(format!("{scheme}://other.example")), false),
            4 => (Some("null".to_string()), false),
            5 => (Some(format!("file://{name}")), false),
            6.. => (Some("not text".to_string()), false),
        };
        let origin_header = match origin.as_deref() {
            None => Header::Absent,
            Some("not text") => Header::NotText,
            Some(o) => Header::Text(o),
        };
        let (host_header, answered_if) = match rng.below(10) {
            0 => (Header::Absent, origin.is_none()),
            1 => (Header::NotText, false),
            2.. => (Header::Text(&host), at_page && own),
        };
        assert_eq!(
            admit(page, host_header, origin_header).is_ok(),
            answered_if,
            "relay :{relay} Host {host_header:?} Origin {origin_header:?}"
        );
    }

    // Targeted hardening checks for Host / Origin parsing edge cases.
    let p6901 = Page { port: 6901 };
    assert!(admit(p6901, Header::Text("localhost.:6901"), Header::Absent).is_ok());
    assert!(admit(p6901, Header::Text("localhost..:6901"), Header::Absent).is_err());
    assert!(admit(p6901, Header::Text("[localhost]:6901"), Header::Absent).is_err());
    assert!(admit(p6901, Header::Text("[localhost"), Header::Absent).is_err());
    assert!(admit(p6901, Header::Text("[127.0.0.1]junk"), Header::Absent).is_err());
    assert!(admit(
        p6901,
        Header::Text("localhost:6901"),
        Header::Text("https://localhost:6901")
    )
    .is_err());
    assert!(admit(
        p6901,
        Header::Text("localhost:6901"),
        Header::Text("wss://localhost:6901")
    )
    .is_err());
    assert!(admit(p6901, Header::Duplicate, Header::Absent).is_err());
    assert!(admit(p6901, Header::Text("localhost:6901"), Header::Duplicate).is_err());

    // Every `<label>.localhost` Host is refused.
    let mut rng = Xorshift::new(0x2545_F491_4F6C_DD1D);
    for _ in 0..20_000 {
        let relay = RELAY_PORTS[rng.below(2) as usize];
        let under = ["localhost", "LOCALHOST", "localhost."][rng.below(3) as usize];
        let name = format!("{}.{under}", label(&mut rng));
        let host = match rng.below(3) {
            0 => name.clone(),
            1 => format!("{name}:{relay}"),
            2.. => format!("{name}:{}", rng.below(65536)),
        };
        let origin = format!("http://{host}");
        for origin in [Header::Absent, Header::Text(&origin)] {
            assert!(
                admit(Page { port: relay }, Header::Text(&host), origin).is_err(),
                "relay :{relay} Host {host} Origin {origin:?}"
            );
        }
    }
}

#[test]
fn ssh_shell_quoting_status_and_destination_rules() {
    use std::os::unix::process::ExitStatusExt;

    fn shell_words(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut word: Option<String> = None;
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                ' ' | '\t' => words.extend(word.take()),
                '\'' => {
                    let w = word.get_or_insert_with(String::new);
                    loop {
                        match chars.next() {
                            Some('\'') => break,
                            Some(q) => w.push(q),
                            None => panic!("{line:?}: unclosed single quote"),
                        }
                    }
                }
                '\\' => match chars.next() {
                    Some(e) => word.get_or_insert_with(String::new).push(e),
                    None => panic!("{line:?}: trailing backslash"),
                },
                'a'..='z' => word.get_or_insert_with(String::new).push(c),
                special => panic!("{line:?}: {special:?} unquoted"),
            }
        }
        words.extend(word);
        words
    }

    const SPECIAL: &[char] = &[
        '\'', '"', '\\', '$', '`', '!', '*', '?', '[', ']', '{', '}', '(', ')', '<', '>', '|', '&',
        ';', '#', '~', ' ', '\t', '\n', '-', '=', '%', '/', 'é',
    ];
    let mut rng = Xorshift::new(0xA0761D6478BD642F);
    let draw = |rng: &mut Xorshift, most: u64| -> String {
        (0..rng.below(most))
            .map(|_| match rng.below(3) {
                0 => SPECIAL[rng.below(SPECIAL.len() as u64) as usize],
                1 => char::from(b'a' + rng.below(26) as u8),
                2.. => char::from(1 + rng.below(127) as u8),
            })
            .collect()
    };
    for _ in 0..2_000 {
        let args: Vec<String> = (0..rng.below(4)).map(|_| draw(&mut rng, 24)).collect();
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let parsed = shell_words(&ssh::line(&refs));
        assert_eq!(parsed[0], "skiff");
        assert_eq!(parsed[1..], args[..]);
    }
    for i in 0..2_000u32 {
        let daemon = match i % 5 {
            0 => ssh::Daemon::Default,
            1.. => {
                let mut s = String::from("x");
                s.extend(draw(&mut rng, 16).chars().filter(|c| !c.is_control()));
                if rng.below(6) == 0 {
                    s.insert_str(0, "--");
                }
                ssh::Daemon::In(ssh::Runtime::parse(&s).unwrap())
            }
        };
        let args = ssh::attach_args(&daemon);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let words = shell_words(&ssh::line(&refs));
        assert_eq!(words[..2], ["skiff", "attach"]);
        let runtime = crate::Which::Runtime;
        let mut parsed =
            crate::parse_args(words[2..].iter().cloned(), &[runtime.flag().name]).unwrap();
        let folder = crate::folder(crate::given(&mut parsed, runtime)).unwrap();
        let want = match &daemon {
            ssh::Daemon::Default => runtime.flag().default,
            ssh::Daemon::In(r) => r.as_str(),
        };
        assert_eq!(folder, PathBuf::from(want));
    }
    assert!(ssh::Runtime::parse("").is_err());
    for bad in [
        "/run/a\nb",
        "/run/a\rb",
        "/run/a\tb",
        "/run/a\0b",
        "/run/a\x7fb",
    ] {
        assert!(
            ssh::Runtime::parse(bad).is_err(),
            "accepted control char in {bad:?}"
        );
    }

    for code in 0..=u8::MAX {
        let status = std::process::ExitStatus::from_raw(i32::from(code) << 8);
        let got = ssh::Unopened::of(status);
        match code {
            255 => assert_eq!(got, ssh::Unopened::NoDoor),
            0..=254 => assert_eq!(got, ssh::Unopened::Exited(status)),
        }
    }
    for signal in 1..32 {
        let killed = std::process::ExitStatus::from_raw(signal);
        assert_eq!(ssh::Unopened::of(killed), ssh::Unopened::Exited(killed));
    }

    let mut rng = Xorshift::new(0x3C6EF372FE94F82B);
    let mut read = 0;
    for _ in 0..50_000 {
        let s: String = (0..rng.below(12))
            .map(|_| match rng.below(10) {
                0 => '-',
                1 => [' ', '\t', '\n', 'é', '\u{7f}'][rng.below(5) as usize],
                2.. => char::from(b'!' + rng.below(94) as u8),
            })
            .collect();
        let valid = !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_graphic());
        match ssh::Destination::parse(&s) {
            Ok(d) => {
                assert!(valid);
                assert_eq!(d.to_string(), s);
                read += 1;
            }
            Err(_) => assert!(!valid),
        }
    }
    assert!(read > 5_000);
}

#[tokio::test]
async fn decoupled_to_daemon_prevents_bidirectional_pipe_deadlock_on_large_selection() {
    let (door_tx, _asks) = mpsc::unbounded_channel();
    // Small 8 KiB pipes: synchronous bidirectional writes of 256 KiB would deadlock immediately.
    let (mut control_tx, control_in) = tokio::io::duplex(8 << 10);
    let (to_daemon, mut control_rx) = tokio::io::duplex(8 << 10);
    let (page_tx, mut page_rx) = mpsc::channel(64);
    let (says_tx, says_rx) = mpsc::unbounded_channel();
    let from_page = Box::pin(stream::unfold(says_rx, |mut rx| async {
        rx.recv().await.map(|m| (m, rx))
    }));

    let relay = tokio::spawn(async move {
        let mut page = ChannelPage(page_tx);
        session::converse(
            MockDoor { tx: door_tx },
            MockControl::new(control_in),
            to_daemon,
            from_page,
            &mut page,
        )
        .await
    });

    // Browser sends a large 256 KiB Up::Selection (much larger than the 8 KiB to_daemon pipe).
    let big_sel = Selection::new(vec![Representation::bytes(
        MimeType::parse("application/octet-stream").unwrap(),
        vec![0x5Au8; 256 << 10],
    )
    .unwrap()])
    .unwrap();
    let up_msg = Up::Selection(big_sel.clone());
    says_tx
        .send(Ok(Message::Binary(
            encode_from_page(&FromPage::Up(up_msg.clone())).into(),
        )))
        .unwrap();

    // Daemon writes a 256 KiB Down::Selection BEFORE reading anything from control_rx.
    let down_sel = Down::Selection(big_sel);
    let down_clone = down_sel.clone();
    let daemon_writer = tokio::spawn(async move {
        write_framed_msg(&mut control_tx, &down_clone).await;
        control_tx
    });

    // Page receives the full 256 KiB Down::Selection (proving control stdout is never blocked!).
    let Message::Binary(got_down) = within("receive large Down::Selection", page_rx.recv())
        .await
        .expect("page received message")
    else {
        panic!("expected binary ToPage");
    };
    assert_eq!(decode_to_page(&got_down).unwrap(), ToPage::Down(down_sel));
    let _control_tx = daemon_writer.await.unwrap();

    // Now daemon reads the 256 KiB Up::Selection from control_rx.
    assert_eq!(read_framed_msg::<Up>(&mut control_rx).await, up_msg);

    drop(says_tx);
    assert!(matches!(
        within("relay shutdown", relay).await.unwrap(),
        session::SessionEnd::PageClosed
    ));
}

#[tokio::test(start_paused = true)]
async fn lane_open_times_out_when_door_stalls() {
    #[derive(Clone)]
    struct HangingDoor;
    impl lane::Door for HangingDoor {
        type Stream = DuplexStream;
        async fn connect(self) -> Result<DuplexStream, std::io::Error> {
            std::future::pending().await
        }
    }

    let (cap, _) = sample_open();
    let raw = encode_lane_opening(&LaneOpening {
        capability: cap,
        holds: Holds::Nothing,
    });
    let res = lane::Lane::<DuplexStream>::Closed
        .open(HangingDoor, &raw)
        .await;
    let err = res.err().unwrap();
    assert!(matches!(err, lane::LaneOpenError::Timeout(_)));
    assert_eq!(
        session::RelayError::Lane(err).wire(),
        RelayEnded::LaneRefused(ws::failure("timed out opening lane socket"))
    );
}

#[test]
fn relay_keeps_the_source_until_classification_and_truncation() {
    use session::{ControlStage, RelayError, SessionEnd};
    use ssh::ControlError;
    use std::error::Error;
    use std::io;
    use std::os::unix::process::ExitStatusExt;

    let long = "é".repeat(Failure::MAX_LEN + 50);
    let io = io::Error::other(long.clone());
    let end = SessionEnd::Relay(RelayError::Lane(lane::LaneOpenError::Connect(io)));
    let error = end.source().unwrap().source().unwrap().source().unwrap();
    assert_eq!(error.downcast_ref::<io::Error>().unwrap().to_string(), long);
    let bounded = ws::failure(format!("connecting lane socket: {long}"));
    assert_eq!(
        end.to_string(),
        format!("lane refused: {}", bounded.detail())
    );
    let SessionEnd::Relay(error) = end else {
        unreachable!()
    };
    assert_eq!(error.wire(), RelayEnded::LaneRefused(bounded));

    let status = std::process::ExitStatus::from_raw(255 << 8);
    for stage in [ControlStage::Unopened, ControlStage::Opened] {
        let err = RelayError::Control(
            stage,
            ControlError::Exited {
                status,
                write: Some(io::ErrorKind::BrokenPipe.into()),
            },
        );
        assert_eq!(
            err.source()
                .unwrap()
                .source()
                .unwrap()
                .downcast_ref::<io::Error>()
                .unwrap()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        let expected = match stage {
            ControlStage::Unopened => RelayEnded::NoDoor,
            ControlStage::Opened => {
                RelayEnded::ControlEnded(ws::failure(format!("ssh exited ({status})")))
            }
        };
        assert_eq!(err.wire(), expected);
    }

    let e = envelope::inspect_frame(&[8, 128, 128, 128, 128, 16]).unwrap_err();
    assert!(e.source().unwrap().is::<std::num::TryFromIntError>());
    assert_eq!(
        RelayError::Malformed("lane frame", e).wire(),
        RelayEnded::Malformed(ws::failure(
            "lane frame: protobuf wire decode failed: frame.version exceeds u32"
        ))
    );
}
