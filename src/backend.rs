//! Platform-neutral desktop backend seams shared across X11, Wayland, and macOS Quartz.
//!
//! Every desktop backend exposes the same four orthogonal capabilities:
//! 1. [`CaptureFactory`] / [`Capture`] — pull-based (pollable fd) or push-based (callback waking
//!    `Desk`) screen capture converting dirty bands into full-range BT.601 `I420`.
//! 2. [`Resize`] — scale-aware dynamic display mode switching (`DisplayWish`).
//! 3. [`crate::event::Inject`] — low-latency pointer, Apple Pencil / tablet, keyboard, and text
//!    injection (never stalled by 16 MiB clipboard transfers).
//! 4. [`DesktopSink`] / [`ClipboardSink`] — asynchronous two-way MIME clipboard and cursor updates.

pub use crate::convert::ConvertError;
use crate::convert::I420;
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ButtonState, ContinuousScroll, Cursor, DisplayWish, MimeType, Point, Representation,
    Scroll, ScrollStop, Selection, TabletButton, TabletButtonChange, TabletFrame, TabletGesture,
    TabletPose, TabletUpdate, MAX_SELECTION_BYTES, MAX_SURFACE_ORIGIN_BYTES,
};
#[cfg(target_os = "macos")]
pub use crate::quartz::{QuartzError, ScreenCaptureError};
use crate::seat::Waitable;
#[cfg(target_os = "linux")]
pub use crate::uinput::UinputError;
use crate::video::{ActiveMap, Band, Pending};
#[cfg(target_os = "linux")]
pub use crate::wayland::WaylandBackendError;
#[cfg(target_os = "linux")]
pub use crate::x11::X11Error;
use std::collections::{HashSet, VecDeque};
use std::num::NonZeroU64;
use std::time::Duration;

/// Failure to initialize or operate a desktop backend.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// A backend implementing only the original string-returning interface.
    #[error("{0}")]
    Legacy(String),
    #[error("no {name} thread: {source}")]
    Spawn {
        name: &'static str,
        source: std::io::Error,
    },
    #[error("{0}")]
    Convert(#[from] ConvertError),
    #[cfg(target_os = "macos")]
    #[error("{0}")]
    Quartz(#[from] QuartzError),
    #[cfg(target_os = "linux")]
    #[error("{0}")]
    Uinput(#[from] UinputError),
    #[cfg(target_os = "linux")]
    #[error("{0}")]
    Wayland(#[from] WaylandBackendError),
    #[cfg(target_os = "linux")]
    #[error("{0}")]
    X11(#[from] X11Error),
}

/// Narrow sink for desktop-to-seat events (cursor image and desktop clipboard changes),
/// mirroring [`crate::audio::AudioSink`].
pub trait DesktopSink: Send + Sync + 'static {
    fn set_cursor(&self, cursor: Cursor);
    /// Publishes a desktop clipboard update to the seated viewer; returns `true` iff delivered.
    fn set_selection(&self, selection: Selection) -> bool;
}

/// Sink for pushing viewer clipboard updates to the desktop backend, decoupled from the
/// latency-sensitive [`crate::event::DesktopInput`] channel for lazy payload serving (`INCR`),
/// while synchronizing display-server ownership before returning so an immediately following
/// paste shortcut (`Up::Key` / `Up::Pointer`) can never observe the previous clipboard.
pub trait ClipboardSink: Send + Sync + 'static {
    fn set_selection(&self, selection: Selection);
}

/// Verified desktop origin window resolved from a local caller's raw window handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedWindow {
    pub native_id: u64,
    pub title: Option<String>,
}

/// Platform-neutral resolver verifying a caller-supplied native window ID against the live
/// desktop display server and returning its canonical native handle + sanitized title.
pub trait WindowResolver: Send + Sync + 'static {
    fn resolve_origin(&self, raw_window_id: u64) -> Option<ResolvedWindow>;
}

/// Default [`WindowResolver`] for backends that do not resolve caller window origins.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopWindowResolver;

impl WindowResolver for NoopWindowResolver {
    fn resolve_origin(&self, _raw_window_id: u64) -> Option<ResolvedWindow> {
        None
    }
}

/// Sanitizes a raw desktop window title into a valid [`crate::protocol::SurfaceOrigin`] string:
/// collapses whitespace (including newlines/tabs) into single ASCII spaces, strips other control
/// characters, trims leading/trailing whitespace, and truncates safely on a UTF-8 char boundary
/// to `<= MAX_SURFACE_ORIGIN_BYTES` (128) bytes. Returns `None` if nothing remains.
pub fn sanitize_origin_title(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(MAX_SURFACE_ORIGIN_BYTES));
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            pending_space = true;
            continue;
        }
        if ch.is_control() {
            continue;
        }
        let sep_len = usize::from(pending_space && !out.is_empty());
        let ch_len = ch.len_utf8();
        if out.len() + sep_len + ch_len > MAX_SURFACE_ORIGIN_BYTES {
            break;
        }
        if sep_len == 1 {
            out.push(' ');
        }
        pending_space = false;
        out.push(ch);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Bounded ring mapping opaque daemon-issued [`NonZeroU64`] surface reply tokens back to
/// verified native desktop window IDs so viewers never receive or forge raw window handles.
#[derive(Clone, Debug)]
pub struct SurfaceTargetRegistry {
    next_token: u64,
    entries: VecDeque<(NonZeroU64, u64)>,
}

impl Default for SurfaceTargetRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SurfaceTargetRegistry {
    pub const CAPACITY: usize = 64;

    pub fn new() -> Self {
        Self {
            next_token: 1,
            entries: VecDeque::with_capacity(Self::CAPACITY),
        }
    }

    pub fn register(&mut self, native_id: u64) -> NonZeroU64 {
        let token = NonZeroU64::new(self.next_token).expect("monotonic non-zero token");
        self.next_token = self.next_token.checked_add(1).unwrap_or(1);
        if self.entries.len() >= Self::CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back((token, native_id));
        token
    }

    pub fn lookup(&self, token: NonZeroU64) -> Option<u64> {
        self.entries
            .iter()
            .rev()
            .find_map(|&(t, native_id)| (t == token).then_some(native_id))
    }
}

/// How the capture loop waits for the next backend event when pacing chooses [`crate::video::pacing::On::Event`].
///
/// Unifies pull-based OS fds, push-based wake sources, and already-buffered userspace
/// events into one closed sum type so blocking in `poll` while events sit buffered in
/// userspace is unrepresentable.
pub enum EventSource<'a> {
    /// Backend already holds buffered userspace events or unsubtracted damage;
    /// skip blocking in `poll` and pump immediately.
    Ready,
    /// Pull-based backend with no buffered userspace events; wait on this OS descriptor
    /// alongside `Desk::waker`.
    Poll(Waitable<'a>),
    /// Push-based backend (e.g. macOS ScreenCaptureKit) that wakes `Desk::waker` directly.
    Push,
}

/// Platform screen-capture source (supports both pull-based X11/Wayland SHM and push-based
/// macOS ScreenCaptureKit / Wayland PipeWire).
///
/// The capture loop uses the typed methods. Their defaults preserve the text
/// from existing implementations. Native capturers override them to keep causes.
pub trait Capture: Send {
    fn size(&self) -> (u32, u32);

    /// Reports whether the backend already has buffered userspace work (`Ready`), exposes a
    /// pollable OS descriptor (`Poll`), or wakes `Desk` via push callbacks (`Push`).
    fn event_source(&self) -> EventSource<'_>;

    /// Drains backend events and updates pending damage / rebuild flags without blocking.
    fn pump(&mut self) -> Result<(), String>;

    fn pump_typed(&mut self) -> Result<(), BackendError> {
        self.pump().map_err(BackendError::Legacy)
    }

    /// Pause or resume backend damage tracking when the seat is empty or unwatched so idle
    /// sessions incur zero wakeups. Default is a no-op for backends with passive observation.
    fn set_active(&mut self, _active: bool) -> Result<(), String> {
        Ok(())
    }

    fn set_active_typed(&mut self, active: bool) -> Result<(), BackendError> {
        self.set_active(active).map_err(BackendError::Legacy)
    }

    fn needs_rebuild(&self) -> bool;
    fn pending(&self) -> Pending;
    fn clear_damage(&mut self);
    fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending;
    fn full(&self) -> Band;

    /// Returns a contiguous `width * height * 4` BGRX snapshot of the current desktop.
    fn snapshot(&mut self) -> Result<Vec<u8>, String>;

    fn snapshot_typed(&mut self) -> Result<Vec<u8>, BackendError> {
        self.snapshot().map_err(BackendError::Legacy)
    }

    /// Acquires pixels and converts all requested `bands` into `dst` (full-range BT.601 `I420`).
    ///
    /// Combining acquisition and conversion keeps locked `XShm` / `wl_buffer` / `CVPixelBuffer`
    /// lifetimes strictly scoped and lets backends fan out all bands in a single worker barrier.
    fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String>;

    fn capture_into_typed(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), BackendError> {
        self.capture_into(dst, bands).map_err(BackendError::Legacy)
    }
}

/// Factory constructing fresh [`Capture`] instances on startup and after resolution rebuilds.
pub trait CaptureFactory: Send + 'static {
    type Capturer: Capture;
    fn build(&mut self, convert_threads: usize) -> Result<Self::Capturer, String>;

    fn build_typed(&mut self, convert_threads: usize) -> Result<Self::Capturer, BackendError> {
        self.build(convert_threads).map_err(BackendError::Legacy)
    }
}

/// Platform dynamic-resolution resize abstraction accepting a scale-aware [`DisplayWish`].
pub trait Resize: Send + 'static {
    fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String>;

    fn resize_typed(&mut self, wish: DisplayWish) -> Result<(u32, u32), BackendError> {
        self.resize(wish).map_err(BackendError::Legacy)
    }
}

// ---------------------------------------------------------------------------
// Shared pure backend helpers deduplicated across X11, Wayland, Quartz, and uinput.

/// Desktop pixels per logical wheel notch for converting continuous 1/256th-px scroll
/// into v120 scroll increments (120 units per notch).
pub const PX_PER_NOTCH: i64 = 180;

const CONTINUOUS_DENOM: i64 = 256 * PX_PER_NOTCH;

/// Non-Shift modifier keys temporarily masked during synthetic keystroke-based `TextCommit`.
pub const NON_SHIFT_MODIFIERS: [KeyUsage; 6] = [
    KeyUsage::ControlLeft,
    KeyUsage::ControlRight,
    KeyUsage::AltLeft,
    KeyUsage::AltRight,
    KeyUsage::MetaLeft,
    KeyUsage::MetaRight,
];

/// All 8 physical modifier keys (Ctrl, Shift, Alt, Meta — left and right).
pub const ALL_MODIFIERS: [KeyUsage; 8] = [
    KeyUsage::ControlLeft,
    KeyUsage::ControlRight,
    KeyUsage::ShiftLeft,
    KeyUsage::ShiftRight,
    KeyUsage::AltLeft,
    KeyUsage::AltRight,
    KeyUsage::MetaLeft,
    KeyUsage::MetaRight,
];

// ---------------------------------------------------------------------------
// Platform-neutral atomic content delivery (`Up::Deliver`) primitives.

/// Settle delay after focusing a targeted desktop window before emitting a paste chord,
/// giving GTK/VTE and GUI toolkits time to complete FocusIn state transitions.
pub const DELIVER_FOCUS_SETTLE: Duration = Duration::from_millis(40);

/// Settle delay after the target window consumes a delivered payload before tapping Return,
/// giving terminal emulators (VTE/GTK) and TUI frameworks (e.g. Claude Code / Ink) time to
/// finish ingesting bracketed paste before Return submits the prompt.
pub const DELIVER_SUBMIT_SETTLE: Duration = Duration::from_millis(180);

/// Initial consumption wait before emitting a fallback paste chord (e.g. `Ctrl+Shift+V` after
/// `Ctrl+V` on an unrecognized Linux terminal, or `Ctrl+V` after `Ctrl+Shift+V` on Wayland).
pub const DELIVER_FALLBACK_WAIT: Duration = Duration::from_millis(150);

/// Remaining consumption wait after emitting the fallback paste chord.
pub const DELIVER_FALLBACK_REMAINING: Duration = Duration::from_millis(350);

/// Total consumption wait when no fallback paste chord applies.
pub const DELIVER_CONSUME_TIMEOUT: Duration = Duration::from_millis(500);

/// Outcome of an armed clipboard delivery handshake with the focused desktop window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryOutcome {
    /// The focused window requested and finished reading our delivered payload.
    Consumed,
    /// Clipboard ownership was superseded before the payload was consumed.
    Superseded,
}

/// Broad paste-shortcut family of the focused desktop window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusKind {
    Terminal,
    Gui,
}

/// Platform-native paste key chord used for atomic [`crate::protocol::Deliver`] handoff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteChord {
    CtrlV,
    CtrlShiftV,
    CmdV,
}

const TERMINAL_WM_CLASSES: &[&str] = &[
    "xfce4-terminal",
    "alacritty",
    "kitty",
    "foot",
    "wezterm",
    "gnome-terminal",
    "gnome-terminal-server",
    "xterm",
    "uxterm",
    "rxvt",
    "urxvt",
    "st",
    "st-256color",
    "konsole",
    "tilix",
    "terminator",
    "ghostty",
    "sakura",
    "lxterminal",
    "mate-terminal",
    "qterminal",
    "rio",
    "contour",
];

/// Parses an ICCCM NUL-separated `WM_CLASS` property (`instance\0class\0`), lowercasing
/// tokens and classifying standard Linux terminal emulators as [`FocusKind::Terminal`],
/// else [`FocusKind::Gui`].
pub fn classify_wm_class(raw: &[u8]) -> FocusKind {
    for part in raw.split(|&b| b == 0) {
        if part.is_empty() {
            continue;
        }
        let Ok(token) = std::str::from_utf8(part) else {
            continue;
        };
        let lower = token.to_ascii_lowercase();
        if TERMINAL_WM_CLASSES.contains(&lower.as_str()) {
            return FocusKind::Terminal;
        }
    }
    FocusKind::Gui
}

/// Selects the primary X11 paste chord for a [`crate::protocol::Deliver`] payload given
/// whether the payload is UTF-8 text (`true`) or PNG (`false`) and the focused window class.
pub const fn x11_paste_chord(is_text: bool, focus: FocusKind) -> PasteChord {
    match (is_text, focus) {
        (true, FocusKind::Terminal) => PasteChord::CtrlShiftV,
        (true, FocusKind::Gui) => PasteChord::CtrlV,
        (false, FocusKind::Terminal | FocusKind::Gui) => PasteChord::CtrlV,
    }
}

/// Returns `true` iff two non-zero X11 resource IDs belong to the same X11 client connection
/// under the server's `resource_id_mask` (e.g. a terminal's top-level window `0x360000f` and
/// its GTK clipboard requestor window `0x36f2327` share client base `0x3600000`).
pub const fn x11_same_client(a: u32, b: u32, resource_id_mask: u32) -> bool {
    let client_mask = !resource_id_mask;
    a != 0 && b != 0 && (a & client_mask) == (b & client_mask)
}

/// Returns `true` iff an X11 `SelectionRequest` from `requestor` represents genuine paste
/// consumption by the delivery target rather than a background clipboard manager scrape
/// (such as XFCE's `xfsettingsd` owning `CLIPBOARD_MANAGER`).
///
/// - Any requestor belonging to `clip_mgr_owner`'s X11 client is always rejected.
/// - When `expected_client` is `Some(win)` (text deliveries to a known focused/target window),
///   only requestors from that exact X11 client count as consumption.
/// - When `expected_client` is `None` (e.g. PNG deliveries read via external helper `xclip`),
///   any non-clipboard-manager requestor counts as consumption.
pub const fn x11_matches_delivery_requestor(
    requestor: u32,
    expected_client: Option<u32>,
    clip_mgr_owner: u32,
    resource_id_mask: u32,
) -> bool {
    if requestor == 0 {
        return false;
    }
    if clip_mgr_owner != 0 && x11_same_client(requestor, clip_mgr_owner, resource_id_mask) {
        return false;
    }
    match expected_client {
        Some(expected) => x11_same_client(requestor, expected, resource_id_mask),
        None => true,
    }
}

/// One planned key transition `(usage, pressed)` emitted for synthetic delivery chords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChordStep {
    pub usage: KeyUsage,
    pub pressed: bool,
}

fn push_tap(usage: KeyUsage, held: &HashSet<KeyUsage>, out: &mut Vec<ChordStep>) {
    if held.contains(&usage) {
        out.push(ChordStep {
            usage,
            pressed: false,
        });
        out.push(ChordStep {
            usage,
            pressed: true,
        });
    } else {
        out.push(ChordStep {
            usage,
            pressed: true,
        });
        out.push(ChordStep {
            usage,
            pressed: false,
        });
    }
}

/// Plans synthetic press/release transitions to emit `chord` cleanly regardless of what keys
/// are currently physically held, temporarily releasing conflicting modifiers and restoring
/// exact physical key state afterward.
pub fn plan_paste_chord(chord: PasteChord, held: &HashSet<KeyUsage>) -> Vec<ChordStep> {
    let conflicting: &[KeyUsage] = match chord {
        PasteChord::CtrlV => &[
            KeyUsage::ShiftLeft,
            KeyUsage::ShiftRight,
            KeyUsage::AltLeft,
            KeyUsage::AltRight,
            KeyUsage::MetaLeft,
            KeyUsage::MetaRight,
        ],
        PasteChord::CtrlShiftV => &[
            KeyUsage::AltLeft,
            KeyUsage::AltRight,
            KeyUsage::MetaLeft,
            KeyUsage::MetaRight,
        ],
        PasteChord::CmdV => &[
            KeyUsage::ControlLeft,
            KeyUsage::ControlRight,
            KeyUsage::ShiftLeft,
            KeyUsage::ShiftRight,
            KeyUsage::AltLeft,
            KeyUsage::AltRight,
        ],
    };

    let mut steps = Vec::with_capacity(12);
    let mut released = Vec::new();
    for &m in conflicting {
        if held.contains(&m) {
            steps.push(ChordStep {
                usage: m,
                pressed: false,
            });
            released.push(m);
        }
    }

    let mut synthetic = Vec::new();
    let need_ctrl = matches!(chord, PasteChord::CtrlV | PasteChord::CtrlShiftV);
    let need_shift = matches!(chord, PasteChord::CtrlShiftV);
    let need_meta = matches!(chord, PasteChord::CmdV);

    if need_ctrl
        && !held.contains(&KeyUsage::ControlLeft)
        && !held.contains(&KeyUsage::ControlRight)
    {
        steps.push(ChordStep {
            usage: KeyUsage::ControlLeft,
            pressed: true,
        });
        synthetic.push(KeyUsage::ControlLeft);
    }
    if need_shift && !held.contains(&KeyUsage::ShiftLeft) && !held.contains(&KeyUsage::ShiftRight) {
        steps.push(ChordStep {
            usage: KeyUsage::ShiftLeft,
            pressed: true,
        });
        synthetic.push(KeyUsage::ShiftLeft);
    }
    if need_meta && !held.contains(&KeyUsage::MetaLeft) && !held.contains(&KeyUsage::MetaRight) {
        steps.push(ChordStep {
            usage: KeyUsage::MetaLeft,
            pressed: true,
        });
        synthetic.push(KeyUsage::MetaLeft);
    }

    push_tap(KeyUsage::KeyV, held, &mut steps);

    for &m in synthetic.iter().rev() {
        steps.push(ChordStep {
            usage: m,
            pressed: false,
        });
    }
    for &m in released.iter().rev() {
        steps.push(ChordStep {
            usage: m,
            pressed: true,
        });
    }

    steps
}

/// Plans synthetic press/release transitions to tap unmodified `Enter` regardless of held
/// modifiers or held `Enter`, restoring exact physical key state afterward.
pub fn plan_submit_enter(held: &HashSet<KeyUsage>) -> Vec<ChordStep> {
    let mut steps = Vec::with_capacity(10);
    let mut released = Vec::new();
    for m in ALL_MODIFIERS {
        if held.contains(&m) {
            steps.push(ChordStep {
                usage: m,
                pressed: false,
            });
            released.push(m);
        }
    }
    push_tap(KeyUsage::Enter, held, &mut steps);
    for &m in released.iter().rev() {
        steps.push(ChordStep {
            usage: m,
            pressed: true,
        });
    }
    steps
}

/// Overflow-free `i64` fractional remainder accumulator converting continuous 1/256th-px
/// scroll deltas into v120 scroll increments, passing discrete v120 deltas straight through
/// with zero conversion loss.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollAccumulator {
    rem_x: i64,
    rem_y: i64,
}

impl ScrollAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.rem_x = 0;
        self.rem_y = 0;
    }

    #[cfg(test)]
    pub fn remainders(&self) -> (i64, i64) {
        (self.rem_x, self.rem_y)
    }

    /// Consumes a [`Scroll`] event and returns `(horizontal_v120, vertical_v120)` if non-zero.
    pub fn step(&mut self, scroll: &Scroll) -> Option<(i32, i32)> {
        match scroll {
            Scroll::Discrete(d) => {
                let (dx, dy) = (d.dx_120(), d.dy_120());
                (dx != 0 || dy != 0).then_some((dx, dy))
            }
            Scroll::Continuous(c) => match c {
                ContinuousScroll::Move(m) => {
                    let num_x = self.rem_x + i64::from(m.dx()) * 120;
                    let num_y = self.rem_y + i64::from(m.dy()) * 120;
                    let vx = num_x / CONTINUOUS_DENOM;
                    let vy = num_y / CONTINUOUS_DENOM;
                    self.rem_x = num_x % CONTINUOUS_DENOM;
                    self.rem_y = num_y % CONTINUOUS_DENOM;
                    (vx != 0 || vy != 0).then_some((vx as i32, vy as i32))
                }
                ContinuousScroll::Stop(ScrollStop::Ended | ScrollStop::Cancelled) => {
                    self.reset();
                    None
                }
            },
        }
    }
}

/// 2D integer remainder accumulator yielding whole scroll steps per `divisor`
/// (e.g. `120` v120 units per coarse wheel notch, or `40` v120 units per macOS scroll line).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DetentAccumulator {
    rem_x: i32,
    rem_y: i32,
}

impl DetentAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.rem_x = 0;
        self.rem_y = 0;
    }

    /// Accumulates `(dx, dy)` and returns `(steps_x, steps_y)` crossing multiples of `divisor`.
    pub fn step(&mut self, dx: i32, dy: i32, divisor: i32) -> (i32, i32) {
        let div = divisor.max(1);
        let total_x = self.rem_x.saturating_add(dx);
        let total_y = self.rem_y.saturating_add(dy);
        let steps_x = total_x / div;
        let steps_y = total_y / div;
        self.rem_x = total_x % div;
        self.rem_y = total_y % div;
        (steps_x, steps_y)
    }
}

/// Adapts any [`DisplayWish`] to `max` and 4:2:0 / AV1 alignment (`width % 8 == 0`,
/// `height % 2 == 0`), never refusing for size.
pub fn fit_display_size(wish: DisplayWish, max: (u32, u32)) -> (u32, u32) {
    let max_w = (max.0 & !7).max(8);
    let max_h = (max.1 & !1).max(2);
    let w = (wish.width().min(max_w) & !7).max(8);
    let h = (wish.height().min(max_h) & !1).max(2);
    (w, h)
}

/// Scales a 1/256th picture-pixel coordinate in `[0..extent_px * 256]` onto `0..=65535`
/// (shared by Linux `/dev/uinput` `ABS_X`/`ABS_Y` and macOS USB HID Pen X/Y axes).
pub fn scale_fixed_to_u16(fixed_coord: u32, extent_px: u32) -> u16 {
    let denom = u64::from(extent_px.max(1)) * 256;
    let clamped = u64::from(fixed_coord).min(denom);
    ((clamped * 65_535 + denom / 2) / denom).min(65_535) as u16
}

/// Canonicalizes a raw clipboard MIME tag (stripping `;parameters`, trimming, lowercasing)
/// and maps the freedesktop `UTF8_STRING` alias to `text/plain`.
pub fn canonical_mime(raw: &str) -> Option<MimeType> {
    if raw == "UTF8_STRING" {
        return MimeType::parse("text/plain").ok();
    }
    let bare = raw.split(';').next()?.trim().to_ascii_lowercase();
    MimeType::parse(bare).ok()
}

/// Filters and deduplicates offered `(key, raw_mime)` clipboard targets into `(key, MimeType)`
/// pairs, picking the highest-priority `text/plain` wire format via `plain_priority` and
/// omitting uncompressed `image/bmp` / `image/tiff` whenever `image/png` is also offered.
pub fn filter_clipboard_offers<'a, K>(
    offered: impl IntoIterator<Item = (K, &'a str)>,
    plain_priority: impl Fn(&str) -> u8,
) -> Vec<(K, MimeType)> {
    let mut best_plain: Option<(u8, K)> = None;
    let mut has_png = false;
    let mut candidates: Vec<(K, MimeType)> = Vec::new();

    for (key, raw) in offered {
        let Some(mime) = canonical_mime(raw) else {
            continue;
        };
        if mime.as_str() == "text/plain" {
            let prio = plain_priority(raw);
            if best_plain.as_ref().is_none_or(|(best, _)| prio > *best) {
                best_plain = Some((prio, key));
            }
            continue;
        }
        if mime.as_str() == "image/png" {
            has_png = true;
        }
        candidates.push((key, mime));
    }

    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some((_, key)) = best_plain {
        if let Ok(plain) = MimeType::parse("text/plain") {
            seen.insert(plain.as_str().to_string());
            out.push((key, plain));
        }
    }

    for (key, mime) in candidates {
        if has_png && matches!(mime.as_str(), "image/bmp" | "image/tiff") {
            continue;
        }
        if out.len() >= Selection::MAX_ITEMS {
            break;
        }
        if seen.insert(mime.as_str().to_string()) {
            out.push((key, mime));
        }
    }
    out
}

fn mime_priority(mime: &str) -> u8 {
    match mime {
        "text/plain" => 0,
        "text/html" => 1,
        "image/png" => 2,
        "image/jpeg" => 3,
        _ => 4,
    }
}

/// Converts raw `(MimeType, bytes)` clipboard entries into a validated [`Selection`],
/// deduplicating by MIME type, dropping invalid UTF-8 `text/*` entries, omitting uncompressed
/// TIFF/BMP when PNG/JPEG is present, prioritizing core formats, and enforcing wire caps.
pub fn build_selection(items: Vec<(MimeType, Vec<u8>)>) -> Option<Selection> {
    let mut reps = Vec::new();
    let mut seen = HashSet::new();

    for (mime, bytes) in items {
        if bytes.is_empty() || !seen.insert(mime.as_str().to_string()) {
            continue;
        }
        let rep = if mime.is_text() {
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            let Ok(r) = Representation::text(mime, text) else {
                continue;
            };
            r
        } else {
            let Ok(r) = Representation::bytes(mime, bytes) else {
                continue;
            };
            r
        };
        reps.push(rep);
    }

    let has_compressed_image = reps
        .iter()
        .any(|r| matches!(r.mime().as_str(), "image/png" | "image/jpeg"));
    if has_compressed_image {
        reps.retain(|r| {
            !matches!(
                r.mime().as_str(),
                "image/tiff" | "image/bmp" | "image/x-ms-bmp"
            )
        });
    }

    reps.sort_by_key(|r| mime_priority(r.mime().as_str()));

    let mut chosen = Vec::new();
    let mut total = 0usize;
    for rep in reps {
        if chosen.len() >= Selection::MAX_ITEMS {
            break;
        }
        let next_total = total.saturating_add(rep.byte_len());
        if next_total > MAX_SELECTION_BYTES {
            continue;
        }
        total = next_total;
        chosen.push(rep);
    }

    Selection::new(chosen).ok()
}

/// Tap-slop radius in `wl_fixed_t` 1/256th picture-pixel units (10 picture pixels,
/// ~5 pt on a 2x Retina iPad Pro). Sub-pixel contact wobble within this circle around the
/// initial touchdown anchor suppresses pointer motion until lift (producing a clean zero-drag
/// click) or exit (entering continuous drag).
pub const TAP_SLOP_FIXED: u32 = 10 * 256;

const TAP_SLOP_SQ: u64 = (TAP_SLOP_FIXED as u64) * (TAP_SLOP_FIXED as u64);

/// One core-pointer action produced by [`TabletPointerFallback`] when native tablet
/// injection (`/dev/uinput`) is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackPointerOp {
    Move(Point),
    Button(Button, bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TipState {
    #[default]
    Up,
    TapPending {
        anchor: Point,
    },
    Dragging,
}

/// Pure fallback state machine mapping [`TabletFrame`]s to core pointer moves and buttons
/// (`Primary` for tip contact with a [`TAP_SLOP_FIXED`] tap deadzone, `Secondary` for `Stylus`,
/// `Tertiary` for `Stylus2`), shared identically between X11 and Wayland when `/dev/uinput` is
/// unavailable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabletPointerFallback {
    tip: TipState,
    stylus_down: [bool; 3],
}

impl TabletPointerFallback {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.tip = TipState::Up;
        self.stylus_down = [false; 3];
    }

    fn apply_pose(&mut self, pose: &TabletPose, out: &mut Vec<FallbackPointerOp>) {
        match (self.tip, pose) {
            (TipState::Up, TabletPose::Hover(h)) => {
                out.push(FallbackPointerOp::Move(h.at()));
            }
            (TipState::Up, TabletPose::Contact(c)) => {
                let anchor = c.at();
                out.push(FallbackPointerOp::Move(anchor));
                out.push(FallbackPointerOp::Button(Button::Primary, true));
                self.tip = TipState::TapPending { anchor };
            }
            (TipState::TapPending { anchor }, TabletPose::Contact(c)) => {
                let at = c.at();
                let dx = u64::from(at.x().abs_diff(anchor.x()));
                let dy = u64::from(at.y().abs_diff(anchor.y()));
                if dx * dx + dy * dy > TAP_SLOP_SQ {
                    self.tip = TipState::Dragging;
                    out.push(FallbackPointerOp::Move(at));
                }
            }
            (TipState::TapPending { anchor: _ }, TabletPose::Hover(h)) => {
                out.push(FallbackPointerOp::Button(Button::Primary, false));
                self.tip = TipState::Up;
                out.push(FallbackPointerOp::Move(h.at()));
            }
            (TipState::Dragging, TabletPose::Contact(c)) => {
                out.push(FallbackPointerOp::Move(c.at()));
            }
            (TipState::Dragging, TabletPose::Hover(h)) => {
                out.push(FallbackPointerOp::Move(h.at()));
                out.push(FallbackPointerOp::Button(Button::Primary, false));
                self.tip = TipState::Up;
            }
        }
    }

    fn apply_buttons(&mut self, buttons: &[TabletButtonChange], out: &mut Vec<FallbackPointerOp>) {
        for ch in buttons {
            let down = match ch.state {
                ButtonState::Pressed => true,
                ButtonState::Released => false,
            };
            let (idx, mapped) = match ch.button {
                TabletButton::Stylus => (0, Some(Button::Secondary)),
                TabletButton::Stylus2 => (1, Some(Button::Tertiary)),
                TabletButton::Stylus3 => (2, None),
            };
            if self.stylus_down[idx] != down {
                self.stylus_down[idx] = down;
                if let Some(btn) = mapped {
                    out.push(FallbackPointerOp::Button(btn, down));
                }
            }
        }
    }

    /// Translates `frame` into ordered core-pointer operations while tracking tip/button state.
    pub fn apply(&mut self, frame: &TabletFrame) -> Vec<FallbackPointerOp> {
        let mut out = Vec::new();
        match frame {
            TabletFrame::ProximityIn(prox) => {
                self.apply_pose(&prox.pose, &mut out);
            }
            TabletFrame::Update(update) => match update {
                TabletUpdate::Poses(tp) => {
                    for pose in tp.poses() {
                        self.apply_pose(pose, &mut out);
                    }
                    self.apply_buttons(tp.buttons(), &mut out);
                }
                TabletUpdate::Buttons(tb) => {
                    self.apply_buttons(tb.buttons(), &mut out);
                }
            },
            TabletFrame::ProximityOut => {
                match std::mem::take(&mut self.tip) {
                    TipState::Up => {}
                    TipState::TapPending { anchor: _ } | TipState::Dragging => {
                        out.push(FallbackPointerOp::Button(Button::Primary, false));
                    }
                }
                if std::mem::take(&mut self.stylus_down[0]) {
                    out.push(FallbackPointerOp::Button(Button::Secondary, false));
                }
                if std::mem::take(&mut self.stylus_down[1]) {
                    out.push(FallbackPointerOp::Button(Button::Tertiary, false));
                }
                self.stylus_down[2] = false;
            }
            TabletFrame::Gesture(gesture) => match gesture {
                TabletGesture::DoubleTap => {
                    log::trace!("ignoring tablet double-tap gesture in pointer fallback mode");
                }
            },
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        ContactPose, DiscreteScroll, HoverPose, RepresentationPayload, ScrollMove, ScrollMovePhase,
        TabletButtons, TabletPoses, TabletProximityIn, TabletTool,
    };

    #[test]
    fn legacy_resize_errors_keep_the_original_message() {
        struct Legacy;
        impl Resize for Legacy {
            fn resize(&mut self, _: DisplayWish) -> Result<(u32, u32), String> {
                Err("display unavailable".into())
            }
        }

        let mut screen = Legacy;
        let screen: &mut dyn Resize = &mut screen;
        let wish = DisplayWish::new(1920, 1080, 120).unwrap();
        let original = screen.resize(wish).unwrap_err();
        let typed = screen.resize_typed(wish).unwrap_err();
        assert!(matches!(&typed, BackendError::Legacy(msg) if msg == &original));
        assert_eq!(typed.to_string(), original);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_errors_keep_device_context_and_os_cause() {
        use std::error::Error;
        let source = std::io::Error::from_raw_os_error(libc::EACCES);
        let expected = format!("uinput ioctl 0x42 (0x1): {source}");
        let err = BackendError::from(UinputError::Ioctl {
            req: 0x42,
            val: 1,
            source,
        });
        assert_eq!(err.to_string(), expected);
        let os = err
            .source()
            .unwrap()
            .source()
            .unwrap()
            .downcast_ref::<std::io::Error>()
            .unwrap();
        assert_eq!(os.raw_os_error(), Some(libc::EACCES));
        assert_eq!(
            BackendError::from(X11Error::RootDepth(16)).to_string(),
            "unsupported root depth 16"
        );
        assert_eq!(
            BackendError::from(WaylandBackendError::ModeRejected { w: 800, h: 600 }).to_string(),
            "Wayland compositor rejected output mode 800x600"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn quartz_errors_keep_geometry_and_recording_guidance() {
        let err = BackendError::from(QuartzError::Geometry {
            w: 640,
            h: 480,
            stride: 2560,
            expected_w: 800,
            expected_h: 600,
        });
        assert_eq!(
            err.to_string(),
            "CVPixelBuffer geometry 640x480 (stride 2560) smaller than 800x600"
        );
        assert_eq!(
            QuartzError::ShareableContent(None).to_string(),
            "unknown error (grant Screen Recording in System Settings > Privacy & Security)"
        );
    }

    #[test]
    fn scroll_and_detent_accumulators_handle_move_stop_and_discrete() {
        let mut acc = ScrollAccumulator::new();
        assert_eq!(
            acc.step(&Scroll::Discrete(DiscreteScroll::new(60, -120).unwrap())),
            Some((60, -120))
        );
        assert_eq!(acc.remainders(), (0, 0));

        let half_notch = (PX_PER_NOTCH as i32) * 128;
        let first = acc.step(&Scroll::Continuous(ContinuousScroll::Move(
            ScrollMove::new(0, half_notch, Some(ScrollMovePhase::Began)).unwrap(),
        )));
        let second = acc.step(&Scroll::Continuous(ContinuousScroll::Move(
            ScrollMove::new(0, half_notch, Some(ScrollMovePhase::Changed)).unwrap(),
        )));
        assert_eq!(first.unwrap().1 + second.unwrap().1, 120);
        assert_eq!(acc.remainders(), (0, 0));

        let _ = acc.step(&Scroll::Continuous(ContinuousScroll::Move(
            ScrollMove::new(100, 100, Some(ScrollMovePhase::Changed)).unwrap(),
        )));
        assert_ne!(acc.remainders(), (0, 0));
        assert_eq!(
            acc.step(&Scroll::Continuous(ContinuousScroll::Stop(
                ScrollStop::Ended
            ))),
            None
        );
        assert_eq!(acc.remainders(), (0, 0));

        let mut det = DetentAccumulator::new();
        assert_eq!(det.step(20, -20, 40), (0, 0));
        assert_eq!(det.step(20, -60, 40), (1, -2));
        det.reset();
        assert_eq!(det.step(39, 39, 40), (0, 0));
    }

    #[test]
    fn clipboard_helpers_canonicalize_filter_and_prioritize() {
        assert_eq!(
            canonical_mime("UTF8_STRING").unwrap().as_str(),
            "text/plain"
        );
        assert_eq!(
            canonical_mime("TEXT/Plain; charset=utf-8")
                .unwrap()
                .as_str(),
            "text/plain"
        );
        assert!(canonical_mime("TARGETS").is_none());

        let offers = [
            (1u32, "text/plain"),
            (2, "UTF8_STRING"),
            (3, "image/tiff"),
            (4, "image/png"),
            (5, "text/html"),
        ];
        let filtered = filter_clipboard_offers(offers, |s| match s {
            "UTF8_STRING" => 3,
            "text/plain" => 1,
            _ => 0,
        });
        assert_eq!(filtered.len(), 3);
        assert_eq!(filtered[0].0, 2);
        assert_eq!(filtered[0].1.as_str(), "text/plain");
        assert_eq!(filtered[1].1.as_str(), "image/png");
        assert_eq!(filtered[2].1.as_str(), "text/html");

        let sel = build_selection(vec![
            (MimeType::parse("image/tiff").unwrap(), vec![1, 2, 3]),
            (MimeType::parse("text/x-bad").unwrap(), vec![0xFF, 0xFE]),
            (MimeType::parse("image/png").unwrap(), vec![0x89, b'P']),
            (MimeType::parse("text/plain").unwrap(), b"hi".to_vec()),
        ])
        .unwrap();
        let mimes: Vec<&str> = sel
            .representations()
            .iter()
            .map(|r| r.mime().as_str())
            .collect();
        assert_eq!(mimes, vec!["text/plain", "image/png"]);
        assert_eq!(
            sel.representations()[0].payload(),
            &RepresentationPayload::Text("hi".into())
        );
    }

    fn fixed_pt(x_px: u32, y_px: u32) -> Point {
        Point::new(x_px * 256, y_px * 256).unwrap()
    }

    fn hover_pose(at: Point) -> TabletPose {
        TabletPose::Hover(HoverPose::new(at, 1000, 0, 0, 0, 4167).unwrap())
    }

    fn contact_pose(at: Point) -> TabletPose {
        TabletPose::Contact(ContactPose::new(at, 30_000, 0, 0, 0, 4167).unwrap())
    }

    #[test]
    fn tablet_pointer_fallback_tap_slop_suppresses_landing_and_lift_wobble() {
        let mut fb = TabletPointerFallback::new();
        let p_hover = fixed_pt(100, 200);
        let anchor = fixed_pt(120, 220);
        // 240 Hz sub-pixel landing/lift wobble inside the 10 px circular deadzone:
        // (5, 0) -> 25, (6, 8) -> 100 (exact circle), (-7, -7) -> 98, (9, 0) -> 81.
        let wobble_1 = fixed_pt(125, 220);
        let wobble_boundary = fixed_pt(126, 228);
        let wobble_diag = fixed_pt(113, 213);
        let wobble_lift = fixed_pt(129, 220);
        let hover_after = fixed_pt(140, 240);

        assert_eq!(
            fb.apply(&TabletFrame::ProximityIn(TabletProximityIn {
                tool: TabletTool::Pen,
                pose: hover_pose(p_hover),
            })),
            vec![FallbackPointerOp::Move(p_hover)]
        );

        let tap_batch = TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(
                vec![
                    contact_pose(anchor),
                    contact_pose(wobble_1),
                    contact_pose(wobble_boundary),
                    contact_pose(wobble_diag),
                    contact_pose(wobble_lift),
                    hover_pose(hover_after),
                ],
                Vec::new(),
            )
            .unwrap(),
        ));
        // ZERO Move ops while Primary is held: button releases at exact anchor before hover move.
        assert_eq!(
            fb.apply(&tap_batch),
            vec![
                FallbackPointerOp::Move(anchor),
                FallbackPointerOp::Button(Button::Primary, true),
                FallbackPointerOp::Button(Button::Primary, false),
                FallbackPointerOp::Move(hover_after),
            ]
        );
    }

    #[test]
    fn tablet_pointer_fallback_drag_exits_deadzone_and_streams_all_subsequent_moves() {
        let mut fb = TabletPointerFallback::new();
        let anchor = fixed_pt(100, 100);
        // Exact boundary (10 px, 0) stays TapPending; +1/256 px exits to Dragging.
        let on_boundary = Point::new(anchor.x() + TAP_SLOP_FIXED, anchor.y()).unwrap();
        let past_boundary = Point::new(anchor.x() + TAP_SLOP_FIXED + 1, anchor.y()).unwrap();
        let back_near_anchor = fixed_pt(102, 100);
        let lift_hover = fixed_pt(105, 100);

        let batch = TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(
                vec![
                    contact_pose(anchor),
                    contact_pose(on_boundary),
                    contact_pose(past_boundary),
                    contact_pose(back_near_anchor),
                    hover_pose(lift_hover),
                ],
                Vec::new(),
            )
            .unwrap(),
        ));
        assert_eq!(
            fb.apply(&batch),
            vec![
                FallbackPointerOp::Move(anchor),
                FallbackPointerOp::Button(Button::Primary, true),
                FallbackPointerOp::Move(past_boundary),
                FallbackPointerOp::Move(back_near_anchor),
                FallbackPointerOp::Move(lift_hover),
                FallbackPointerOp::Button(Button::Primary, false),
            ]
        );

        // Verify circular isotropy on diagonal: (7, 7) -> 98 <= 100 stays TapPending,
        // while (8, 8) -> 128 > 100 transitions to Dragging.
        let diag_in = fixed_pt(107, 107);
        let diag_out = fixed_pt(108, 108);
        let diag_batch = TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(
                vec![
                    contact_pose(anchor),
                    contact_pose(diag_in),
                    contact_pose(diag_out),
                ],
                Vec::new(),
            )
            .unwrap(),
        ));
        assert_eq!(
            fb.apply(&diag_batch),
            vec![
                FallbackPointerOp::Move(anchor),
                FallbackPointerOp::Button(Button::Primary, true),
                FallbackPointerOp::Move(diag_out),
            ]
        );
        assert_eq!(
            fb.apply(&TabletFrame::ProximityOut),
            vec![FallbackPointerOp::Button(Button::Primary, false)]
        );
        assert!(fb.apply(&TabletFrame::ProximityOut).is_empty());
    }

    #[test]
    fn tablet_pointer_fallback_proximity_out_and_reset_while_tap_pending() {
        let mut fb = TabletPointerFallback::new();
        let anchor = fixed_pt(200, 300);
        let wobble = fixed_pt(204, 303);

        assert_eq!(
            fb.apply(&TabletFrame::Update(TabletUpdate::Poses(
                TabletPoses::new(vec![contact_pose(anchor), contact_pose(wobble)], Vec::new())
                    .unwrap(),
            ))),
            vec![
                FallbackPointerOp::Move(anchor),
                FallbackPointerOp::Button(Button::Primary, true),
            ]
        );
        // ProximityOut while TapPending releases Primary cleanly with zero extra Move.
        assert_eq!(
            fb.apply(&TabletFrame::ProximityOut),
            vec![FallbackPointerOp::Button(Button::Primary, false)]
        );
        assert!(fb.apply(&TabletFrame::ProximityOut).is_empty());

        // reset() clears TapPending state silently so subsequent ProximityOut emits nothing.
        assert_eq!(
            fb.apply(&TabletFrame::ProximityIn(TabletProximityIn {
                tool: TabletTool::Pen,
                pose: contact_pose(anchor),
            })),
            vec![
                FallbackPointerOp::Move(anchor),
                FallbackPointerOp::Button(Button::Primary, true),
            ]
        );
        fb.reset();
        assert!(fb.apply(&TabletFrame::ProximityOut).is_empty());
    }

    #[test]
    fn tablet_pointer_fallback_tracks_barrel_buttons_and_gesture() {
        let mut fb = TabletPointerFallback::new();
        let p0 = fixed_pt(100, 200);
        let p1 = fixed_pt(120, 220);
        let p2 = fixed_pt(140, 240);

        assert_eq!(
            fb.apply(&TabletFrame::ProximityIn(TabletProximityIn {
                tool: TabletTool::Pen,
                pose: hover_pose(p0),
            })),
            vec![FallbackPointerOp::Move(p0)]
        );

        // Single-contact tap + Stylus barrel button: tap releases Primary at p1 before moving
        // to p2, and Stylus maps to Button::Secondary.
        let batch = TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(
                vec![contact_pose(p1), hover_pose(p2)],
                vec![TabletButtonChange {
                    button: TabletButton::Stylus,
                    state: ButtonState::Pressed,
                }],
            )
            .unwrap(),
        ));
        assert_eq!(
            fb.apply(&batch),
            vec![
                FallbackPointerOp::Move(p1),
                FallbackPointerOp::Button(Button::Primary, true),
                FallbackPointerOp::Button(Button::Primary, false),
                FallbackPointerOp::Move(p2),
                FallbackPointerOp::Button(Button::Secondary, true),
            ]
        );

        // Repeated Stylus Pressed emits no duplicate Secondary press.
        assert!(fb
            .apply(&TabletFrame::Update(TabletUpdate::Buttons(
                TabletButtons::new(vec![TabletButtonChange {
                    button: TabletButton::Stylus,
                    state: ButtonState::Pressed,
                }])
                .unwrap()
            )))
            .is_empty());

        // Gesture is a clean no-op in fallback mode.
        assert!(fb
            .apply(&TabletFrame::Gesture(TabletGesture::DoubleTap))
            .is_empty());

        // Stylus2 maps to Button::Tertiary; Stylus3 maps to None.
        assert_eq!(
            fb.apply(&TabletFrame::Update(TabletUpdate::Buttons(
                TabletButtons::new(vec![
                    TabletButtonChange {
                        button: TabletButton::Stylus2,
                        state: ButtonState::Pressed,
                    },
                    TabletButtonChange {
                        button: TabletButton::Stylus3,
                        state: ButtonState::Pressed,
                    },
                ])
                .unwrap()
            ))),
            vec![FallbackPointerOp::Button(Button::Tertiary, true)]
        );

        // ProximityOut releases Secondary and Tertiary cleanly.
        assert_eq!(
            fb.apply(&TabletFrame::ProximityOut),
            vec![
                FallbackPointerOp::Button(Button::Secondary, false),
                FallbackPointerOp::Button(Button::Tertiary, false),
            ]
        );
        assert!(fb.apply(&TabletFrame::ProximityOut).is_empty());
    }

    #[test]
    fn fit_display_size_and_scale_fixed_to_u16() {
        let wish = DisplayWish::new(2388, 1668, 240).unwrap();
        assert_eq!(fit_display_size(wish, (3840, 2160)), (2384, 1668));
        assert_eq!(scale_fixed_to_u16(0, 1920), 0);
        assert_eq!(scale_fixed_to_u16(960 * 256, 1920), 32_768);
        assert_eq!(scale_fixed_to_u16(1920 * 256, 1920), 65_535);
    }

    #[test]
    fn classify_wm_class_recognizes_standard_terminals_and_gui_apps() {
        for term in [
            b"xfce4-terminal\0Xfce4-terminal\0".as_slice(),
            b"Alacritty\0Alacritty\0".as_slice(),
            b"kitty\0kitty\0".as_slice(),
            b"foot\0foot\0".as_slice(),
            b"wezterm\0WezTerm\0".as_slice(),
            b"gnome-terminal-server\0Gnome-terminal\0".as_slice(),
            b"xterm\0XTerm\0".as_slice(),
            b"uxterm\0UXTerm\0".as_slice(),
            b"urxvt\0URxvt\0".as_slice(),
            b"st-256color\0st-256color\0".as_slice(),
            b"konsole\0konsole\0".as_slice(),
            b"tilix\0Tilix\0".as_slice(),
            b"terminator\0Terminator\0".as_slice(),
            b"ghostty\0Ghostty\0".as_slice(),
            b"sakura\0Sakura\0".as_slice(),
            b"lxterminal\0Lxterminal\0".as_slice(),
            b"mate-terminal\0Mate-terminal\0".as_slice(),
            b"qterminal\0qterminal\0".as_slice(),
            b"rio\0Rio\0".as_slice(),
            b"contour\0Contour\0".as_slice(),
            // Missing trailing NUL, mixed case, or terminal in second slot only
            b"custom-instance\0GNOME-TERMINAL".as_slice(),
            b"\xff\xfe\0rxvt\0".as_slice(),
        ] {
            assert_eq!(
                classify_wm_class(term),
                FocusKind::Terminal,
                "expected Terminal for {term:?}"
            );
        }

        for gui in [
            b"".as_slice(),
            b"\0\0".as_slice(),
            b"firefox\0Firefox\0".as_slice(),
            b"chromium\0Chromium\0".as_slice(),
            b"code\0Code\0".as_slice(),
            b"gimp-2.10\0Gimp-2.10\0".as_slice(),
            b"mousepad\0Mousepad\0".as_slice(),
            b"fast-st\0Fast-st\0".as_slice(),
            b"\xff\xfe".as_slice(),
        ] {
            assert_eq!(
                classify_wm_class(gui),
                FocusKind::Gui,
                "expected Gui for {gui:?}"
            );
        }
    }

    #[test]
    fn x11_paste_chord_routes_text_by_focus_and_png_always_ctrl_v() {
        assert_eq!(
            x11_paste_chord(true, FocusKind::Terminal),
            PasteChord::CtrlShiftV
        );
        assert_eq!(x11_paste_chord(true, FocusKind::Gui), PasteChord::CtrlV);
        assert_eq!(
            x11_paste_chord(false, FocusKind::Terminal),
            PasteChord::CtrlV
        );
        assert_eq!(x11_paste_chord(false, FocusKind::Gui), PasteChord::CtrlV);
    }

    #[test]
    fn plan_paste_chord_and_submit_enter_preserve_held_keys_and_apply_exact_modifiers() {
        let held_combos: Vec<HashSet<KeyUsage>> = vec![
            HashSet::new(),
            [KeyUsage::ShiftLeft].into_iter().collect(),
            [KeyUsage::ControlRight].into_iter().collect(),
            [KeyUsage::ControlLeft, KeyUsage::ShiftRight]
                .into_iter()
                .collect(),
            [KeyUsage::AltLeft, KeyUsage::MetaRight, KeyUsage::KeyV]
                .into_iter()
                .collect(),
            [KeyUsage::MetaLeft, KeyUsage::ShiftLeft, KeyUsage::Enter]
                .into_iter()
                .collect(),
            ALL_MODIFIERS.into_iter().collect(),
        ];

        for initial in &held_combos {
            for chord in [PasteChord::CtrlV, PasteChord::CtrlShiftV, PasteChord::CmdV] {
                let steps = plan_paste_chord(chord, initial);
                let mut state = initial.clone();
                let mut saw_v_press = false;
                for step in steps {
                    if step.pressed {
                        assert!(
                            state.insert(step.usage),
                            "double-pressed {:?} for {chord:?} with initial {initial:?}",
                            step.usage
                        );
                        if step.usage == KeyUsage::KeyV {
                            saw_v_press = true;
                            let has_ctrl = state.contains(&KeyUsage::ControlLeft)
                                || state.contains(&KeyUsage::ControlRight);
                            let has_shift = state.contains(&KeyUsage::ShiftLeft)
                                || state.contains(&KeyUsage::ShiftRight);
                            let has_alt = state.contains(&KeyUsage::AltLeft)
                                || state.contains(&KeyUsage::AltRight);
                            let has_meta = state.contains(&KeyUsage::MetaLeft)
                                || state.contains(&KeyUsage::MetaRight);
                            match chord {
                                PasteChord::CtrlV => {
                                    assert!(has_ctrl && !has_shift && !has_alt && !has_meta);
                                }
                                PasteChord::CtrlShiftV => {
                                    assert!(has_ctrl && has_shift && !has_alt && !has_meta);
                                }
                                PasteChord::CmdV => {
                                    assert!(!has_ctrl && !has_shift && !has_alt && has_meta);
                                }
                            }
                        }
                    } else {
                        assert!(
                            state.remove(&step.usage),
                            "released unheld {:?} for {chord:?} with initial {initial:?}",
                            step.usage
                        );
                    }
                }
                assert!(saw_v_press, "expected KeyV press for {chord:?}");
                assert_eq!(
                    &state, initial,
                    "held state not restored for {chord:?} with initial {initial:?}"
                );
            }

            let enter_steps = plan_submit_enter(initial);
            let mut state = initial.clone();
            let mut saw_enter_press = false;
            for step in enter_steps {
                if step.pressed {
                    assert!(state.insert(step.usage));
                    if step.usage == KeyUsage::Enter {
                        saw_enter_press = true;
                        for m in ALL_MODIFIERS {
                            assert!(
                                !state.contains(&m),
                                "modifier {m:?} held during Enter press"
                            );
                        }
                    }
                } else {
                    assert!(state.remove(&step.usage));
                }
            }
            assert!(saw_enter_press);
            assert_eq!(&state, initial);
        }
    }

    #[test]
    fn sanitize_origin_title_strips_controls_collapses_whitespace_and_truncates_utf8() {
        assert_eq!(sanitize_origin_title(""), None);
        assert_eq!(sanitize_origin_title("   \t\r\n\0\x07\x1b\x7f  "), None);
        assert_eq!(
            sanitize_origin_title("  agent-1 — bash  "),
            Some("agent-1 — bash".to_string())
        );
        assert_eq!(
            sanitize_origin_title("line1\nline2\r\n\t\tline3"),
            Some("line1 line2 line3".to_string())
        );
        assert_eq!(
            sanitize_origin_title("foo\0bar\x07baz\x1b[0m"),
            Some("foobarbaz[0m".to_string())
        );

        // Exact 128-byte ASCII cap.
        let exact = "a".repeat(MAX_SURFACE_ORIGIN_BYTES);
        assert_eq!(
            sanitize_origin_title(&format!("{exact}extra")),
            Some(exact.clone())
        );

        // Multi-byte UTF-8 character straddling byte 128 must never be split.
        let prefix_127 = "a".repeat(MAX_SURFACE_ORIGIN_BYTES - 1);
        let with_emoji = format!("{prefix_127}😀");
        let truncated = sanitize_origin_title(&with_emoji).unwrap();
        assert_eq!(truncated, prefix_127);
        assert!(truncated.len() <= MAX_SURFACE_ORIGIN_BYTES);

        // Space right before the 128-byte cap must not leave a trailing space.
        let prefix_127_word = format!("{prefix_127} next");
        let no_trailing = sanitize_origin_title(&prefix_127_word).unwrap();
        assert_eq!(no_trailing, prefix_127);
        assert!(!no_trailing.ends_with(' '));

        // Output always satisfies protocol SurfaceOrigin invariants.
        for sample in [
            "vim src/main.rs",
            &with_emoji,
            &prefix_127_word,
            "日本語タイトル — 🚀🔥",
            "a\nb\x00c",
        ] {
            let s = sanitize_origin_title(sample).unwrap();
            assert!(crate::protocol::SurfaceOrigin::new(s).is_ok());
        }
    }

    #[test]
    fn surface_target_registry_is_monotonic_bounded_at_64_and_evicts_oldest() {
        let mut reg = SurfaceTargetRegistry::new();
        assert_eq!(reg.lookup(NonZeroU64::new(1).unwrap()), None);

        let mut tokens = Vec::new();
        for i in 1..=SurfaceTargetRegistry::CAPACITY as u64 {
            let tok = reg.register(0x1000 + i);
            assert_eq!(tok.get(), i);
            tokens.push(tok);
        }
        for (idx, &tok) in tokens.iter().enumerate() {
            assert_eq!(reg.lookup(tok), Some(0x1000 + (idx as u64) + 1));
        }

        // Registering entry 65 evicts token 1 while preserving tokens 2..=65.
        let tok65 = reg.register(0x9999);
        assert_eq!(tok65.get(), 65);
        assert_eq!(reg.lookup(tokens[0]), None);
        assert_eq!(reg.lookup(tokens[1]), Some(0x1002));
        assert_eq!(reg.lookup(tokens[63]), Some(0x1040));
        assert_eq!(reg.lookup(tok65), Some(0x9999));

        // NoopWindowResolver always returns None.
        assert_eq!(NoopWindowResolver.resolve_origin(0x2400007), None);
    }

    #[test]
    fn x11_delivery_requestor_filter_rejects_clipboard_manager_and_matches_target_client() {
        let mask = 0x001f_ffff;
        let term_win = 0x0360_000f;
        let term_clip_win = 0x036f_2327;
        let xfsettingsd = 0x0160_0003;
        let other_app = 0x0480_0002;
        let xclip_helper = 0x0600_0001;

        assert!(x11_same_client(term_win, term_clip_win, mask));
        assert!(!x11_same_client(term_win, xfsettingsd, mask));
        assert!(!x11_same_client(0, term_win, mask));

        // Text delivery targeting terminal: xfsettingsd and unrelated apps are ignored;
        // terminal's own hidden GTK clipboard requestor window matches.
        assert!(!x11_matches_delivery_requestor(
            xfsettingsd,
            Some(term_win),
            xfsettingsd,
            mask
        ));
        assert!(!x11_matches_delivery_requestor(
            other_app,
            Some(term_win),
            xfsettingsd,
            mask
        ));
        assert!(x11_matches_delivery_requestor(
            term_clip_win,
            Some(term_win),
            xfsettingsd,
            mask
        ));
        assert!(x11_matches_delivery_requestor(
            term_win,
            Some(term_win),
            xfsettingsd,
            mask
        ));

        // PNG delivery (`expected_client = None`): still rejects CLIPBOARD_MANAGER
        // (xfsettingsd) while accepting external helpers like xclip.
        assert!(!x11_matches_delivery_requestor(
            xfsettingsd,
            None,
            xfsettingsd,
            mask
        ));
        assert!(x11_matches_delivery_requestor(
            xclip_helper,
            None,
            xfsettingsd,
            mask
        ));
        assert!(!x11_matches_delivery_requestor(0, None, xfsettingsd, mask));
    }
}
