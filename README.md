# voxl

A fork of [tembo/voxl](https://github.com/tembo/voxl) that went its own way: it carries the desktop over one stream through an HTTP CONNECT proxy, and lets the transport under it do its job.

Low-latency desktop streaming for the browser, written in Rust. voxl streams an X11
display as AV1 to a small web client that decodes
with WebCodecs, with input, clipboard, audio, microphone, file and folder transfer and
dynamic resolution. When the link slows, it skips screens rather than queue them, and ssh
is the only way in.

## Quick start

On the machine with the desktop, run the daemon (it listens on unix sockets only):

```sh
cargo install --git https://github.com/bjornpagen/voxl   # needs libaom, libyuv, Opus, PulseAudio and esbuild (see Usage)
DISPLAY=:1 voxl             # streams display :1 to the sessions that attach to it
```

On the machine you watch from, name the HTTP proxy that reaches the server and run the
relay:

```sh
voxl relay --proxy 127.0.0.1:1080 --ssh desktop --port 6901
```

Open `http://127.0.0.1:6901/`. The daemon runs on Linux; the relay runs on Linux and
macOS.

## How it works

```
browser page --WebSocket, 127.0.0.1--> voxl relay (the viewer's machine)
   voxl relay --ssh--> voxl attach --unix socket--> voxl daemon   (the control stream)
   voxl relay --one stream, through a proxy--> the server's proxy --unix socket--> voxl daemon
```

- **The relay** (`voxl relay`) runs where you watch. It serves the page on 127.0.0.1 and,
  for each page that connects, runs a session.
- **The control stream** is `ssh <host> voxl attach`: whatever ssh's own configuration
  makes of the host (its keys, its master connection) is the door. It carries everything
  but the picture and the sound: the hello, input, clipboard, cursor images, the
  microphone, and the relay's word of each frame the page took. `voxl attach` only joins
  ssh's stdio to the daemon's control socket, which takes connections from the daemon's
  own user and no one else.
- **The lane** is one HTTP CONNECT stream through the proxy, whose server end reaches the
  daemon's lane socket at `localhost:6901`. It carries video and audio, interleaved, one
  way, from the daemon to the relay. Each session's daemon makes a 256-bit capability and
  sends it first on the control stream; the lane presents it as its first bytes, and the
  daemon reads nothing else a lane sends. The capability dies with the control stream, and
  the lane attached with it is dropped. voxl itself encrypts nothing: the tunnel encrypts
  the wire, and every other hop is on one machine.
- **Delivery is told, never inferred.** The relay gives the page one frame at a time, and
  the next only once the page says it took the one before: it is done with that message,
  an update decoded and its picture handed to the video track, an Opus packet handed to
  the audio decoder. So the page holds at
  most one undecoded update, and nothing queues in the browser, whose socket would
  otherwise hold about a megabyte where no one sees it. The relay tells the daemon each
  frame the page took, update or Opus packet, on the control stream, and that is all the
  daemon knows of delivery: its socket accepts far more than has arrived. A screen is
  sent to a viewer only while no frame sent it is late: while the oldest frame it has not
  taken was sent no longer ago than its fastest frame took to be taken, plus the response
  time (a tenth of a second). That is the whole rule, and nothing configures it: voxl is
  told no round trip and no rate, and knows only how long each frame took to be taken. The fastest is
  taken afresh from each frame that goes when nothing is on the way, so a path that grows
  longer is followed. On a path that carries the stream, no frame is held back. On one
  that stalls, or carries less than the stream, what was sent stops being taken in time,
  nothing more is sent, and the newest screen goes at the took that clears it: frames are
  dropped, never queued. A screen is captured while any viewer's link lets one go. A slow
  link or a slow page lowers its own viewer's frame rate, and the newest screen goes next;
  it holds no other viewer, nor a recording, back: frames go on without it, and it starts
  again on a keyframe once its link lets one go. Every frame is coded whole, at one
  quality.
- **The stream.** A viewer starts on a keyframe, and every frame after it refers to the
  frames before it, which the lane carried in order. Keyframes are sent only when a viewer
  starts, which a viewer that frames went on without, or a resize, also is. A lane that
  reopens says which frame its page last took, and goes on with a delta when that is
  still the newest. The desktop's size is the keyframe's: the page lays itself out from the
  pictures it decodes.

## Benchmarks

https://github.com/user-attachments/assets/acdf3f31-64fc-4acf-b5c5-ff173d7100a8

In every test below voxl averages 60 FPS with a median latency of 12–99 ms; noVNC
averages under 8 FPS.

A 16 vCPU AMD EPYC 9334 VM (no GPU), 2560x1600 Xvfb desktop, same workloads, each
stream decoded by a native client that reads a pixel marker drawn into the content.
Cells are FPS (worst second), then latency p50/p99 from the content being drawn to the
frame being decoded. voxl's column is its best run of each test. To reproduce, see
[`bench/`](bench/README.md).

| Test                           | voxl                       | [selkies](https://github.com/selkies-project/selkies) | [KasmVNC](https://github.com/kasmtech/KasmVNC) | [Neko](https://github.com/m1k1o/neko) | [Sunshine](https://github.com/LizardByte/Sunshine) | [Sunshine, tuned](https://github.com/LizardByte/Sunshine) | [noVNC](https://github.com/novnc/noVNC) | [Daytona](https://www.daytona.io) |
| ------------------------------ | -------------------------- | ----------------------------------------------------- | ---------------------------------------------- | ------------------------------------- | -------------------------------------------------- | --------------------------------------------------------- | --------------------------------------- | --------------------------------- |
| Chromium scroll, LAN           | **60.1 (59.7), 55/60 ms**  | 56.8 (54.0), 85/106 ms                                | 51.7 (39.5), 99/135 ms                         | 25.0 (23.7), 156/217 ms               | 28.3 (23.5), 88/115 ms                             | 48.5 (44.0), 94/117 ms                                    | 6.7 (6.3), 198/301 ms                   | 5.2 (2.5), 306/713 ms             |
| Scroll, 10 Mbps / 40 ms RTT    | **60.0 (59.4), 82/94 ms**  | 55.6 (47.7), 152/261 ms                               | 8.3 (7.4), 229/249 ms                          | 24.6 (14.9), 221/737 ms               | 27.9 (25.3), 160/179 ms                            | 51.3 (47.5), 147/162 ms                                   | 2.6 (2.4), 426/678 ms                   | 1.9 (1.6), 617/798 ms             |
| Scroll, 5 Mbps / 60 ms RTT     | **60.1 (59.7), 99/109 ms** | 27.9 (19.6), 2.7/3.7 s                                | 4.9 (3.6), 306/415 ms                          | 21.7 (3.8), 1.2/3.6 s                 | 29.6 (21.9), 178/207 ms                            | 44.5 (35.2), 164/191 ms                                   | 1.6 (1.4), 637/937 ms                   | 1.1 (0.9), 1.1/1.2 s              |
| 1080p animation, LAN           | **60.1 (59.9), 12/16 ms**  | 58.7 (55.9), 31/48 ms                                 | 56.7 (51.6), 51/82 ms                          | 24.8 (23.6), 122/202 ms               | 27.1 (22.7), 69/91 ms                              | 45.6 (40.3), 42/57 ms                                     | 7.7 (7.2), 149/210 ms                   | 10.5 (8.8), 138/209 ms            |
| Animation, 10 Mbps / 40 ms RTT | **60.1 (59.5), 46/71 ms**  | 39.3 (31.8), 2.3/3.1 s                                | 52.9 (49.2), 76/115 ms                         | 25.1 (9.1), 295/962 ms                | 29.7 (26.0), 108/125 ms                            | 51.1 (44.6), 86/107 ms                                    | 5.8 (5.2), 160/226 ms                   | 7.4 (7.0), 154/213 ms             |
| Animation, 5 Mbps / 60 ms RTT  | **60.0 (58.8), 66/92 ms**  | 18.4 (15.3), 2.2/4.3 s                                | 34.1 (26.4), 104/156 ms                        | 15.2 (8.6), 5.0/9.4 s                 | 34.7 (25.4), 123/143 ms                            | 45.5 (40.9), 114/131 ms                                   | 5.1 (4.7), 174/240 ms                   | 5.8 (4.4), 189/252 ms             |
| Full-screen animation, LAN     | **59.8 (54.0), 18/25 ms**  | 54.8 (49.8), 54/79 ms                                 | 34.2 (32.5), 83/102 ms                         | 22.7 (18.0), 2.9/3.3 s                | 24.9 (21.7), 73/98 ms                              | 47.4 (43.4), 46/65 ms                                     | 5.9 (5.2), 184/279 ms                   | 9.1 (7.2), 154/247 ms             |

| Server CPU, X server + streamer (cores)                   | idle | 1080p animation  | scroll           | full screen      |
| --------------------------------------------------------- | ---- | ---------------- | ---------------- | ---------------- |
| voxl                                                      | 0.00 | 1.39             | 1.33             | 1.68             |
| [selkies](https://github.com/selkies-project/selkies)     | 1.29 | not measured     | 1.54             | 1.80             |
| [KasmVNC](https://github.com/kasmtech/KasmVNC)            | 0.00 | 1.97             | 2.07             | 1.82 (at 34 FPS) |
| [Neko](https://github.com/m1k1o/neko)                     | 1.63 | 2.50 (at 25 FPS) | 2.20 (at 25 FPS) | 2.46 (at 23 FPS) |
| [Sunshine](https://github.com/LizardByte/Sunshine)        | 2.10 | 2.34 (at 27 FPS) | 2.24 (at 28 FPS) | 2.35 (at 25 FPS) |
| [Sunshine](https://github.com/LizardByte/Sunshine), tuned | 2.84 | 3.07 (at 46 FPS) | 3.14 (at 49 FPS) | 3.22 (at 47 FPS) |
| [noVNC](https://github.com/novnc/noVNC)                   | 0.01 | 0.55 (at 8 FPS)  | 0.58 (at 7 FPS)  | 0.64 (at 6 FPS)  |
| [Daytona](https://www.daytona.io) (1 CPU limit)           | 0.02 | 0.82 (at 10 FPS) | 0.53 (at 5 FPS)  | 0.81 (at 9 FPS)  |

- **selkies:** [selkies](https://github.com/selkies-project/selkies) with picom running.
- **KasmVNC:** 1.4.0 with a 60 FPS cap, JPEG/WebP quality 8–9 and video mode, no
  compositor.
- **Neko:** [m1k1o/neko](https://github.com/m1k1o/neko) 3.2 with its defaults (VP8, 25
  FPS). It doesn't adapt its bitrate (its estimator is off by default), so on slow links
  frames queue up.
- **Sunshine:** [Sunshine](https://github.com/LizardByte/Sunshine) 2025.628 streaming to
  Moonlight ([moonlight-embedded](https://github.com/moonlight-stream/moonlight-embedded)
  2.7, patched to hand frames to the benchmark client). Sunshine is built around GPU
  capture and encoding; without a GPU it falls back to copying the X11 screen and a software H.264 encoder,
  so these numbers show it on a GPU-less VM like the other tests, not on the gaming PC
  it's made for. **Sunshine** runs its defaults (`superfast` on 2 threads) at Moonlight's
  default 40 Mbps; **Sunshine, tuned** uses `ultrafast` on 4 threads at 30 Mbps (8 or 16
  threads did no better). Neither reaches 60 FPS on this VM, and it keeps
  working while the screen is still (its idle CPU). Moonlight doesn't adapt its bitrate,
  so on slow links it's set to 80% of the link. Its CPU was measured in a later session,
  where voxl used 1.74, 1.65 and 1.99 cores on the same workloads.
- **noVNC:** x11vnc and noVNC as [E2B Desktop](https://github.com/e2b-dev/desktop)
  and Daytona ship them (`-forever -wait 50 -shared`, Tight encoding). x11vnc polls the
  screen, which caps it at 6–8 FPS.
- **Daytona:** a default sandbox (1 CPU, x11vnc and noVNC at 2560x1600) streamed
  through Daytona's signed preview proxy, about 12 ms away, which its latency includes.
  The workloads run inside the sandbox, sharing its CPU, and slow links are added on top
  of that internet path.
- **Links:** a bottleneck with a deep queue: a TCP proxy for the WebSocket servers, and
  `tc netem` for Neko's WebRTC media and Sunshine's video (UDP). None of them drop
  packets, where UDP with error correction would have the edge.
- These runs predate the lane through a proxy and the AV1 encoder: voxl's video then
  crossed one WebSocket, as the other WebSocket servers' did, coded by the encoder voxl
  had before. They have not been run again.

## Usage

Build (needs Rust, pkg-config, clang, libaom, libyuv, libopus, libpulse and esbuild;
`nix-shell` provides them all):

```sh
nix-shell
cargo build --release
```

Or install it from this repository with the same libraries on your system (the crate is
`voxl-server`, the binary is `voxl`; crates.io's `voxl-server` is the original, not this fork):

```sh
cargo install --git https://github.com/bjornpagen/voxl
```

One binary does it all: `voxl` runs the daemon and `voxl relay` the relay; `voxl attach`
and `voxl files serve` are what the relay runs over ssh, `voxl open` is what the desktop
opens links and files with, and `voxl screenshot`, `voxl record` and `voxl stats` are for
agents and scripts.

### The daemon

Run it against an X display:

```sh
DISPLAY=:1 ./target/release/voxl
```

It listens on two unix sockets and no network port, all in its runtime folder
(`--runtime`), with the microphone's FIFO and its scratch keymap: `control`,
`lane-stream`, `mic` and `keymap`. The folder must be the daemon user's,
with no write bit for others, or the daemon does not start; make it at boot (a tmpfiles.d
rule) with the group the proxy's user is in. The server's proxy maps `localhost:6901` to
the lane socket: TCP to `lane-stream`. PulseAudio's
`module-pipe-source` reads the microphone from `mic`. Start Xvfb with `-shmem` for zero-copy
capture, and use the patched Xvfb
(`nix-build -E 'with import <nixpkgs> {}; callPackage ./xvfb.nix {}'`) for smooth
scrolling. A held key repeats as the viewer's keyboard repeats it, so while voxl runs no
keyboard on its X server autorepeats, and if voxl crashes that stays so until the X server
restarts. A flag the daemon does not read stops it at startup. `voxl --help` lists every
flag with its default, and `voxl --version` prints the version.

| Flag              | Default     |                                                     |
| ----------------- | ----------- | --------------------------------------------------- |
| `--runtime`       | `/run/voxl` | the folder of the sockets and the microphone FIFO   |
| `--resize-scale`  | `1.5`       | desktop pixels per CSS pixel of the viewer's window |
| `--audio-enabled` | `true`      | desktop audio                                       |

It needs `DISPLAY` (the X display it streams) and `HOME` (the folder the Files panel
reaches, opening and uploading into `Downloads`), and starts nothing without them. The clipboard, the Files panel, the microphone and dynamic resolution (the
desktop follows the viewer's window) are always on.

### The relay

```sh
voxl relay --proxy HOST:PORT --ssh DESTINATION --port PORT [--runtime DIR] [--place localhost:PORT]
voxl relay --lane-socket PATH --ssh DESTINATION --port PORT [--runtime DIR]
```

| Flag            |                                                                                                                                      |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| `--proxy`       | the HTTP proxy the lane goes through (`host:port`; an IPv6 address in brackets)                                                      |
| `--ssh`         | where `voxl attach` and `voxl files serve` run: anything `ssh` takes as its destination                                              |
| `--port`        | the page's port on `127.0.0.1`                                                                                                       |
| `--runtime`     | the runtime folder of the daemon `voxl attach` reaches, on the server; else the daemon's default                                     |
| `--place`       | where the lane goes, as the server's proxy is asked for it; else the protocol's `localhost:6901`                                     |
| `--lane-socket` | a unix socket of this machine that is the lane: a tunnel's local end, whose other end is the daemon's lane socket (an absolute path) |

`--ssh` and `--port` are required, and so is the lane's way, which is one of two:
`--proxy`, or `--lane-socket` for a tunnel that is no HTTP proxy (it carries each
connection to its socket, as it is, to the daemon's `lane-stream`; `--place` is a proxy's,
and is refused with it). `--runtime` and `--place` are for a server
that runs more than one daemon, each in a folder of its own with its lane at a port of its
own on the server's loopback (`localhost:PORT`). The relay listens on `127.0.0.1` only, and
answers only requests for an IP address or `localhost`, from its own page. That keeps out
other web pages, which browsers let connect to any address, including pages whose domain
is pointed at 127.0.0.1 (DNS rebinding). Programs that aren't browsers send no `Origin`
and get through.

A session's WebSocket, its ssh and its lane start together and end together; the page
shows why a session ended, and clicking it starts a new one. Nothing reconnects by
itself, but a lane the transport closes is opened again, and its viewer goes on from the
frame its page holds: a keyframe only if frames went on without it.

### `voxl attach` and `voxl files serve`

The relay runs these over ssh; you don't run them yourself. `voxl attach [--runtime
DIR]` joins its stdin and stdout to the daemon's control socket for one session.

`voxl files serve --allow DIR [--allow DIR]...` is the files service, and serves one
request, so a transfer never queues behind the stream or in front of it. The relay runs
it with the folder the daemon's hello names; a native viewer's mount runs it behind its
`<name>.voxl-files` socket. The request is one line of JSON on stdin, under a `root`
that is an absolute path on the desktop, every other path relative to it:

```
{"op":"list","root":R,"path":P}
{"op":"get","root":R,"path":P}
{"op":"put","root":R,"folder":F,"name":N,"bytes":L}   then L bytes
```

The answer is one line of JSON on stdout: a list's `{"path","entries":[{"name","dir",
"size","mtime"}]}`; a get's `{"name","type","size"}` and then the file's bytes (a folder
comes as a zip made as it is sent, with no `size`); a put's `{"path","size"}`, its own
name if the one asked was taken. A request is served only if its root, its symlinks
resolved, is inside a folder `--allow` names, and nothing it names may leave its root, by
`..` or by a symlink. A refusal is `{"error","status"}` with exit status 1, its status
the HTTP one a page would see (400, 403, 404, ...); a command line it cannot read exits 2.

### `voxl open`

`voxl open [--runtime DIR] LINK-OR-FILE` hands a target to every viewer attached, over the
daemon's control socket: set it as the desktop's browser (`BROWSER`, or an xdg handler)
and what the desktop opens opens where you are. The target is classified once, here: an
`http` or `https` link with a host is a link; a path (relative to the working folder) or a
`file:` URL of no host or `localhost` is a file, sent as its real path, symlinks resolved,
with its media type by its extension; anything else is refused. Exit status 0: at least
one viewer was told; 1: no viewer is attached, or the daemon cannot be reached; 2: the
target is refused (another scheme, no such file, a folder), or no target was given.

Each attached session is sent `{"t":"open","link":"https://..."}` or
`{"t":"open","file":"/real/path","type":"text/html"}` on its control stream. The page
opens neither. The iOS app shows neither itself: it opens a link in the system's handler
of it, and fetches a file whole from the files service (a get rooted at the file's own
folder), saves it in its Documents, which the Files app shows, and opens it in the Files
app; a recording is sent nothing.

### For agents and scripts

Screenshots, recordings and the daemon's numbers come over ssh too, through the daemon's
control socket, each command one run:

```sh
# the screen as a PNG
ssh desktop voxl screenshot > shot.png
# an MP4 of the next 10 s
ssh desktop voxl record --seconds 10 > clip.mp4
# or until its stdin ends (Ctrl-D in a terminal, or the end of a script's input)
ssh desktop voxl record > clip.mp4
# what the daemon is doing, as JSON
ssh desktop voxl stats
```

`voxl stats` says what the pipeline did since the daemon started, and each viewer: the
counts (`captured`, `encoded`, `bytes`, `keyframes`), and each step's times as a
distribution (`gate_wait`, `capture_wait`, `grab`, `convert`, `encode`, `send`), each a
`count`, `sum_us`, the median `p50_us`, the `p99_us` 99 in 100 are within, and
`buckets_us`, every bucket that holds any as its least time and its count. `update_bytes`
is the same of each update's size in bytes (`sum_bytes`, `p50_bytes` and the rest), a
keyframe's (`key`) apart from the rest's (`delta`). `took` is each lane message's time from
going onto its lane to the page's word that it took it, and `took_video` and `took_audio`
the updates' and the Opus packets'. `took_update` takes the updates' apart again, so a large
frame's time is read beside a small one's: `key` is the keyframes', and `delta` a list of the
rest's by size, smallest first, one entry for each octave that had any, `from_bytes` (a power
of two) through just under twice that.

A recording is the AV1 voxl already encodes, saved without encoding it again,
so it costs almost no CPU. With `--audio-enabled`, it carries the desktop's sound as an
Opus track beside the video, with the silences kept as gaps. It doesn't include the cursor (viewers draw it), and a restart
of the stream (a resize) or five minutes ends it. Each command
takes `--runtime DIR`, as `voxl attach` does, for a daemon whose runtime folder is not
`/run/voxl`.

## The Swift package

`apple/` is a Swift package, `Voxl`: a native viewer for iOS, less its network. It has
four libraries, and beside them two apps: one to try the screen with nothing behind it,
and Voxl, which is the desktop on an iPad.

`Voxl` is the protocol side, for iOS and macOS, and nothing of any platform is in it: the
control stream's, the lane's and the page's messages as types, the relay's session and the
page's as one state machine with no I/O in it, the page's keyboard, pointer and resize, a
driver that runs a session over two byte streams its host hands in, and what a screen
decides apart from any window (where the picture is drawn, whether anybody sees it, how
the cursor is drawn, what an on-screen keyboard's text, a hardware keyboard, a mouse and
fingers say). `swift test` in
`apple/` holds it to this repository's own Rust and TypeScript: vectors the crate's tests
write, a fixture the page's modules write, the relay's tests of its session, and, for the
screen's decisions, what each must keep over generated cases.

`VoxlVideoToolbox` is the session's video decoder on VideoToolbox's AV1 decoder.

`VoxlView` is the screen, for iOS: one view that runs a session over a transport of the
host's and shows it. A SwiftUI host writes one line, and a UIKit host makes a
`VoxlViewController` the same way:

```swift
VoxlScreen(transport: transport) { end in /* the session ended, and why */ }
```

`VoxlSockets` is a transport for that screen, for where the connection to the host is
held by another program on the same device, which serves each desktop it mounts as Unix
sockets in one folder, one for each service (`Service`): `<name>.voxl` takes a session's
control stream, one connection a session; `<name>.voxl-lane` takes a lane with each
connection; and `<name>.voxl-files`, if the mount serves it, takes one request of the
files service with each connection, which is how it reaches the desktop's files
(`Mount.files`: the app asks them only through `DesktopFiles`, in `Voxl`, which says
nothing of how they are reached, so another way of carrying them is another
implementation of it and nothing else). It has the transport over the first
two (`SocketTransport`), the stream over one connection (`UnixStream`), and what a folder
serves, read from its listing (`Mounts`: a mount is a name that has a session's sockets,
and serves whatever else its sockets are there for). A connection to a Unix socket is made at once or refused
at once, so nothing in it waits to connect, and a stream keeps nothing beside the
connection: what arrived, what waits and whether it is closed are the system's. `swift
test` holds it against sockets the tests listen at, on a Mac.

The session runs from when the screen is made until it ends; closing the screen, or
letting it go, closes the session. The host's Info.plist needs
`UIApplicationSupportsIndirectInputEvents` set to `YES`, or a mouse's clicks arrive as a
finger's. What the screen does is what the page does, as far as iOS has it:

- Each decoded picture is drawn as it comes, in place of the one before, with no clock
  between: the decoder's own buffer goes to an `AVSampleBufferDisplayLayer`, marked to be
  displayed immediately. It is fitted to the view as the page fits its surface.
- The desktop is asked to be the view's size, at the hello's scale, when the view is laid
  out and when its size changes; the picture is wanted only while the view is in a window
  of a scene in the foreground.
- Any keyboard that types text types into it: the system's on-screen keyboard, one the
  person installed (a dictation keyboard), an input method. Its text is typed as the page
  types a soft keyboard's, a tap for each code point and a newline as Return, a deletion as
  BackSpace, and nothing is corrected, capitalised or replaced on the way. One button in
  the system's glass, floating over the picture's corner, brings that keyboard and sends it
  away; nothing else does, and a hardware keyboard never brings it. While it is up the
  picture is fitted into what the keyboard leaves, so none of the desktop is under the
  keys, and the desktop keeps its size.
- A hardware keyboard's keys go through the page's own keyboard logic, Command as the
  shortcut key; everything held is let go when the view loses the keyboard. A held key
  repeats when iPadOS says so, at the delay and the rate of the person's Settings
  (Accessibility, Keyboards, Key Repeat), and the screen keeps no time of its own: it has a
  key command for each key held, which the system performs again for each repeat. That
  command also takes the key before the system types it, so a hardware key reaches the
  desktop once, from its press, and never as text. The keys the system repeats are those
  that type something with no modifier or that it names (letters, digits, punctuation,
  Return, Tab, the deletes, Escape, the arrows, Home to Page Down, F1 to F16, the keypad),
  with any modifiers held; it repeats no modifier, and not Caps Lock, Print Screen, Scroll
  Lock, Pause, Insert or F17 to F24, which it knows by nothing. A key stops repeating when
  any other key goes down or comes up.
- A mouse or trackpad moves the pointer, presses the desktop's buttons and scrolls; the
  desktop's cursor is drawn where the pointer is, and the system's pointer hidden.
- A finger taps to click and slides to drag with the left button, and held still (the
  system's long press) clicks the right button where it is, as two fingers tapping do; two
  fingers scroll. Which gesture does what is one table (`FingerGesture`), and what is a
  tap, a hold or a slide is the system's to say, by its own times and distances.
- The two clipboards are one value: the desktop's, text or image, becomes the device's,
  and the device's, once it changed, becomes the desktop's as the app becomes active or
  while it is (what a password manager marks as concealed is not sent). A paste is the
  desktop's own, from its menu, Control-V or Command-V alike: it pastes what the device
  copied. Reading what another app copied has iPadOS ask the person first, once for each
  copy, unless the app's "Paste from Other Apps" is set to Allow in Settings.

What it leaves out: the sound (the package has no Opus decoder, so the screen asks for
none), the microphone and file transfer; any word to a keyboard of what the desktop holds
where it types (the screen's document is empty, as the page's is, and a keyboard knows
only what the system remembers it inserted), and any moving of the insertion point by a
keyboard; text being composed, which is typed only once
it is settled; and the page's other gestures (the trackpad mode, the pinch that zooms the
view).

**What has run on a device, and what has not.** On 2026-12-07 the smoke app's decode mode
ran on an iPad Pro 13-inch (M5): the VideoToolbox decoder decoded all six recorded streams
(64 x 64 to 3840 x 2160, a keyframe and a delta each), and the screen drew the twelve
pictures. Nothing else has run on a device: no live session, no real transport, no input
(fingers, an on-screen keyboard, a hardware keyboard, a mouse, a trackpad, a pencil), no
desktop whose size changes on the way; and two fingers panning has run nowhere. The Mac it
was written on has no AV1 decoder, and neither has the simulator on it; there the screen
has run on a stand-in for the decoder, with the fingers, the mouse and the keys a UI test
makes. In the simulator the system's on-screen keyboard and a keyboard extension made for
the trial have typed into it, and hardware keys held by key events made inside the app
have repeated, at the delay and rate of the simulator's Key Repeat setting, and at others
once that was changed; no key a person held has repeated, the
on-screen delete key held has not been seen to repeat (a UI test's press does not make it
repeat in any view), and no dictation, input method or keyboard a person uses has typed.

### The smoke app

`apple/Smoke` is an iOS app with no network in it, for the first run on a device. It shows
the package's screen and does two things, saying in words what each came to:

- **Decode the recording** plays the package's recorded AV1 streams
  (`apple/Fixtures/av1.jsonl`: six, from 64 x 64 to 3840 x 2160, a keyframe and a delta
  each) through the device's own decoder onto the screen, each as a session of its own, and
  says for each whether both pictures were decoded and shown or the exact fault.
- **Stand-in desktop** runs a session whose pictures are drawn, not decoded: its far end
  keeps what a desktop would (its size, the pointer, what is held down, what was typed and
  how often a held key repeated) and each picture shows that state. It needs no AV1
  decoder, so the screen, the window's size and every input can be tried in the simulator,
  and on an iPad with the keyboard its owner uses.

Its Xcode project is written by [xcodegen](https://github.com/yonaskolb/XcodeGen) and is
not in the repository; neither is any signing. To run it on an iPad:

1. `cd apple/Smoke && xcodegen && open Smoke.xcodeproj`
2. In Xcode, select the Smoke target, and under Signing & Capabilities choose your team
   and give the app a bundle identifier of your own. (Or say both in
   `apple/Smoke/Local.xcconfig` before the first step, as `Smoke.xcconfig` describes; the
   repository holds neither file.)
3. Choose the iPad as the run destination and run. Tap **Decode the recording**.

The simulator needs no signing. Either mode can be begun at launch by its name as an
argument: `xcrun simctl launch booted com.example.voxl-smoke stand-in` (or `decoder`).

### The app

`apple/App` is Voxl, an app for the iPad whose whole job is: tap the icon, see the
desktop. It holds no key, no host and no network. Another app of the same developer team
keeps the connection to the host and mounts each desktop as sockets in an app group's
folder (`VoxlSockets`). Voxl is signed for that app group, so the system lets it
open the folder: that is all it is given, and all the login there is.

- With one desktop mounted it opens straight into it; with several it lists them to pick
  from; with none it says so.
- Reconnecting is the session's own way, one path whatever ended it (`Connection` in
  `VoxlSockets`, one state for the connection's whole life). A session that had shown a
  picture and dropped, in front or while the app was away, is connected again at once, to
  the same desktop: its last picture, held in memory only, stays on the screen dimmed
  with the system's spinner until the new session's comes. The app becoming active, the
  network's path changing and the mounts' folder changing are each a try where one may
  now succeed; nothing is tried on a clock.
- A notice is shown only where trying again cannot succeed by itself: no desktop mounted,
  a mount that does not answer, a session that ended before it showed a picture, a
  folder that cannot be read, or a session that ended for a cause another would meet
  again. Each says what happened and its cause, with one thing to do: open the mounting
  app where the mount is what is wanting and the build names it, else try again. Those
  the next signal may mend go away by themselves when it does.
- The picture is the whole display, black where it does not reach, with the status bar
  and the system's overlays hidden. There is nothing to close: the app is the desktop.
  Whatever else it draws is the system's glass: the screen's own controls, for the
  keyboard and the key bar, and where the mount serves files, one that browses them.
- What the desktop opens (`voxl open`) opens in another app on the device, never in this
  one: a link in its handler, and a file in the Files app, fetched whole from the files
  service and saved under its own name in the app's Documents (On My iPad, Voxl),
  replacing what was saved there by that name. Only the file comes, not what sits beside
  it on the desktop. While it is fetched its name is said in a line at the top; if it
  cannot be handed on (no files socket, the service refused it, the connection failed),
  why is said there for a moment.
- The desktop's files are browsed from the folder the hello names; a file, or a folder
  zipped, is downloaded and handed to the share sheet (Save to Files is there), and files
  picked on the device are uploaded into the folder in front.

Its Xcode project is written by xcodegen and is not in the repository, and neither is
whose app it is or where its desktops are: `apple/App/Local.xcconfig`, which the
repository does not hold, says them (`App.xcconfig` describes it).

```
DEVELOPMENT_TEAM = <your team's ten characters>
PRODUCT_BUNDLE_IDENTIFIER = <an identifier of your own>
VOXL_APP_GROUP = <the app group whose folder the desktops are mounted in>
VOXL_MOUNTER_URL = <a URL that opens whatever mounts them; leave it out for no button>
```

With `VOXL_MOUNTER_URL` set, where no desktop answers the app offers a button that opens
that URL, beside the one that tries again. To run it on an iPad the first time:

1. Write `apple/App/Local.xcconfig` as above, then `cd apple/App && xcodegen && open
   Voxl.xcodeproj`.
2. In Xcode's Settings, under Accounts, have the team's account signed in. Select the
   VoxlApp target; under Signing & Capabilities, with signing managed automatically,
   Xcode registers the app's identifier with the App Groups capability and the group, and
   makes a profile for it. A profile that is the team's for any app will not do: it has
   no app groups.
3. Choose the iPad as the run destination and run.

Without a `Local.xcconfig` the app builds for the simulator, which needs no signing, and
says that it names no app group.

**What has run.** An earlier build ran on an iPad against a real mount, and showed the
desktop. The connection as it is now has run in its tests alone (`swift test`: its steps
against a folder of the tests' making, the world changed between them): not in the
simulator, not on a device, not over a network that changes.

## FAQ

**Why one stream, and no code of its own against loss?** voxl tried datagrams with
forward error correction, and on a real path most loss turned out to be its own
congestion: repair added load, which added loss. A stream through a QUIC or TCP transport
leaves loss and pacing to the transport, which is built for them, and voxl keeps lag down
at the source instead: it sends a page a screen only while the page has taken what was
sent it before, as fast as its link has been delivering, so a slow link lowers that
page's frame rate rather than queueing old screens. The page still talks to one WebSocket, on 127.0.0.1,
takes one update at a time and decodes it the moment it arrives with WebCodecs.

**How is it different from Moonlight and Sunshine?** They're for playing games on your
own GPU machine through the Moonlight app, and for that they're the better fit. voxl was
built for things like software factories that use headless VMs and sandboxes (CI,
computer-use agents), usually on Xvfb with no GPU, reached over ssh. It streams them to
a plain browser tab, through a proxy.

**How is it different from RustDesk?** RustDesk is an open-source alternative to
TeamViewer and AnyDesk, for reaching your own computers or helping someone with theirs:
you install its app on both ends, desktop or phone, and the two find each other through
an ID server, then connect directly or through a relay. For that it's the better fit,
and it also shares Wayland desktops (experimentally) and Android phones, which voxl
doesn't. voxl is for desktops on servers and VMs reached over ssh: there is no ID server,
and the viewer's side is one binary that serves its own page.

**Is it safe to expose?** The daemon listens on no network port: its sockets are unix
sockets, the control socket takes only the daemon's own user, and a lane counts only
with the session's capability, which only that session's ssh channel ever carried. ssh is
the door, so whoever can ssh in as that user gets the desktop. See
[SECURITY.md](SECURITY.md).

**Which browsers and devices work?** A current Chrome or Edge on a desktop, with a mouse
or trackpad. The page needs WebCodecs video and audio, MediaStreamTrackGenerator,
ClipboardItem and the Keyboard Lock API, and a browser without one of them is told which
it lacks, rather than run without it. Firefox, Safari and phones are not supported.

**Touchscreens?** A touchscreen works: tap to click, drag, long press to right click, two
fingers to scroll, pinch to zoom the view (the desktop is unchanged), and an on-screen
keyboard that only the toolbar's keyboard button raises. The toolbar's trackpad button
switches the touchscreen to a laptop trackpad: slide to move the pointer, tap to click
where it is, hold still to grab and slide to drag, two fingers lifted together to right
click.

**Wayland?** Not yet; on Linux voxl streams X11 displays, Xvfb included. The virtual
desktops voxl is built for run on Xvfb (E2B's and Daytona's do too), and X11 lets voxl
capture them without a permission prompt, with damage events that keep a still screen at
no CPU.

**Does it use the GPU?** Not to encode: voxl encodes AV1 on the CPU with libaom, in its
realtime mode with the tools made for screens (palette coding), at one quantiser. The
browser decodes it in hardware where the machine has an AV1 decoder (Apple M3 and later)
and in software elsewhere, about a core while the whole screen moves. (The CPU table above
predates the AV1 encoder.)

**What's the license?** voxl's code is MIT. It links libaom, libyuv and Opus, each under a
BSD license.
