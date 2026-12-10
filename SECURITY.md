# Security

## Reporting a vulnerability

Report vulnerabilities privately on GitHub: open the repository's **Security** tab and
choose **Report a vulnerability**. Please do not open a public issue. Include the version
(`skiff --version`), platform, and reproduction steps.

## Supported versions

Security fixes are delivered on `main` and in the latest release.

## Security model

Whoever holds an attached session has full interactive control of the streamed desktop
(screen, pointer, keyboard, Apple Pencil Pro stylus, clipboard, audio, microphone). `skiff`
adds no authentication or transport encryption of its own: **SSH** authenticates and encrypts
the control stream, an external encrypted tunnel carries the video lane, and every other hop
stays on localhost or local Unix sockets.

### Daemon & local Unix sockets

- **No listening network ports**: the daemon binds only two Unix domain sockets inside its
  runtime directory (`--runtime`, default `/run/skiff`). `Runtime::open` inspects the path
  without following symlinks (`symlink_metadata`), requiring a directory owned by the
  daemon's UID with neither group- nor world-write bits (`mode & 0o022 == 0`).
- **Race-free socket creation & file hygiene**: both Unix sockets are bound inside a
  private `0700` staging subdirectory, `chmod`ed to their final mode (`0600` for `control`,
  `0660` for `lane-stream`), and atomically `rename`d into place, eliminating any
  bind-to-chmod permission window. Private files (such as `$RUNTIME/keymap`) are written
  with `O_NOFOLLOW` and mode `0600`. Both sockets are unlinked on graceful shutdown.
- **Control socket (`$RUNTIME/control`)**: mode `0600`, additionally verified on every
  accepted connection via `SO_PEERCRED` (Linux) / `getpeereid` (macOS) so only the daemon's
  own UID is admitted even if filesystem permissions are widened.
- **`skiff attach` isolates local queries**: every connection to `$RUNTIME/control` begins
  with a framed `Opening` message (`Join`, `Stats`, `Screenshot`, or `Open`) subject to a
  10-second handshake timeout and `MAX_OPENING` (16 KiB) limit. `skiff attach` writes
  `Opening::Join` itself before splicing stdin/stdout, so remote viewers speak pure
  `Down`/`Up` from byte 0 and can never issue local control queries (`stats`, `screenshot`,
  `open`). Query clients verify that the `Answer` variant matches the `Opening` sent.
- **Single-seat displacement & atomic token isolation**: at most one session occupies the
  daemon's seat at a time. Displacement synchronously releases all held keys/buttons/stylus,
  clears pending resize requests, and stops audio/microphone streams under the seat lock
  before the new session begins, flushes `Down::Ended(Displaced)` to the outgoing viewer,
  and cancels the outgoing reader behind a private `SeatToken` (tagged on every `AudioCommand`
  and `AudioSink` callback) so stale buffered bytes or late audio callbacks can never mutate
  or disturb the incoming session.

### Capability tokens & video lane

- **Lane socket (`$RUNTIME/lane-stream`)**: mode `0660`, accessible to the tunnel's local
  group. The lane carries video `Frame`s strictly one way (daemon to viewer) after a single
  `LaneOpening` handshake bounded by a 10-second timeout, `MAX_LANE_OPENING` (256 bytes),
  and a 16-connection handshake concurrency semaphore.
- **256-bit capability**: for each seated session, the daemon mints a 32-byte capability
  from the OS CSPRNG (`getrandom`) and sends it in `Down::Open` over SSH. A lane connection
  must present the exact capability in `LaneOpening`; mismatches are closed silently without
  reading further bytes.
- **Memory & dump hygiene**: capabilities are compared in constant time, redacted in `Debug`
  formatting, never passed in `argv`, environment variables, files, or logs, and cleared
  with volatile writes on drop across `Capability`, protobuf decode/encode temporaries,
  `Framer` buffers, `lane-stream` handshakes, and relay control/lane buffers. Both the
  daemon and relay disable core dumps at startup (`RLIMIT_CORE = 0`) and, on Linux, call
  `prctl(PR_SET_DUMPABLE, 0)` to block ptrace/core memory disclosure.

### Strict protobuf boundary

- **Edition 2023 schema with `CLOSED` enums & recursive unknown-field rejection**: all three
  language boundaries (`src/protocol/`, `apple/Sources/SkiffWire/`, `web/src/wire/`) reject
  unknown fields and unknown closed-enum values recursively across every message and
  submessage. Both peers pin the exact SHA-256 of `proto/skiff.proto` in `Open.schema`;
  schema mismatches end immediately without retrying.
- **Bounded framing & allocations**: every length-delimited reader enforces a 5-byte varint
  cap (`MAX_VARINT_BYTES = 5`) and per-message-kind ceilings (`MAX_OPENING = 16 KiB`,
  `MAX_LANE_OPENING = 256 B`, `MAX_UP = 17 MiB`, `MAX_MESSAGE = 64 MiB`) before allocating
  or reading the body. `Framer` reclaims oversized buffer allocations back to 64 KiB once
  drained. Clipboard `Selection` payloads are capped at 16 MiB total across representations;
  `Link` URLs require `http://` or `https://` with valid RFC 3986 URI syntax and a
  non-empty host.
- **Synchronous input state validation**: the daemon validates every `KeyboardEnter`, `Key`,
  `PointerFrame`, and `TabletFrame` (`TabletState` proximity/tip/button balance) transition
  against `InputState` before touching the desktop backend. Protocol violations emit
  `Down::Ended(Refused)`, release all held inputs, and close the session atomically.
- **Bounded control output & immediate overflow teardown**: `ControlSink` coalesces
  cursor/selection slots, yields periodically so audio bursts cannot starve cursor or
  selection updates, caps queued audio packets, and bounds discrete control messages so a
  stalled peer cannot exhaust daemon memory. When `ControlSink::Overflowed` or a control
  write error occurs, the daemon immediately cancels the control reader and vacates the
  seat.

### Local relay (`skiff relay`)

- **Loopback only & bounded concurrency**: binds `127.0.0.1` only and caps concurrent
  `/ws` sessions (returning `503 Service Unavailable` when full). Anyone able to connect to
  `127.0.0.1` on the viewer machine can reach the relay, so run `skiff relay` only on a
  single-user local host.
- **`Host` and `Origin` enforcement**: middleware rejects duplicate `Host` or `Origin`
  headers, rejects any request whose `Host` is not `127.0.0.1` or `localhost` (with at most
  one trailing dot) at the relay's exact port (blocking DNS rebinding, IPv6/trailing-junk
  smuggling, and `<label>.localhost` subdomains), and rejects any browser request whose
  `Origin` is not plaintext `http`/`ws` matching that exact host and normalized port.
- **Hardened HTTP & WebSocket headers**: every HTTP response sets
  `Cross-Origin-Opener-Policy: same-origin`, `Cross-Origin-Embedder-Policy: require-corp`,
  `Cross-Origin-Resource-Policy: same-origin`, `X-Frame-Options: DENY`,
  `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, and a strict
  `Content-Security-Policy` (`frame-ancestors 'none'`, `script-src 'self'`,
  `worker-src 'self'`, `connect-src 'self'`). WebSocket upgrades enforce both
  `max_message_size` and `max_frame_size` (`MAX_MESSAGE`).
- **Hardened SSH subprocess invocation**: invokes `ssh -T -e none -o BatchMode=yes -- <dest>
  skiff attach`, rejects control characters in `--runtime`, decouples SSH stdin writes via
  a bounded writer task to prevent bidirectional pipe deadlocks on large `Up::Selection`
  messages, and bounds `lane.open()` with a 10-second timeout.
- **Minimal attack surface**: WebSocket text messages and malformed envelopes are refused
  with `RelayEnded::Malformed`; no legacy HTTP proxy hooks, `SKIFF_DEBUG_*` environment
  backdoors, or unauthenticated endpoints exist.
