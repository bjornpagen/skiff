# skiff

Low-latency single-seat desktop streaming: 120 fps AV1 video, 48 kHz Opus audio & microphone,
and 240 Hz Apple Pencil Pro stylus input over Edition 2023 protobuf Unix sockets.

## Architecture

```
Web browser ──WebSocket (127.0.0.1)──▶ skiff relay ──ssh──▶ skiff attach ──▶ $RUNTIME/control ──▶ skiff daemon
                                           │                                                         ▲
                                           └──unix socket──▶ tunnel ──▶ $RUNTIME/lane-stream ────────┘

Native Apple viewer (iOS/iPadOS/macOS) ──▶ <name>.skiff (control) + <name>.skiff-lane (lane)
```

- **Protocol (`proto/skiff.proto`)**: One Edition 2023 protobuf schema with `CLOSED` enums,
  explicit field presence, `protovalidate` constraints, SHA-256 `SCHEMA_DIGEST` pinning,
  and recursive unknown-field rejection at every language boundary. Designed natively around
  **Quartz** and **Wayland** primitives:
  - `DisplayWish { width, height, scale_120 }` in physical pixels and 1/120th backing scale
    (`wp_fractional_scale_v1`); the decoded keyframe size is always the source of truth.
  - Sub-pixel `Point` coordinates in 1/256th picture pixels (`wl_fixed_t` precision).
  - Discriminated `Scroll` (`ContinuousScroll` with optional `ScrollPhase` vs.
    `DiscreteScroll` in 1/120th wheel detents).
  - **Apple Pencil Pro stylus (`Up::Tablet` / `TabletFrame`)**: 240 Hz zero-coalescing
    `ProximityIn`, `Motion` (up to 64 batched `TabletSample`s with pressure, hover distance,
    X/Y tilt in 1/256th degree, barrel-roll rotation in 1/256th degree, microsecond `dt_us`,
    tip up/down, and `Stylus`/`Stylus2`/`Stylus3` barrel/squeeze buttons), and `ProximityOut`.
  - 144 physical USB HID page `0x07` `KeyUsage` codes, plus `TextCommit` / `TextDelete` for
    non-physical text entry (on-screen keyboards, dictation).
  - Canonical bare lowercase MIME `Selection` clipboards (capped at 16 MiB total) and
    premultiplied BGRA8 `CursorImage` bitmaps.
- **Cross-platform multi-backend daemon (`src/backend.rs`, `src/wayland/`, `src/x11/`,
  `src/uinput.rs`, `src/quartz/`)**:
  - **Linux Wayland (`src/wayland/`)**: Native `ext_image_copy_capture_v1` /
    `zwlr_screencopy_v1` capture, `zwlr_output_manager_v1` dynamic resolution & fractional
    scaling, `ext_data_control_v1` / `zwlr_data_control_v1` MIME clipboard, and `reis::ei` /
    shared `/dev/uinput` input & Apple Pencil Pro tablet injection.
  - **Linux Xorg / Xvfb (`src/x11/`, `src/uinput.rs`)**: Quarantined X11 backend (`x11rb`
    is banned outside `src/x11/`) with MIT-SHM + XDamage capture, RandR CVT-RB dynamic
    resolution/DPI, XFixes cursor tracking, full `INCR` clipboard sync, XTEST/XKB/XI2 input,
    and shared `/dev/uinput` Apple Pencil Pro tablet + hi-res smooth scrolling. Selected
    automatically when `WAYLAND_DISPLAY` is unset or explicitly via `--backend x11`.
  - **macOS Quartz / ScreenCaptureKit (`src/quartz/`)**: Native 120 fps ScreenCaptureKit
    capture, scale-aware `CGDisplayMode` HiDPI switching, `NSPasteboard` MIME clipboard &
    `NSCursor` streaming, `CGEventPost` input, and native `IOHIDUserDevice` / Wacom tablet
    Apple Pencil Pro injection.
- **Single-seat daemon (`src/seat/`, `src/video/`, `src/session/`)**: Holds at most one
  seated session (`Seat::Empty | Seat::Taken(Session)`). A new `skiff attach` takes the seat,
  flushing `Down::Ended(Displaced)` to the previous viewer and synchronously releasing all
  held keys/buttons/stylus, pending resizes, and audio before the new session starts. A
  displaced viewer never auto-retries.
- **1-frame video lane (`LaneOpening` / `Frame`, `Up::Took`)**: `libaom` realtime
  screen-content AV1 (`av01`) encodes directly into the seated lane's spare buffer without
  holding the seat lock. Delivery is explicitly acknowledged via `Up::Took(version)` so slow
  links drop stale frames at the source instead of queueing.
- **First-class 48 kHz Opus audio & microphone (`src/audio/`)**: Audio travels on the
  control stream (`Down::Audio`, `Down::AudioStatus`, `Down::MicStatus`, `Up::Audio`,
  `Up::Mic`, `Up::MicPacket`) tagged with `SeatToken`, so video's 1-frame `Took` gate never
  stalls audio and displaced sessions can never interfere with the incoming seat:
  - **Linux**: PipeWire-only (`src/audio/pipewire/`) — captures the default sink monitor
    (`stream.capture.sink = true`) and exposes a virtual PipeWire microphone source
    (`Audio/Source/Virtual`).
  - **macOS**: Native Core Audio Process Taps (macOS 14.2+) + `AudioToolbox`
    (`kAudioFormatOpus`) in `src/audio/macos/`.
  - **Web**: WebCodecs `AudioDecoder` / `AudioEncoder` + `AudioWorklet`
    (`web/src/worklets/{audio,mic}.ts`).
  - **Apple**: Native `AudioToolbox` Opus + `AVAudioEngine` in `apple/`.
- **Zero-copy relay (`src/relay/`)**: Multiplexes `ssh -T -e none -o BatchMode=yes -- <dest> skiff attach`
  control and `--lane-socket` video over one WebSocket (`FromPage` / `ToPage`), forwarding
  `Down`, `Up`, and `Frame` bytes verbatim without re-encoding, decoupling SSH stdin writes
  against bidirectional pipe deadlocks, prioritizing control delivery over lane EOF, and
  serving the embedded web client on `127.0.0.1` with COOP/COEP/CORP/CSP and strict
  `Host`/`Origin` enforcement.
- **Shared viewer state machine** in `src/viewer/core.rs` decides when to attach, decode,
  acknowledge, reset the decoder and reopen the lane. The Rust code distinguishes a stale
  native read from a protocol error on the web. Swift and TypeScript retain the payloads,
  capability and frame IDs. Both adapters replay `apple/Fixtures/sessions.binpb`.

## Repository layout

| Path | Responsibility |
| --- | --- |
| `proto/` | `skiff.proto`, `fixtures.proto`, `buf.yaml`, `buf.gen.yaml`, `generate`, `check` |
| `src/viewer/` | Rust session transitions, ordered actions, native exports and browser table generator |
| `src/protocol/` | Strict Rust protobuf boundary over private `src/proto/` (`buffa`) |
| `src/backend.rs` | Platform-neutral `Capture`, `CaptureFactory`, `Resize`, `DesktopSink`, `ClipboardSink` traits |
| `src/seat/` | Single-seat `Desk`, `Seat`, `Session`, `SeatToken`, `Link`, `Viewer`, `ControlSink`, `InputState` (`TabletState`), cross-platform `Wake` (`ppoll`/`kqueue`) |
| `src/session/` | Local socket listeners, `skiff attach` (`Opening::Join`), queries, control & lane I/O |
| `src/video/`, `src/av1/` | Capture/encode pacing loop, damage tracking, `libaom` realtime 120 fps AV1 encoder |
| `src/audio/` | 48 kHz Opus coordinator, jitter buffer, Linux PipeWire (`pipewire/`) & macOS Core Audio (`macos/`) |
| `src/wayland/` | Native Linux Wayland backend (`capture`, `screen`, `input`, `clipboard`) |
| `src/x11/`, `src/uinput.rs` | Quarantined Linux X11 backend + shared `/dev/uinput` Apple Pencil Pro / input injector |
| `src/quartz/` | Native macOS Quartz / ScreenCaptureKit backend (`capture`, `screen`, `input`, `tablet`, `hid_tablet`, `desktop`) |
| `src/relay/` | Zero-copy HTTP/WebSocket relay, `Host`/`Origin` gate, COOP/COEP/CORP/CSP headers, `ssh` transport |
| `web/` | Browser client (TypeScript 7 / `tsgo`, `oxlint`, `oxfmt`, WebCodecs, `AudioWorklet`) |
| `apple/` | Swift 6 package (`SkiffWire`, `Skiff`, `SkiffVideoToolbox`, `SkiffView`, `SkiffSockets`), `App`, `Smoke`, and `.binpb` fixtures |

## Quick start

### Dependencies

- **Linux daemon + relay**: Rust (`rust-toolchain.toml`), `pkg-config`, `clang`, `libaom`,
  `libyuv`, `libopus`, `libpipewire-0.3`, Wayland / X11 dev libs (`libX11`, `libXext`,
  `libxcb`), and `esbuild`. Run `nix-shell` (`shell.nix`) to enter a complete build environment.
- **macOS daemon + relay**: Rust, `aom`, `libyuv`, `pkgconf`, `esbuild` (system
  `ScreenCaptureKit`, `CoreGraphics`, `AppKit`, `IOKit`, `AudioToolbox`, and `CoreAudio`
  frameworks are linked natively). Grant **Screen Recording** and **Accessibility**
  permissions when running the macOS host daemon.
- **Offline Rust builds**: `build.rs` bundles `web/src/` using committed tree-shaken
  `@bufbuild/protobuf` runtime modules under `web/src/gen/runtime/`, so `cargo build`,
  `cargo test`, and `cargo package --locked` require **zero** `node_modules`.

### Build & run

```sh
cargo build --release
```

On the desktop host (Linux Wayland/X11 or macOS — listens on Unix sockets only):

```sh
# Linux (auto-selects Wayland when $WAYLAND_DISPLAY is set, else X11 via $DISPLAY;
# override explicitly with --backend wayland or --backend x11):
./target/release/skiff --runtime /run/skiff

# macOS (uses Quartz / ScreenCaptureKit automatically):
./target/release/skiff --runtime /tmp/skiff-run
```

On the viewer machine (open a tunnel whose local Unix socket forwards to the daemon's
`$RUNTIME/lane-stream`):

```sh
./target/release/skiff relay --lane-socket /tmp/skiff-lane --ssh desktop --port 6901
```

Open `http://127.0.0.1:6901/` in Chrome or Edge (requires WebCodecs video & audio,
`MediaStreamTrackGenerator`, `ClipboardItem`, Keyboard Lock, and cross-origin isolation).

### Pasting text in the browser

Focus the destination on the remote desktop. For tools that type individual keys
(such as Skydive), move to the top-right toolbar, click **T** (Paste text), and
dictate or type in the local editor. Enter adds a line. Click **Paste** to send
the whole draft once, or press Escape to discard it. A multiline text insertion
into the desktop's keyboard field also opens this editor for review.

Plain-text browser pastes, including dictation tools that paste without a shortcut,
go directly to the focused remote app. Both paths use the remote clipboard and
leave the browser machine's clipboard alone. Skiff sends no extra Return.
A shell without bracketed paste may execute newlines in the text itself.
The limit is 16 MiB of UTF-8 text without NUL characters.

### Subcommands & flags

| Command | Purpose |
| --- | --- |
| `skiff [--runtime DIR] [--backend auto\|wayland\|x11]` | Run the single-seat daemon (default `/run/skiff`; `--backend` is Linux-only) |
| `skiff attach [--runtime DIR]` | Invoked over `ssh` by the relay; writes `Opening::Join` then splices stdio |
| `skiff relay --lane-socket PATH --ssh DEST --port PORT [--runtime DIR]` | Run the local `127.0.0.1` HTTP/WebSocket relay |
| `skiff stats [--runtime DIR]` | Query pipeline histograms and seated session state as JSON |
| `skiff screenshot [--runtime DIR]` | Capture the current display as a PNG on stdout |
| `skiff open [--runtime DIR] LINK` | Send an `http`/`https` link to the seated viewer (exit `0` told, `1` nobody/unreachable, `2` refused) |

## Codegen & verification

Run `pnpm install --frozen-lockfile` and install Buf, Swift, `protoc-gen-buffa`
and `protoc-gen-buffa-packaging` at 0.10.0. For project-local binaries run
`cargo install --root target/codegen --locked --version 0.10.0 protoc-gen-buffa protoc-gen-buffa-packaging`.
The generator rejects wire-type mismatches so all clients classify malformed
messages consistently. Run `./proto/generate` after
a schema change and `./proto/check` to check for drift. The generator builds
`protoc-gen-swift` from the revision in `apple/Package.resolved` and uses
the workspace's locked esbuild binary.

```sh
# 1. Protocol lint + zero-drift codegen check
./proto/check

# 2. Rust formatting, lints, unit/integration tests, and offline crate packaging
cargo fmt --check
cargo clippy --all-targets --locked -j 4 -- -D warnings
cargo test --locked -j 4
cargo package --locked

# 3. Web formatting (oxfmt), type-aware lint (oxlint), typecheck (tsgo), and Node tests
pnpm check

# 4. Swift package tests (SkiffWire, Skiff, SkiffVideoToolbox, SkiffSockets)
(cd apple && swift test -j 4)
```

### Viewer policy and Apple builds

Edit `src/viewer/core.rs` and run `src/viewer/generate` from the checkout to refresh both
adapters. The Cargo build checks those files for drift. The browser executes a static
transition table generated by Rust under the existing content security policy. The
simulator and macOS Swift package use the native variant of that table. The browser and
native adapters own platform I/O, message conversion, frame delivery and media playback.

On iOS hardware, both apps link the Rust session machine and the same canonical length
parser that the daemon uses. The Xcode projects run `apple/build-session`. The repository
toolchain and its `aarch64-apple-ios` target must already be installed. The script runs the
local compiler directly, checks the Swift tags and rejects unresolved runtime symbols.
Regenerate existing Xcode projects after changing the build phases. Both projects need
the Rust phase before compilation and the archive in the device-only linker flags.

Run `apple/build-session --preflight` to check the local device inputs before an Xcode
build. It looks for the compiler and nonempty iOS `core` and `compiler_builtins` libraries
without compiling or downloading anything. A device build still needs to verify the
toolchain and link the archive. For an offline cross-check set `SKIFF_VIEWER_RUSTC`
to an installed compiler's absolute path. If using separately built target libraries,
set `SKIFF_VIEWER_RLIBS` to the directory containing the matching `libcore.rlib` and
`libcompiler_builtins.rlib`. Use the same overrides for the check and build.
`sh apple/Tests/build-session.sh` exercises the input checks with local fixtures.

Other iOS device apps using the Swift package must link the archive in their final app
target as well. From the checkout, run `apple/build-session "$DERIVED_FILE_DIR/libskiff_viewer.a"`
in a device build phase before linking and include the output in the iPhoneOS linker flags.
The wire messages and the existing public Swift session methods are unchanged.

### Apple apps (`apple/App`, `apple/Smoke`)

Xcode projects are generated locally with [xcodegen](https://github.com/yonaskolb/XcodeGen)
and kept out of version control:

- **App (`apple/App`)**: Create `apple/App/Local.xcconfig` defining `DEVELOPMENT_TEAM`,
  `PRODUCT_BUNDLE_IDENTIFIER`, `SKIFF_APP_GROUP`, and optionally `SKIFF_MOUNTER_URL`, then run
  `apple/build-release` from this checkout for the M5 iPad. The app and its Swift packages use speed optimization and whole-module compilation. Rust and native code use level 3. For interactive development, run `cd apple/App && xcodegen && open Skiff.xcodeproj`. Uses a single lifetime `ScreenView`,
  off-main-thread `AVSampleBufferVideoRenderer`, zero-copy `CMBlockBuffer`, native
  `AudioToolbox` Opus audio & mic, Apple Pencil Pro 240 Hz `Up::Tablet` streaming, and
  `SkiffSockets` Unix socket mounts. If the pair disappears during a
  background stay, the foreground viewer can request it again through
  the mounting app’s existing private `dg/desktop.request` file. The mounting
  app observes writes and chooses the desktop. The viewer writes a constant
  byte, briefly retries around wake, and never creates a grant or starts a VPN.
- **Smoke (`apple/Smoke`)**: Run `cd apple/Smoke && xcodegen && open Smoke.xcodeproj` to
  decode `apple/Fixtures/av1.binpb` on-device via VideoToolbox or exercise the stand-in
  desktop.

## License

MIT (`LICENSE`). Links `libaom`, `libopus`, and (on Linux) `libyuv` and `libpipewire-0.3`.
