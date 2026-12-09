# voxl

Low-latency single-seat desktop streaming: AV1 video and 48 kHz Opus audio & microphone
over Edition 2023 protobuf Unix sockets.

## Architecture

```
Web browser ──WebSocket (127.0.0.1)──▶ voxl relay ──ssh──▶ voxl attach ──▶ $RUNTIME/control ──▶ voxl daemon
                                           │                                                         ▲
                                           └──unix socket──▶ tunnel ──▶ $RUNTIME/lane-stream ────────┘

Native Apple viewer (iOS/iPadOS/macOS) ──▶ <name>.voxl (control) + <name>.voxl-lane (lane)
```

- **Protocol (`proto/voxl.proto`)**: One Edition 2023 protobuf schema with `CLOSED` enums,
  explicit field presence, `protovalidate` constraints, SHA-256 `SCHEMA_DIGEST` pinning,
  and recursive unknown-field rejection at every language boundary. Designed natively around
  **Quartz** and **Wayland** primitives:
  - `DisplayWish { width, height, scale_120 }` in physical pixels and 1/120th backing scale
    (`wp_fractional_scale_v1`); the decoded keyframe size is always the source of truth.
  - Sub-pixel `Point` coordinates in 1/256th picture pixels (`wl_fixed_t` precision).
  - Discriminated `Scroll` (`ContinuousScroll` with optional `ScrollPhase` vs.
    `DiscreteScroll` in 1/120th wheel detents).
  - 144 physical USB HID page `0x07` `KeyUsage` codes, plus `TextCommit` / `TextDelete` for
    non-physical text entry (on-screen keyboards, dictation).
  - Canonical bare lowercase MIME `Selection` clipboards (capped at 16 MiB total) and
    premultiplied BGRA8 `CursorImage` bitmaps.
- **Single-seat daemon (`src/seat/`, `src/video/`, `src/session/`)**: Holds at most one
  seated session (`Seat::Empty | Seat::Taken(Session)`). A new `voxl attach` takes the seat,
  flushing `Down::Ended(Displaced)` to the previous viewer and synchronously releasing all
  held inputs and audio before the new session starts. A displaced viewer never auto-retries.
- **1-frame video lane (`LaneOpening` / `Frame`, `Up::Took`)**: `libaom` realtime
  screen-content AV1 (`av01`) encodes directly into the seated lane's spare buffer. Delivery
  is explicitly acknowledged via `Up::Took(version)` so slow links drop stale frames at the
  source instead of queueing.
- **Quarantined legacy X11 backend (`src/x11/`)**: All X11/XShm/XDamage/RandR/XTEST/XFixes
  code is isolated under `src/x11/` (enforced by a unit test banning `x11rb` outside
  `src/x11/`), keeping the daemon core platform-free and ready for sibling Wayland and
  Quartz backends.
- **First-class 48 kHz Opus audio & microphone (`src/audio/`)**: Audio travels on the
  control stream (`Down::Audio`, `Down::AudioStatus`, `Down::MicStatus`, `Up::Audio`,
  `Up::Mic`, `Up::MicPacket`) so video's 1-frame `Took` gate never stalls audio:
  - **Linux**: PipeWire-only (`src/audio/pipewire/`) — captures the default sink monitor
    (`stream.capture.sink = true`) and exposes a virtual PipeWire microphone source
    (`Audio/Source/Virtual`).
  - **macOS**: Native Core Audio Process Taps (macOS 14.2+) + `AudioToolbox`
    (`kAudioFormatOpus`) in `src/audio/macos/`.
  - **Web**: WebCodecs `AudioDecoder` / `AudioEncoder` + `AudioWorklet`
    (`web/src/worklets/{audio,mic}.ts`).
  - **Apple**: Native `AudioToolbox` Opus + `AVAudioEngine` in `apple/`.
- **Zero-copy relay (`src/relay/`)**: Multiplexes `ssh <dest> voxl attach` control and
  `--lane-socket` video over one WebSocket (`FromPage` / `ToPage`), forwarding `Down`, `Up`,
  and `Frame` bytes verbatim without re-encoding, prioritizing control delivery over lane
  EOF via `biased;` select, and serving the embedded web client on `127.0.0.1` with
  COOP/COEP and `Host`/`Origin` enforcement.
- **Shared viewer state machine (`Session`)**: Web (`web/src/session/`) and Swift
  (`apple/Sources/Voxl/Session/`) run the same pure state machine (`Expecting::FirstKey |
  ResyncKey | Any(version)`), handling decoder loss via `Up::Took` + `Up::Watch(Nothing)`
  without reopening the lane and verified for 100% behavioral parity via
  `apple/Fixtures/sessions.binpb`.

## Repository layout

| Path | Responsibility |
| --- | --- |
| `proto/` | `voxl.proto`, `fixtures.proto`, `buf.yaml`, `buf.gen.yaml`, `generate`, `check` |
| `src/protocol/` | Strict Rust protobuf boundary over private `src/proto/` (`buffa`) |
| `src/seat/` | Single-seat `Desk`, `Seat`, `Session`, `SeatToken`, `Link`, `Viewer`, `ControlSink`, `InputState` |
| `src/session/` | Local socket listeners, `voxl attach` (`Opening::Join`), queries, control & lane I/O |
| `src/video/`, `src/av1/` | Capture/encode pacing loop, damage tracking, `libaom` realtime AV1 encoder |
| `src/audio/` | 48 kHz Opus coordinator, jitter buffer, Linux PipeWire (`pipewire/`) & macOS Core Audio (`macos/`) |
| `src/x11/` | Quarantined legacy X11 backend (`capture`, `screen`, `input`, `clipboard`, `cursor`, `desktop`) |
| `src/relay/` | Zero-copy HTTP/WebSocket relay, `Host`/`Origin` gate, COOP/COEP headers, `ssh` transport |
| `web/` | Browser client (TypeScript 7 / `tsgo`, `oxlint`, `oxfmt`, WebCodecs, `AudioWorklet`) |
| `apple/` | Swift 6 package (`VoxlWire`, `Voxl`, `VoxlVideoToolbox`, `VoxlView`, `VoxlSockets`), `App`, `Smoke`, and `.binpb` fixtures |

## Quick start

### Dependencies

- **Linux daemon + relay**: Rust (`rust-toolchain.toml`), `pkg-config`, `clang`, `libaom`,
  `libyuv`, `libopus`, `libpipewire-0.3`, X11 dev libs (`libX11`, `libXext`, `libxcb`), and
  `esbuild`. Run `nix-shell` (`shell.nix`) to enter a complete build environment.
- **macOS relay**: Rust, `aom`, `pkgconf`, `esbuild` (system `AudioToolbox` / `CoreAudio`
  frameworks are linked natively).
- **Offline Rust builds**: `build.rs` bundles `web/src/` using committed tree-shaken
  `@bufbuild/protobuf` runtime modules under `web/src/gen/runtime/`, so `cargo build`,
  `cargo test`, and `cargo package --locked` require **zero** `node_modules`.

### Build & run

```sh
cargo build --release
```

On the Linux desktop machine (listens on Unix sockets only):

```sh
DISPLAY=:1 ./target/release/voxl --runtime /run/voxl
```

On the viewer machine (open a tunnel whose local Unix socket forwards to the daemon's
`$RUNTIME/lane-stream`):

```sh
./target/release/voxl relay --lane-socket /tmp/voxl-lane --ssh desktop --port 6901
```

Open `http://127.0.0.1:6901/` in Chrome or Edge (requires WebCodecs video & audio,
`MediaStreamTrackGenerator`, `ClipboardItem`, Keyboard Lock, and cross-origin isolation).

### Subcommands & flags

| Command | Purpose |
| --- | --- |
| `voxl [--runtime DIR]` | Run the single-seat Linux daemon (default `/run/voxl`; needs `DISPLAY`) |
| `voxl attach [--runtime DIR]` | Invoked over `ssh` by the relay; writes `Opening::Join` then splices stdio |
| `voxl relay --lane-socket PATH --ssh DEST --port PORT [--runtime DIR]` | Run the local `127.0.0.1` HTTP/WebSocket relay |
| `voxl stats [--runtime DIR]` | Query pipeline histograms and seated session state as JSON |
| `voxl screenshot [--runtime DIR]` | Capture the current display as a PNG on stdout |
| `voxl open [--runtime DIR] LINK` | Send an `http`/`https` link to the seated viewer (exit `0` told, `1` nobody/unreachable, `2` refused) |

## Codegen & verification

Schema changes are regenerated with `./proto/generate` (requires `buf`,
`protoc-gen-buffa`, `protoc-gen-buffa-packaging`, `protoc-gen-swift`, `esbuild`, and
`pnpm install`) and checked for drift with `./proto/check`.

```sh
# 1. Protocol lint + zero-drift codegen check
./proto/check

# 2. Rust formatting, lints, unit/integration tests, and offline crate packaging
cargo fmt --check
cargo clippy --all-targets --locked -j 4 -- -D warnings
cargo test --locked -j 4
cargo package --locked

# 3. Web formatting (oxfmt), type-aware lint (oxlint), typecheck (tsgo), and Node tests
#    (includes 181 wire.binpb vectors + protovalidate oracle, 144 keys.binpb bijection,
#     6 av1.binpb streams, and 20/20 Swift sessions.binpb traces)
pnpm check

# 4. Swift package tests (VoxlWire, Voxl, VoxlVideoToolbox, VoxlSockets)
(cd apple && swift test -j 4)
```

### Apple apps (`apple/App`, `apple/Smoke`)

Xcode projects are generated locally with [xcodegen](https://github.com/yonaskolb/XcodeGen)
and kept out of version control:

- **App (`apple/App`)**: Create `apple/App/Local.xcconfig` defining `DEVELOPMENT_TEAM`,
  `PRODUCT_BUNDLE_IDENTIFIER`, `VOXL_APP_GROUP`, and optionally `VOXL_MOUNTER_URL`, then run
  `cd apple/App && xcodegen && open Voxl.xcodeproj`. Uses a single lifetime `ScreenView`,
  off-main-thread `AVSampleBufferVideoRenderer`, zero-copy `CMBlockBuffer`, native
  `AudioToolbox` Opus audio & mic, and `VoxlSockets` Unix socket mounts.
- **Smoke (`apple/Smoke`)**: Run `cd apple/Smoke && xcodegen && open Smoke.xcodeproj` to
  decode `apple/Fixtures/av1.binpb` on-device via VideoToolbox or exercise the stand-in
  desktop.

## License

MIT (`LICENSE`). Links `libaom`, `libyuv`, `libopus`, and (on Linux) `libpipewire-0.3`.
