//! Platform-neutral desktop backend seams shared across X11, Wayland, and macOS Quartz.
//!
//! Every desktop backend exposes the same four orthogonal capabilities:
//! 1. [`CaptureFactory`] / [`Capture`] — pull-based (pollable fd) or push-based (callback waking
//!    `Desk`) screen capture converting dirty bands into full-range BT.601 `I420`.
//! 2. [`Resize`] — scale-aware dynamic display mode switching (`DisplayWish`).
//! 3. [`crate::event::Inject`] — low-latency pointer, Apple Pencil / tablet, keyboard, and text
//!    injection (never stalled by 16 MiB clipboard transfers).
//! 4. [`DesktopSink`] / [`ClipboardSink`] — asynchronous two-way MIME clipboard and cursor updates.

use crate::convert::I420;
use crate::keys::KeyUsage;
use crate::protocol::{
    Button, ButtonState, ContinuousScroll, Cursor, DisplayWish, MimeType, Point, Representation,
    Scroll, ScrollStop, Selection, TabletButton, TabletButtonChange, TabletFrame, TabletGesture,
    TabletPose, TabletUpdate, MAX_SELECTION_BYTES,
};
use crate::seat::Waitable;
use crate::video::{ActiveMap, Band, Pending};
use std::collections::HashSet;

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
pub trait Capture: Send {
    fn size(&self) -> (u32, u32);

    /// Reports whether the backend already has buffered userspace work (`Ready`), exposes a
    /// pollable OS descriptor (`Poll`), or wakes `Desk` via push callbacks (`Push`).
    fn event_source(&self) -> EventSource<'_>;

    /// Drains backend events and updates pending damage / rebuild flags without blocking.
    fn pump(&mut self) -> Result<(), String>;

    /// Pause or resume backend damage tracking when the seat is empty or unwatched so idle
    /// sessions incur zero wakeups. Default is a no-op for backends with passive observation.
    fn set_active(&mut self, _active: bool) -> Result<(), String> {
        Ok(())
    }

    fn needs_rebuild(&self) -> bool;
    fn pending(&self) -> Pending;
    fn clear_damage(&mut self);
    fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending;
    fn full(&self) -> Band;

    /// Returns a contiguous `width * height * 4` BGRX snapshot of the current desktop.
    fn snapshot(&mut self) -> Result<Vec<u8>, String>;

    /// Acquires pixels and converts all requested `bands` into `dst` (full-range BT.601 `I420`).
    ///
    /// Combining acquisition and conversion keeps locked `XShm` / `wl_buffer` / `CVPixelBuffer`
    /// lifetimes strictly scoped and lets backends fan out all bands in a single worker barrier.
    fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String>;
}

/// Factory constructing fresh [`Capture`] instances on startup and after resolution rebuilds.
pub trait CaptureFactory: Send + 'static {
    type Capturer: Capture;
    fn build(&mut self, convert_threads: usize) -> Result<Self::Capturer, String>;
}

/// Platform dynamic-resolution resize abstraction accepting a scale-aware [`DisplayWish`].
pub trait Resize: Send + 'static {
    fn resize(&mut self, wish: DisplayWish) -> Result<(u32, u32), String>;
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

/// One core-pointer action produced by [`TabletPointerFallback`] when native tablet
/// injection (`/dev/uinput`) is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackPointerOp {
    Move(Point),
    Button(Button, bool),
}

/// Pure fallback state machine mapping [`TabletFrame`]s to core pointer moves and buttons
/// (`Primary` for tip contact, `Secondary` for `Stylus`, `Tertiary` for `Stylus2`), shared
/// identically between X11 and Wayland when `/dev/uinput` is unavailable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabletPointerFallback {
    tip_down: bool,
    stylus_down: [bool; 3],
}

impl TabletPointerFallback {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.tip_down = false;
        self.stylus_down = [false; 3];
    }

    fn apply_pose(&mut self, pose: &TabletPose, out: &mut Vec<FallbackPointerOp>) {
        out.push(FallbackPointerOp::Move(pose.at()));
        let want_down = pose.is_contact();
        if self.tip_down != want_down {
            self.tip_down = want_down;
            out.push(FallbackPointerOp::Button(Button::Primary, want_down));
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
                if std::mem::take(&mut self.tip_down) {
                    out.push(FallbackPointerOp::Button(Button::Primary, false));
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

    #[test]
    fn tablet_pointer_fallback_tracks_hover_contact_transitions_buttons_and_gesture() {
        let mut fb = TabletPointerFallback::new();
        let p0 = Point::new(100 * 256, 200 * 256).unwrap();
        let p1 = Point::new(120 * 256, 220 * 256).unwrap();
        let p2 = Point::new(140 * 256, 240 * 256).unwrap();

        let hover0 = TabletPose::Hover(HoverPose::new(p0, 5000, 0, 0, 0, 0).unwrap());
        let contact1 = TabletPose::Contact(ContactPose::new(p1, 30_000, 0, 0, 0, 4167).unwrap());
        let hover2 = TabletPose::Hover(HoverPose::new(p2, 1000, 0, 0, 0, 4167).unwrap());

        assert_eq!(
            fb.apply(&TabletFrame::ProximityIn(TabletProximityIn {
                tool: TabletTool::Pen,
                pose: hover0,
            })),
            vec![FallbackPointerOp::Move(p0)]
        );

        let batch = TabletFrame::Update(TabletUpdate::Poses(
            TabletPoses::new(
                vec![contact1, hover2],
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
                FallbackPointerOp::Move(p2),
                FallbackPointerOp::Button(Button::Primary, false),
                FallbackPointerOp::Button(Button::Secondary, true),
            ]
        );

        // Gesture is a clean no-op in fallback mode.
        assert!(fb
            .apply(&TabletFrame::Gesture(TabletGesture::DoubleTap))
            .is_empty());

        // Button-only update and ProximityOut release cleanly.
        assert_eq!(
            fb.apply(&TabletFrame::Update(TabletUpdate::Buttons(
                TabletButtons::new(vec![TabletButtonChange {
                    button: TabletButton::Stylus2,
                    state: ButtonState::Pressed,
                }])
                .unwrap()
            ))),
            vec![FallbackPointerOp::Button(Button::Tertiary, true)]
        );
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
}
