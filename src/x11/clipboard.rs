//! X11 `CLIPBOARD` MIME translation, full outbound/inbound `INCR` chunking state machines,
//! and independent `CLIPBOARD` / `PRIMARY` ownership tracking.
//!
//! - When advertising viewer `Selection` on X11: `"text/plain"` is offered as `UTF8_STRING`,
//!   `text/plain;charset=utf-8`, `text/plain`, `TEXT`, and `STRING`; other MIME types map
//!   directly to their interned atom names.
//! - Payloads exceeding the X11 request chunk threshold are served via full ICCCM §2.7.2
//!   outbound `INCR` so >4 MiB pastes (up to 16 MiB) succeed reliably.
//! - Inbound `INCR` transfers abort any representation exceeding `MAX_SELECTION_BYTES`
//!   instead of publishing truncated/corrupted bytes.

use crate::protocol::{MimeType, Representation, Selection, MAX_SELECTION_BYTES};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Upper bound on one outbound `INCR` property chunk (256 KiB, well below typical X11
/// BigRequests limits and matching ICCCM recommendations).
pub const MAX_INCR_CHUNK_BYTES: usize = 256 * 1024;
/// Minimum outbound `INCR` chunk size for tiny core-protocol request limits.
pub const MIN_INCR_CHUNK_BYTES: usize = 4 * 1024;
/// Stale outbound `INCR` timeout so an unresponsive requestor cannot leak memory forever.
pub const OUTBOUND_INCR_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum simultaneous outbound `INCR` transfers tracked by the desktop thread.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const MAX_CONCURRENT_OUTBOUND_INCR: usize = 16;

/// Computes the chunk size (and direct-vs-INCR threshold) from X11's `maximum_request_bytes`.
pub fn outbound_incr_chunk_size(max_request_bytes: usize) -> usize {
    (max_request_bytes / 4).clamp(MIN_INCR_CHUNK_BYTES, MAX_INCR_CHUNK_BYTES)
}

/// Pure state machine for one outbound ICCCM `INCR` transfer to a single `(requestor, prop)`.
#[derive(Clone, Debug)]
pub struct OutboundIncrTransfer {
    pub target: u32,
    data: Vec<u8>,
    offset: usize,
    chunk_size: usize,
    pub started: Instant,
}

impl OutboundIncrTransfer {
    pub fn new(target: u32, data: Vec<u8>, chunk_size: usize, now: Instant) -> Self {
        Self {
            target,
            data,
            offset: 0,
            chunk_size: chunk_size.max(1),
            started: now,
        }
    }

    /// Declared lower-bound total byte length sent in the initial `INCR` 32-bit property.
    pub fn declared_len_u32(&self) -> u32 {
        self.data.len().min(u32::MAX as usize) as u32
    }

    /// Advances by one chunk when the requestor deletes the property; returns `Some(chunk)`
    /// for data chunks or `None` when all data has been sent and the 0-byte terminator
    /// should be written next.
    pub fn next_chunk(&mut self) -> Option<&[u8]> {
        if self.offset >= self.data.len() {
            return None;
        }
        let end = (self.offset + self.chunk_size).min(self.data.len());
        let chunk = &self.data[self.offset..end];
        self.offset = end;
        Some(chunk)
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= OUTBOUND_INCR_TIMEOUT
    }
}

/// Pure accumulator for an inbound ICCCM `INCR` transfer that strictly aborts the
/// representation if the payload exceeds `MAX_SELECTION_BYTES` (never truncating/corrupting).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InboundIncrState {
    buf: Vec<u8>,
    overflowed: bool,
}

impl InboundIncrState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a non-empty chunk, or marks the transfer aborted if it would exceed
    /// `MAX_SELECTION_BYTES` (freeing memory immediately).
    pub fn push_chunk(&mut self, chunk: &[u8]) {
        if self.overflowed {
            return;
        }
        if self.buf.len().saturating_add(chunk.len()) > MAX_SELECTION_BYTES {
            self.overflowed = true;
            self.buf.clear();
            self.buf.shrink_to_fit();
            return;
        }
        self.buf.extend_from_slice(chunk);
    }

    #[cfg(test)]
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// Consumes the completed transfer on the 0-byte terminator, returning `None` if the
    /// transfer overflowed `MAX_SELECTION_BYTES`.
    pub fn finish(self) -> Option<Vec<u8>> {
        if self.overflowed {
            None
        } else {
            Some(self.buf)
        }
    }
}

/// Maps an X11 selection target atom name to its canonical bare lowercase [`MimeType`].
pub fn canonical_mime(atom_name: &str) -> Option<MimeType> {
    match atom_name {
        "UTF8_STRING" | "text/plain;charset=utf-8" | "text/plain;charset=UTF-8" => {
            return MimeType::parse("text/plain").ok();
        }
        _ => {}
    }
    let bare = atom_name.split(';').next()?.trim().to_ascii_lowercase();
    MimeType::parse(bare).ok()
}

/// Priority rank for selecting which X11 target atom serves canonical `"text/plain"`.
fn plain_text_priority(atom_name: &str) -> u8 {
    match atom_name {
        "UTF8_STRING" => 3,
        "text/plain;charset=utf-8" | "text/plain;charset=UTF-8" => 2,
        "text/plain" => 1,
        _ => 0,
    }
}

/// Filters and deduplicates offered `(atom_id, atom_name)` X11 `TARGETS` into the ordered
/// list of `(atom_id, canonical_mime)` targets to fetch from the clipboard owner.
pub fn filter_targets(offered: &[(u32, String)]) -> Vec<(u32, MimeType)> {
    let mut best_plain: Option<(u8, u32)> = None;
    let mut has_png = false;
    let mut candidates: Vec<(u32, MimeType)> = Vec::new();

    for (atom, name) in offered {
        let Some(mime) = canonical_mime(name) else {
            continue;
        };
        if mime.as_str() == "text/plain" {
            let prio = plain_text_priority(name);
            if best_plain.is_none_or(|(best, _)| prio > best) {
                best_plain = Some((prio, *atom));
            }
            continue;
        }
        if mime.as_str() == "image/png" {
            has_png = true;
        }
        candidates.push((*atom, mime));
    }

    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some((_, atom)) = best_plain {
        let plain = MimeType::parse("text/plain").unwrap();
        seen.insert(plain.as_str().to_string());
        out.push((atom, plain));
    }

    for (atom, mime) in candidates {
        if has_png && matches!(mime.as_str(), "image/bmp" | "image/tiff") {
            continue;
        }
        if out.len() >= Selection::MAX_ITEMS {
            break;
        }
        if seen.insert(mime.as_str().to_string()) {
            out.push((atom, mime));
        }
    }
    out
}

/// Converts fetched `(MimeType, raw_bytes)` entries into a validated [`Selection`],
/// dropping empty items, invalid UTF-8 `text/*` entries, and items exceeding the 16 MiB cap.
pub fn build_selection(items: Vec<(MimeType, Vec<u8>)>) -> Option<Selection> {
    let mut reps = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0usize;

    for (mime, bytes) in items {
        if bytes.is_empty() || !seen.insert(mime.as_str().to_string()) {
            continue;
        }
        if total.saturating_add(bytes.len()) > MAX_SELECTION_BYTES {
            continue;
        }
        let rep = if mime.is_text() {
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            Representation::text(mime, text).ok()?
        } else {
            Representation::bytes(mime, bytes).ok()?
        };
        total += rep.byte_len();
        reps.push(rep);
        if reps.len() >= Selection::MAX_ITEMS {
            break;
        }
    }
    Selection::new(reps).ok()
}

/// Which X11 selection buffer a `SelectionRequest` or `SelectionClear` targets.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionSlot {
    Clipboard,
    Primary,
}

/// Tracks viewer-provided selections owned by `skiff` on X11 (`CLIPBOARD` and `PRIMARY`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnedSelections {
    clipboard: Option<Selection>,
    primary: Option<Selection>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl OwnedSelections {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` iff `CLIPBOARD` currently holds an equal `Selection`.
    pub fn holds_clipboard(&self, selection: &Selection) -> bool {
        self.clipboard.as_ref() == Some(selection)
    }

    /// Records ownership of both `CLIPBOARD` and `PRIMARY` for a viewer-provided `Selection`.
    pub fn set_both(&mut self, selection: Selection) {
        self.primary = Some(selection.clone());
        self.clipboard = Some(selection);
    }

    /// Clears ownership of the single `slot` reported lost by X11 `SelectionClear`.
    pub fn clear(&mut self, slot: SelectionSlot) {
        match slot {
            SelectionSlot::Clipboard => self.clipboard = None,
            SelectionSlot::Primary => self.primary = None,
        }
    }

    /// Returns the owned `Selection` for `slot`, if still owned by `skiff`.
    pub fn get(&self, slot: SelectionSlot) -> Option<&Selection> {
        match slot {
            SelectionSlot::Clipboard => self.clipboard.as_ref(),
            SelectionSlot::Primary => self.primary.as_ref(),
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod x11_owner {
    use super::super::connection::{intern_atom, AtomCache};
    use super::{outbound_incr_chunk_size, OutboundIncrTransfer, SelectionSlot};
    use crate::protocol::{RepresentationPayload, Selection};
    use std::time::Instant;
    use x11rb::connection::RequestConnection as _;
    use x11rb::errors::ConnectionError;
    use x11rb::protocol::xproto::{
        self, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, PropMode,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    pub(crate) struct Atoms {
        pub clipboard: u32,
        pub primary: u32,
        pub targets: u32,
        pub utf8: u32,
        pub text: u32,
        pub text_plain_utf8: u32,
        pub text_plain: u32,
        pub incr: u32,
        pub prop: u32,
    }

    impl Atoms {
        pub(crate) fn intern(conn: &RustConnection) -> Result<Self, String> {
            Ok(Self {
                clipboard: intern_atom(conn, "CLIPBOARD")?,
                primary: u32::from(AtomEnum::PRIMARY),
                targets: intern_atom(conn, "TARGETS")?,
                utf8: intern_atom(conn, "UTF8_STRING")?,
                text: intern_atom(conn, "TEXT")?,
                text_plain_utf8: intern_atom(conn, "text/plain;charset=utf-8")?,
                text_plain: intern_atom(conn, "text/plain")?,
                incr: intern_atom(conn, "INCR")?,
                prop: intern_atom(conn, "SKIFF_CLIP")?,
            })
        }

        pub(crate) fn slot_for(&self, atom: u32) -> Option<SelectionSlot> {
            if atom == self.clipboard {
                Some(SelectionSlot::Clipboard)
            } else if atom == self.primary {
                Some(SelectionSlot::Primary)
            } else {
                None
            }
        }

        pub(crate) fn plain_atoms(&self) -> [u32; 5] {
            [
                self.utf8,
                self.text_plain_utf8,
                self.text_plain,
                self.text,
                u32::from(AtomEnum::STRING),
            ]
        }
    }

    /// Outcome of servicing one X11 `SelectionRequestEvent`.
    pub(crate) enum AnswerOutcome {
        /// Requestor asked for an unsupported target/selection; reply with `property = NONE`.
        Refused,
        /// Entire response written directly into `(requestor, prop)`.
        Direct,
        /// Initiated ICCCM `INCR` transfer; caller registers the transfer and listens for
        /// `PropertyNotify(DELETE)` on `(requestor, prop)`.
        Incr(OutboundIncrTransfer),
    }

    /// Maps each representation of an owned `Selection` onto its X11 target atoms.
    pub(crate) fn offered_targets(
        conn: &RustConnection,
        atoms: &Atoms,
        selection: &Selection,
        cache: &mut AtomCache,
    ) -> Vec<u32> {
        let mut out = vec![atoms.targets];
        for rep in selection.representations() {
            if rep.mime().as_str() == "text/plain" {
                out.extend_from_slice(&atoms.plain_atoms());
            } else if let Some(atom) = cache.intern(conn, rep.mime().as_str()) {
                out.push(atom);
            }
        }
        out
    }

    /// Serves one `SelectionRequestEvent` from our owned `Selection`, switching smoothly to
    /// ICCCM `INCR` when payload bytes exceed the X11 chunk threshold.
    pub(crate) fn answer_request(
        conn: &RustConnection,
        own_win: u32,
        atoms: &Atoms,
        selection: &Selection,
        e: &xproto::SelectionRequestEvent,
        prop: u32,
        cache: &mut AtomCache,
    ) -> Result<AnswerOutcome, ConnectionError> {
        if atoms.slot_for(e.selection).is_none() {
            return Ok(AnswerOutcome::Refused);
        }
        if e.target == atoms.targets {
            let list = offered_targets(conn, atoms, selection, cache);
            conn.change_property32(PropMode::REPLACE, e.requestor, prop, AtomEnum::ATOM, &list)?;
            return Ok(AnswerOutcome::Direct);
        }

        let want_mime = if atoms.plain_atoms().contains(&e.target) {
            Some("text/plain".to_string())
        } else {
            cache.name(conn, e.target).map(|n| n.to_ascii_lowercase())
        };
        let Some(mime) = want_mime else {
            return Ok(AnswerOutcome::Refused);
        };
        let Some(rep) = selection
            .representations()
            .iter()
            .find(|r| r.mime().as_str() == mime)
        else {
            return Ok(AnswerOutcome::Refused);
        };
        let bytes = match rep.payload() {
            RepresentationPayload::Text(s) => s.as_bytes(),
            RepresentationPayload::Bytes(b) => b.as_slice(),
        };

        let chunk_size = outbound_incr_chunk_size(conn.maximum_request_bytes());
        if bytes.len() <= chunk_size {
            match conn.change_property8(PropMode::REPLACE, e.requestor, prop, e.target, bytes) {
                Ok(_) => Ok(AnswerOutcome::Direct),
                Err(ConnectionError::MaximumRequestLengthExceeded) => {
                    start_outbound_incr(conn, own_win, atoms, e, prop, bytes, chunk_size / 2)
                }
                Err(err) => Err(err),
            }
        } else {
            start_outbound_incr(conn, own_win, atoms, e, prop, bytes, chunk_size)
        }
    }

    fn start_outbound_incr(
        conn: &RustConnection,
        own_win: u32,
        atoms: &Atoms,
        e: &xproto::SelectionRequestEvent,
        prop: u32,
        bytes: &[u8],
        chunk_size: usize,
    ) -> Result<AnswerOutcome, ConnectionError> {
        if e.requestor != own_win {
            // Subscribe to PropertyNotify (for DELETE acks) and DestroyNotify (cleanup).
            let _ = conn.change_window_attributes(
                e.requestor,
                &ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
            );
        }
        let transfer =
            OutboundIncrTransfer::new(e.target, bytes.to_vec(), chunk_size, Instant::now());
        conn.change_property32(
            PropMode::REPLACE,
            e.requestor,
            prop,
            atoms.incr,
            &[transfer.declared_len_u32()],
        )?;
        Ok(AnswerOutcome::Incr(transfer))
    }
}
