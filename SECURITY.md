# Security

## Reporting a vulnerability

Report vulnerabilities privately on GitHub: open the repository's **Security** tab and
choose **Report a vulnerability**. Please do not open a public issue. Include the version
(`voxl --version`), platform, and reproduction steps.

## Supported versions

Security fixes are delivered on `main` and in the latest release.

## Security model

Whoever holds an attached session has full interactive control of the streamed desktop
(screen, input, clipboard, audio, microphone). `voxl` adds no authentication or transport
encryption of its own: **SSH** authenticates and encrypts the control stream, an external
encrypted tunnel carries the video lane, and every other hop stays on localhost or local
Unix sockets.

### Daemon & local Unix sockets

- **No listening network ports**: the daemon binds only two Unix domain sockets inside its
  runtime directory (`--runtime`, default `/run/voxl`), which must be owned by the daemon's
  user and not group/world-writable.
- **Control socket (`$RUNTIME/control`)**: mode `0600`, additionally verified on every
  accepted connection via `SO_PEERCRED` (Linux) / `getpeereid` (macOS) so only the daemon's
  own UID is admitted even if filesystem permissions are widened.
- **`voxl attach` isolates local queries**: every connection to `$RUNTIME/control` begins
  with a framed `Opening` message (`Join`, `Stats`, `Screenshot`, or `Open`). `voxl attach`
  writes `Opening::Join` itself before splicing stdin/stdout, so remote viewers speak pure
  `Down`/`Up` from byte 0 and can never issue local control queries (`stats`, `screenshot`,
  `open`).
- **Single-seat displacement**: at most one session occupies the daemon's seat at a time.
  Displacement synchronously releases all held keys/buttons and stops audio/microphone
  streams before the new session begins, flushes `Down::Ended(Displaced)` to the outgoing
  viewer, and cancels the outgoing reader behind a private `SeatToken` so stale buffered
  bytes can never mutate or release inputs for the incoming session.

### Capability tokens & video lane

- **Lane socket (`$RUNTIME/lane-stream`)**: mode `0660`, accessible to the tunnel's local
  group. The lane carries video `Frame`s strictly one way (daemon to viewer) after a single
  `LaneOpening` handshake.
- **256-bit capability**: for each seated session, the daemon mints a 32-byte capability
  from the OS CSPRNG (`getrandom`) and sends it in `Down::Open` over SSH. A lane connection
  must present the exact capability in `LaneOpening`; mismatches are closed silently without
  reading further bytes.
- **Memory & dump hygiene**: capabilities are compared in constant time, redacted in `Debug`
  formatting, never passed in `argv`, environment variables, files, or logs, and cleared
  with volatile writes on drop (including temporary `LaneOpening` decode buffers). Both the
  daemon and relay disable core dumps at startup (`RLIMIT_CORE = 0`).

### Strict protobuf boundary

- **Edition 2023 schema with `CLOSED` enums & recursive unknown-field rejection**: all three
  language boundaries (`src/protocol/`, `apple/Sources/VoxlWire/`, `web/src/wire/`) reject
  unknown fields and unknown closed-enum values recursively across every message and
  submessage. Both peers pin the exact SHA-256 of `proto/voxl.proto` in `Open.schema`;
  schema mismatches end immediately without retrying.
- **Bounded framing & allocations**: every length-delimited reader enforces a 5-byte varint
  cap and a hard `MAX_MESSAGE` ceiling (64 MiB) before allocating or reading the body.
  Clipboard `Selection` payloads are capped at 16 MiB total across representations; `Link`
  URLs require `http://` or `https://` with valid RFC 3986 URI syntax and a non-empty host.
- **Synchronous input state validation**: the daemon validates every `KeyboardEnter`, `Key`,
  and `PointerFrame` transition against `InputState` before touching the desktop backend.
  Protocol violations emit `Down::Ended(Refused)`, release all held inputs, and close the
  session atomically.
- **Bounded control output**: `ControlSink` coalesces cursor/selection slots, caps queued
  audio packets, and bounds discrete control messages so a stalled peer cannot exhaust
  daemon memory.

### Local relay (`voxl relay`)

- **Loopback only**: binds `127.0.0.1` only. Anyone able to connect to `127.0.0.1` on the
  viewer machine can reach the relay, so run `voxl relay` only on a single-user local host.
- **`Host` and `Origin` enforcement**: middleware rejects any request whose `Host` is not
  `127.0.0.1` or `localhost` at the relay's exact port (blocking DNS rebinding and
  `<label>.localhost` subdomains), and rejects any browser request whose `Origin` does not
  match that exact host and port.
- **Cross-origin isolation**: every HTTP response sets
  `Cross-Origin-Opener-Policy: same-origin` and
  `Cross-Origin-Embedder-Policy: require-corp`, isolating the page's origin and enabling
  `SharedArrayBuffer` / `AudioWorklet`.
- **Minimal attack surface**: WebSocket text messages and malformed envelopes are refused
  with `RelayEnded::Malformed`; no legacy HTTP proxy hooks, `VOXL_DEBUG_*` environment
  backdoors, or unauthenticated endpoints exist.
