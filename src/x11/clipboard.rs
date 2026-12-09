//! X11 `CLIPBOARD` MIME translation (`Selection` with canonical bare lowercase MIME types).
//!
//! - When advertising viewer `Selection` on X11: `"text/plain"` is offered as `UTF8_STRING`,
//!   `text/plain;charset=utf-8`, `text/plain`, `TEXT`, and `STRING`; other MIME types map
//!   directly to their interned atom names.
//! - When fetching another X11 owner's `TARGETS`: maps `UTF8_STRING` / `text/plain;charset=utf-8`
//!   / `text/plain` -> `"text/plain"` (preferring `UTF8_STRING`), drops non-UTF-8 `text/*`,
//!   drops raw uncompressed `image/bmp` & `image/tiff` when `image/png` is present, and
//!   enforces `MAX_SELECTION_BYTES` (16 MiB).

use crate::protocol::{MimeType, Representation, Selection, MAX_SELECTION_BYTES};
use std::collections::HashSet;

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

/// Tracks viewer-provided selections owned by `voxl` on X11 (`CLIPBOARD` and `PRIMARY`).
///
/// - A new viewer `Selection` populates **both** `CLIPBOARD` and `PRIMARY` so right-click
///   Paste / `Ctrl+Shift+V` (`CLIPBOARD`) and middle-click / 3-finger tap (`PRIMARY`) both
///   paste what was copied on the viewer.
/// - Losing `PRIMARY` (e.g. highlighting text in a Linux terminal) clears only `PRIMARY` and
///   preserves `CLIPBOARD`; losing `CLIPBOARD` clears only `CLIPBOARD`.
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

    /// Returns the owned `Selection` for `slot`, if still owned by `voxl`.
    pub fn get(&self, slot: SelectionSlot) -> Option<&Selection> {
        match slot {
            SelectionSlot::Clipboard => self.clipboard.as_ref(),
            SelectionSlot::Primary => self.primary.as_ref(),
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod x11_owner {
    use super::super::connection::{atom_name, intern_atom};
    use super::SelectionSlot;
    use crate::protocol::{RepresentationPayload, Selection};
    use std::collections::HashMap;
    use x11rb::errors::ConnectionError;
    use x11rb::protocol::xproto::{self, AtomEnum, PropMode};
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
                prop: intern_atom(conn, "VOXL_CLIP")?,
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

    /// Maps each representation of an owned `Selection` onto its X11 target atoms.
    pub(crate) fn offered_targets(
        conn: &RustConnection,
        atoms: &Atoms,
        selection: &Selection,
        cache: &mut HashMap<String, u32>,
    ) -> Vec<u32> {
        let mut out = vec![atoms.targets];
        for rep in selection.representations() {
            if rep.mime().as_str() == "text/plain" {
                out.extend_from_slice(&atoms.plain_atoms());
            } else {
                let mime = rep.mime().as_str();
                let atom = match cache.get(mime) {
                    Some(&a) => a,
                    None => match intern_atom(conn, mime) {
                        Ok(a) => {
                            cache.insert(mime.to_string(), a);
                            a
                        }
                        Err(_) => continue,
                    },
                };
                out.push(atom);
            }
        }
        out
    }

    /// Serves one `SelectionRequestEvent` from our owned `Selection`.
    pub(crate) fn answer_request(
        conn: &RustConnection,
        atoms: &Atoms,
        selection: &Selection,
        e: &xproto::SelectionRequestEvent,
        prop: u32,
        cache: &mut HashMap<String, u32>,
    ) -> Result<bool, ConnectionError> {
        if atoms.slot_for(e.selection).is_none() {
            return Ok(false);
        }
        if e.target == atoms.targets {
            let list = offered_targets(conn, atoms, selection, cache);
            conn.change_property32(PropMode::REPLACE, e.requestor, prop, AtomEnum::ATOM, &list)?;
            return Ok(true);
        }

        let want_mime = if atoms.plain_atoms().contains(&e.target) {
            Some("text/plain".to_string())
        } else {
            atom_name(conn, e.target).map(|n| n.to_ascii_lowercase())
        };
        let Some(mime) = want_mime else {
            return Ok(false);
        };
        let Some(rep) = selection
            .representations()
            .iter()
            .find(|r| r.mime().as_str() == mime)
        else {
            return Ok(false);
        };
        let bytes = match rep.payload() {
            RepresentationPayload::Text(s) => s.as_bytes(),
            RepresentationPayload::Bytes(b) => b.as_slice(),
        };
        match conn.change_property8(PropMode::REPLACE, e.requestor, prop, e.target, bytes) {
            Ok(_) => Ok(true),
            Err(ConnectionError::MaximumRequestLengthExceeded) => {
                log::warn!(
                    "clipboard representation {mime} ({} bytes) exceeds X11 max request length",
                    bytes.len()
                );
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }
}
