//! macOS desktop clipboard (`NSPasteboard`) and cursor (`NSCursor`) synchronization.
//!
//! Runs a dedicated background thread (`quartz-desktop`) with scoped Objective-C
//! autorelease pools:
//! - Polls `NSPasteboard.generalPasteboard.changeCount`, suppresses concealed password
//!   manager entries (`org.nspasteboard.ConcealedType`), converts Apple UTIs to canonical
//!   bare lowercase MIME types (`Selection`), transcodes TIFF-only images to PNG, and
//!   pushes updates into [`crate::backend::DesktopSink`].
//! - Implements [`crate::backend::ClipboardSink`] asynchronously so large 16 MiB viewer
//!   clipboard writes never stall latency-sensitive input injection.
//! - Polls `NSCursor.currentSystemCursor`, rasterizes cursor images into premultiplied
//!   BGRA8 (`kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little`), deduplicates
//!   by content+hotspot hash, and pushes updates to [`crate::backend::DesktopSink`].

use super::ffi::*;
use super::DisplayGeometry;
use crate::backend::{ClipboardSink, DesktopSink};
use crate::protocol::{
    Cursor, CursorImage, MimeType, Representation, RepresentationPayload, Selection,
    MAX_SELECTION_BYTES,
};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// Universal pasteboard marker set by password managers (1Password, Keychain, Bitwarden, etc.).
pub const CONCEALED_PASTEBOARD_TYPE: &str = "org.nspasteboard.ConcealedType";

const CURSOR_POLL_INTERVAL: Duration = Duration::from_millis(33);
const CLIPBOARD_POLL_TICKS: u32 = 3; // ~100 ms

/// Returns `true` if `types` advertises a concealed / sensitive pasteboard entry that must
/// never be read or transmitted.
pub fn is_concealed_types(types: &[String]) -> bool {
    types
        .iter()
        .any(|t| t == CONCEALED_PASTEBOARD_TYPE || t == "com.agilebits.onepassword")
}

/// Maps a known Apple UTI or legacy AppKit pasteboard type string to a canonical bare
/// lowercase [`MimeType`].
pub fn uti_to_canonical_mime(uti: &str) -> Option<MimeType> {
    let known = match uti {
        "public.utf8-plain-text"
        | "public.plain-text"
        | "public.utf16-plain-text"
        | "public.utf16-external-plain-text"
        | "NSStringPboardType" => Some("text/plain"),
        "public.html" | "Apple HTML pasteboard type" => Some("text/html"),
        "public.rtf" | "NeXT Rich Text Format v1.0 pasteboard type" => Some("text/rtf"),
        "public.url" | "public.url-name" => Some("text/uri-list"),
        "public.png" => Some("image/png"),
        "public.jpeg" => Some("image/jpeg"),
        "public.tiff" | "NeXT TIFF v4.0 pasteboard type" => Some("image/tiff"),
        "com.compuserve.gif" => Some("image/gif"),
        "org.webmproject.webp" => Some("image/webp"),
        "public.svg-image" => Some("image/svg+xml"),
        "com.adobe.pdf" => Some("application/pdf"),
        "public.json" => Some("application/json"),
        _ => None,
    };
    if let Some(m) = known {
        return MimeType::parse(m).ok();
    }
    None
}

/// Maps a canonical bare lowercase [`MimeType`] to its primary Apple UTI string.
pub fn mime_to_uti(mime: &MimeType) -> Option<&'static str> {
    match mime.as_str() {
        "text/plain" => Some("public.utf8-plain-text"),
        "text/html" => Some("public.html"),
        "text/rtf" => Some("public.rtf"),
        "text/uri-list" => Some("public.url"),
        "image/png" => Some("public.png"),
        "image/jpeg" => Some("public.jpeg"),
        "image/tiff" => Some("public.tiff"),
        "image/gif" => Some("com.compuserve.gif"),
        "image/webp" => Some("org.webmproject.webp"),
        "image/svg+xml" => Some("public.svg-image"),
        "application/pdf" => Some("com.adobe.pdf"),
        "application/json" => Some("public.json"),
        _ => None,
    }
}

/// Canonicalizes a raw MIME header/tag string (stripping `;parameters`, trimming, lowercasing).
pub fn canonicalize_mime(raw: &str) -> Option<MimeType> {
    let bare = raw.split(';').next()?.trim().to_ascii_lowercase();
    MimeType::parse(bare).ok()
}

/// Priority ordering when selecting representations within the 16 MiB / 32-item wire caps.
fn mime_priority(mime: &str) -> u8 {
    match mime {
        "text/plain" => 0,
        "text/html" => 1,
        "image/png" => 2,
        "image/jpeg" => 3,
        _ => 4,
    }
}

/// Builds a validated [`Selection`] from raw `(MimeType, bytes)` entries, deduplicating by
/// canonical MIME type, dropping uncompressed `image/tiff` / `image/bmp` when a compressed
/// PNG/JPEG representation exists, verifying UTF-8 for `text/*`, and enforcing wire caps.
pub fn build_pasteboard_selection(candidates: Vec<(MimeType, Vec<u8>)>) -> Option<Selection> {
    let mut reps = Vec::new();
    let mut seen = HashSet::new();

    for (mime, bytes) in candidates {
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

const CLIPBOARD_OWN_TIMEOUT: Duration = Duration::from_millis(250);

struct ClipboardCommand {
    selection: Selection,
    ack: mpsc::SyncSender<()>,
}

/// [`ClipboardSink`] forwarding viewer selections to the `quartz-desktop` thread and
/// waiting until `NSPasteboard` has been written so a following `Cmd+V` sees the new clipboard.
pub struct QuartzClipboard {
    tx: mpsc::Sender<ClipboardCommand>,
}

impl ClipboardSink for QuartzClipboard {
    fn set_selection(&self, selection: Selection) {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(ClipboardCommand {
                selection,
                ack: ack_tx,
            })
            .is_err()
        {
            log::warn!("quartz-desktop thread exited before applying viewer clipboard");
            return;
        }
        if let Err(mpsc::RecvTimeoutError::Timeout) = ack_rx.recv_timeout(CLIPBOARD_OWN_TIMEOUT) {
            log::warn!("quartz clipboard sync timed out after {CLIPBOARD_OWN_TIMEOUT:?}");
        }
    }
}

/// Spawns the `quartz-desktop` thread syncing `NSPasteboard` and `NSCursor` with `sink`.
pub fn spawn(
    sink: Arc<dyn DesktopSink>,
    geometry: Arc<Mutex<DisplayGeometry>>,
) -> Result<Arc<dyn ClipboardSink>, String> {
    let (tx, rx) = mpsc::channel::<ClipboardCommand>();
    std::thread::Builder::new()
        .name("quartz-desktop".into())
        .spawn(move || desktop_loop(sink, geometry, rx))
        .map_err(|e| format!("no quartz-desktop thread: {e}"))?;
    Ok(Arc::new(QuartzClipboard { tx }))
}

fn desktop_loop(
    sink: Arc<dyn DesktopSink>,
    geometry: Arc<Mutex<DisplayGeometry>>,
    rx: mpsc::Receiver<ClipboardCommand>,
) {
    let mut last_change_count: isize = {
        let _pool = AutoreleasePool::new();
        // SAFETY: reads initial `NSPasteboard.generalPasteboard.changeCount`.
        unsafe { pasteboard_change_count().unwrap_or(-1) }
    };
    let mut last_written_count: Option<isize> = None;
    let mut pending_outbound: Option<(isize, Selection)> = None;
    let mut last_cursor_hash: Option<u64> = None;
    let mut tick: u32 = 0;

    loop {
        // Wait up to 33ms for an inbound viewer clipboard write, waking immediately if one arrives.
        let mut acks = Vec::new();
        let mut inbound = match rx.recv_timeout(CURSOR_POLL_INTERVAL) {
            Ok(cmd) => {
                acks.push(cmd.ack);
                Some(cmd.selection)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        // Coalesce bursty inbound clipboard updates to the latest selection.
        while let Ok(newer) = rx.try_recv() {
            acks.push(newer.ack);
            inbound = Some(newer.selection);
        }

        let _pool = AutoreleasePool::new();

        if let Some(sel) = inbound {
            // SAFETY: writes `sel` to `NSPasteboard.generalPasteboard` inside autorelease pool.
            if let Some(new_cc) = unsafe { write_pasteboard(&sel) } {
                last_change_count = new_cc;
                last_written_count = Some(new_cc);
                pending_outbound = None;
            }
            for ack in acks {
                let _ = ack.try_send(());
            }
        }

        // Poll desktop cursor at ~30 Hz.
        let scale = geometry.lock().backing_scale();
        // SAFETY: queries `NSCursor.currentSystemCursor` and rasterizes into premultiplied BGRA8.
        if let Some((hash, cursor)) = unsafe { poll_system_cursor(scale) } {
            if last_cursor_hash != Some(hash) {
                last_cursor_hash = Some(hash);
                sink.set_cursor(cursor);
            }
        }

        // Poll desktop clipboard every ~100 ms.
        tick = tick.wrapping_add(1);
        if tick.is_multiple_of(CLIPBOARD_POLL_TICKS) {
            // SAFETY: queries `NSPasteboard.generalPasteboard` inside autorelease pool.
            if let Some(cc) = unsafe { pasteboard_change_count() } {
                if cc != last_change_count {
                    last_change_count = cc;
                    pending_outbound = None;
                    if last_written_count != Some(cc) {
                        if let Some(sel) = unsafe { read_pasteboard() } {
                            if !sink.set_selection(sel.clone()) {
                                pending_outbound = Some((cc, sel));
                            }
                        }
                    }
                } else if let Some((pending_cc, ref sel)) = pending_outbound {
                    if pending_cc == cc && sink.set_selection(sel.clone()) {
                        pending_outbound = None;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Objective-C NSPasteboard helpers

unsafe fn general_pasteboard() -> Id {
    let cls = objc_getClass(c"NSPasteboard".as_ptr());
    if cls.is_null() {
        return std::ptr::null_mut();
    }
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    send_id(cls, sel_registerName(c"generalPasteboard".as_ptr()))
}

unsafe fn pasteboard_change_count() -> Option<isize> {
    let pb = general_pasteboard();
    if pb.is_null() {
        return None;
    }
    type MsgIsize = unsafe extern "C" fn(Id, Sel) -> isize;
    let send_isize: MsgIsize = std::mem::transmute(objc_msgSend as *const ());
    Some(send_isize(pb, sel_registerName(c"changeCount".as_ptr())))
}

/// Resolves an arbitrary UTI string to a canonical MIME type via `UTType` (macOS 11+).
unsafe fn dynamic_uti_to_mime(uti_ns: Id) -> Option<MimeType> {
    let cls = objc_getClass(c"UTType".as_ptr());
    if cls.is_null() || uti_ns.is_null() {
        return None;
    }
    type MsgObj = unsafe extern "C" fn(Id, Sel, Id) -> Id;
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    let send_obj: MsgObj = std::mem::transmute(objc_msgSend as *const ());
    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());

    let ut = send_obj(
        cls,
        sel_registerName(c"typeWithIdentifier:".as_ptr()),
        uti_ns,
    );
    if ut.is_null() {
        return None;
    }
    let mime_ns = send_id(ut, sel_registerName(c"preferredMIMEType".as_ptr()));
    let mime_str = cf_string_to_rust(mime_ns.cast())?;
    canonicalize_mime(&mime_str)
}

/// Resolves an arbitrary canonical MIME type to an Apple UTI string via `UTType` (macOS 11+).
unsafe fn dynamic_mime_to_uti(mime: &str) -> Option<String> {
    let cls = objc_getClass(c"UTType".as_ptr());
    if cls.is_null() {
        return None;
    }
    let mime_cf = cf_str(mime)?;
    type MsgObj = unsafe extern "C" fn(Id, Sel, Id) -> Id;
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    let send_obj: MsgObj = std::mem::transmute(objc_msgSend as *const ());
    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());

    let ut = send_obj(
        cls,
        sel_registerName(c"typeWithMIMEType:".as_ptr()),
        mime_cf.as_ptr() as Id,
    );
    if ut.is_null() {
        return None;
    }
    let id_ns = send_id(ut, sel_registerName(c"identifier".as_ptr()));
    cf_string_to_rust(id_ns.cast())
}

unsafe fn nsdata_to_vec(data: Id) -> Option<Vec<u8>> {
    if data.is_null() {
        return None;
    }
    type MsgUsize = unsafe extern "C" fn(Id, Sel) -> usize;
    type MsgBytes = unsafe extern "C" fn(Id, Sel) -> *const u8;
    let send_usize: MsgUsize = std::mem::transmute(objc_msgSend as *const ());
    let send_bytes: MsgBytes = std::mem::transmute(objc_msgSend as *const ());

    let len = send_usize(data, sel_registerName(c"length".as_ptr()));
    if len == 0 || len > MAX_SELECTION_BYTES {
        return None;
    }
    let ptr = send_bytes(data, sel_registerName(c"bytes".as_ptr()));
    if ptr.is_null() {
        return None;
    }
    Some(std::slice::from_raw_parts(ptr, len).to_vec())
}

/// Transcodes macOS TIFF clipboard data into PNG via `NSBitmapImageRep`.
unsafe fn transcode_tiff_to_png(tiff_data: Id) -> Option<Vec<u8>> {
    let rep_cls = objc_getClass(c"NSBitmapImageRep".as_ptr());
    let dict_cls = objc_getClass(c"NSDictionary".as_ptr());
    if rep_cls.is_null() || dict_cls.is_null() || tiff_data.is_null() {
        return None;
    }
    type MsgObj = unsafe extern "C" fn(Id, Sel, Id) -> Id;
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    type MsgRep = unsafe extern "C" fn(Id, Sel, usize, Id) -> Id;

    let send_obj: MsgObj = std::mem::transmute(objc_msgSend as *const ());
    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    let send_rep: MsgRep = std::mem::transmute(objc_msgSend as *const ());

    let rep = send_obj(
        rep_cls,
        sel_registerName(c"imageRepWithData:".as_ptr()),
        tiff_data,
    );
    if rep.is_null() {
        return None;
    }
    let empty_props = send_id(dict_cls, sel_registerName(c"dictionary".as_ptr()));
    let png_data = send_rep(
        rep,
        sel_registerName(c"representationUsingType:properties:".as_ptr()),
        NSBitmapImageFileTypePNG,
        empty_props,
    );
    nsdata_to_vec(png_data)
}

unsafe fn read_pasteboard() -> Option<Selection> {
    let pb = general_pasteboard();
    if pb.is_null() {
        return None;
    }
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    type MsgUsize = unsafe extern "C" fn(Id, Sel) -> usize;
    type MsgAt = unsafe extern "C" fn(Id, Sel, usize) -> Id;
    type MsgObj = unsafe extern "C" fn(Id, Sel, Id) -> Id;

    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    let send_usize: MsgUsize = std::mem::transmute(objc_msgSend as *const ());
    let send_at: MsgAt = std::mem::transmute(objc_msgSend as *const ());
    let send_obj: MsgObj = std::mem::transmute(objc_msgSend as *const ());

    let types_arr = send_id(pb, sel_registerName(c"types".as_ptr()));
    if types_arr.is_null() {
        return None;
    }
    let count = send_usize(types_arr, sel_registerName(c"count".as_ptr()));
    if count == 0 {
        return None;
    }

    let sel_at = sel_registerName(c"objectAtIndex:".as_ptr());
    let mut type_entries: Vec<(Id, String)> = Vec::with_capacity(count);
    let mut type_names: Vec<String> = Vec::with_capacity(count);
    for i in 0..count {
        let t_ns = send_at(types_arr, sel_at, i);
        if let Some(name) = cf_string_to_rust(t_ns.cast()) {
            type_names.push(name.clone());
            type_entries.push((t_ns, name));
        }
    }

    if is_concealed_types(&type_names) {
        log::debug!("suppressing concealed macOS pasteboard entry");
        return None;
    }

    let sel_str_for_type = sel_registerName(c"stringForType:".as_ptr());
    let sel_data_for_type = sel_registerName(c"dataForType:".as_ptr());

    let mut candidates: Vec<(MimeType, Vec<u8>)> = Vec::new();
    let mut has_plain = false;
    let mut has_png_or_jpeg = false;
    let mut tiff_ns_type: Option<Id> = None;

    // Prefer `stringForType:NSPasteboardTypeString` first for crisp UTF-8 plain text.
    if !NSPasteboardTypeString.is_null() {
        let s_ns = send_obj(pb, sel_str_for_type, NSPasteboardTypeString);
        if let Some(text) = cf_string_to_rust(s_ns.cast()) {
            if !text.is_empty() {
                if let Ok(plain) = MimeType::parse("text/plain") {
                    candidates.push((plain, text.into_bytes()));
                    has_plain = true;
                }
            }
        }
    }

    for &(t_ns, ref name) in &type_entries {
        let Some(mime) = uti_to_canonical_mime(name).or_else(|| dynamic_uti_to_mime(t_ns)) else {
            continue;
        };
        if has_plain && mime.as_str() == "text/plain" {
            continue;
        }
        if mime.as_str() == "image/tiff" {
            tiff_ns_type.get_or_insert(t_ns);
            continue;
        }
        let data = send_obj(pb, sel_data_for_type, t_ns);
        let Some(bytes) = nsdata_to_vec(data) else {
            continue;
        };
        if matches!(mime.as_str(), "image/png" | "image/jpeg") {
            has_png_or_jpeg = true;
        }
        candidates.push((mime, bytes));
    }

    // If macOS offered TIFF without PNG/JPEG (common for Preview/Safari/screenshots),
    // transcode to compact PNG so remote viewers can paste the image natively.
    if !has_png_or_jpeg {
        if let Some(t_ns) = tiff_ns_type {
            let tiff_data = send_obj(pb, sel_data_for_type, t_ns);
            if let Some(png_bytes) = transcode_tiff_to_png(tiff_data) {
                if let Ok(png_mime) = MimeType::parse("image/png") {
                    candidates.push((png_mime, png_bytes));
                }
            } else if let Some(raw_tiff) = nsdata_to_vec(tiff_data) {
                if let Ok(tiff_mime) = MimeType::parse("image/tiff") {
                    candidates.push((tiff_mime, raw_tiff));
                }
            }
        }
    }

    build_pasteboard_selection(candidates)
}

unsafe fn write_pasteboard(selection: &Selection) -> Option<isize> {
    let pb = general_pasteboard();
    let item_cls = objc_getClass(c"NSPasteboardItem".as_ptr());
    let data_cls = objc_getClass(c"NSData".as_ptr());
    let arr_cls = objc_getClass(c"NSArray".as_ptr());
    if pb.is_null() || item_cls.is_null() || data_cls.is_null() || arr_cls.is_null() {
        return None;
    }

    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    type MsgIsize = unsafe extern "C" fn(Id, Sel) -> isize;
    type MsgObj = unsafe extern "C" fn(Id, Sel, Id) -> Id;
    type MsgBoolObj = unsafe extern "C" fn(Id, Sel, Id) -> i8;
    type MsgSetData = unsafe extern "C" fn(Id, Sel, Id, Id) -> i8;
    type MsgDataBytes = unsafe extern "C" fn(Id, Sel, *const u8, usize) -> Id;

    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    let send_isize: MsgIsize = std::mem::transmute(objc_msgSend as *const ());
    let send_obj: MsgObj = std::mem::transmute(objc_msgSend as *const ());
    let send_bool_obj: MsgBoolObj = std::mem::transmute(objc_msgSend as *const ());
    let send_set_data: MsgSetData = std::mem::transmute(objc_msgSend as *const ());
    let send_data_bytes: MsgDataBytes = std::mem::transmute(objc_msgSend as *const ());

    let item_raw = send_id(item_cls, sel_registerName(c"alloc".as_ptr()));
    let item = send_id(item_raw, sel_registerName(c"init".as_ptr()));
    if item.is_null() {
        return None;
    }

    let sel_data_with_bytes = sel_registerName(c"dataWithBytes:length:".as_ptr());
    let sel_set_data = sel_registerName(c"setData:forType:".as_ptr());
    let sel_set_string = sel_registerName(c"setString:forType:".as_ptr());

    let mut wrote_any = false;
    for rep in selection.representations() {
        let uti_owned: Option<String>;
        let uti_str: &str = if let Some(known) = mime_to_uti(rep.mime()) {
            known
        } else {
            uti_owned = dynamic_mime_to_uti(rep.mime().as_str());
            match uti_owned.as_deref() {
                Some(u) => u,
                None => continue,
            }
        };
        let Some(uti_cf) = cf_str(uti_str) else {
            continue;
        };

        let ok = match rep.payload() {
            RepresentationPayload::Text(s) if rep.mime().as_str() == "text/plain" => {
                if let Some(text_cf) = cf_str(s) {
                    send_set_data(
                        item,
                        sel_set_string,
                        text_cf.as_ptr() as Id,
                        uti_cf.as_ptr() as Id,
                    ) != 0
                } else {
                    false
                }
            }
            RepresentationPayload::Text(s) => {
                let ns_data = send_data_bytes(data_cls, sel_data_with_bytes, s.as_ptr(), s.len());
                !ns_data.is_null()
                    && send_set_data(item, sel_set_data, ns_data, uti_cf.as_ptr() as Id) != 0
            }
            RepresentationPayload::Bytes(b) => {
                let ns_data = send_data_bytes(data_cls, sel_data_with_bytes, b.as_ptr(), b.len());
                !ns_data.is_null()
                    && send_set_data(item, sel_set_data, ns_data, uti_cf.as_ptr() as Id) != 0
            }
        };
        wrote_any |= ok;
    }

    let result = if wrote_any {
        let _ = send_isize(pb, sel_registerName(c"clearContents".as_ptr()));
        let arr = send_obj(
            arr_cls,
            sel_registerName(c"arrayWithObject:".as_ptr()),
            item,
        );
        let _ = send_bool_obj(pb, sel_registerName(c"writeObjects:".as_ptr()), arr);
        Some(send_isize(pb, sel_registerName(c"changeCount".as_ptr())))
    } else {
        None
    };

    objc_release(item);
    result
}

// ---------------------------------------------------------------------------
// Objective-C NSCursor -> premultiplied BGRA8 `CursorImage`

unsafe fn poll_system_cursor(scale: f64) -> Option<(u64, Cursor)> {
    let cls = objc_getClass(c"NSCursor".as_ptr());
    if cls.is_null() {
        return None;
    }
    type MsgId = unsafe extern "C" fn(Id, Sel) -> Id;
    type MsgPoint = unsafe extern "C" fn(Id, Sel) -> CGPoint;
    type MsgSize = unsafe extern "C" fn(Id, Sel) -> CGSize;
    type MsgCgImage = unsafe extern "C" fn(Id, Sel, *mut CGRect, Id, Id) -> CGImageRef;

    let send_id: MsgId = std::mem::transmute(objc_msgSend as *const ());
    let send_point: MsgPoint = std::mem::transmute(objc_msgSend as *const ());
    let send_size: MsgSize = std::mem::transmute(objc_msgSend as *const ());
    let send_cg_image: MsgCgImage = std::mem::transmute(objc_msgSend as *const ());

    let cursor = send_id(cls, sel_registerName(c"currentSystemCursor".as_ptr()));
    if cursor.is_null() {
        return None;
    }
    let image = send_id(cursor, sel_registerName(c"image".as_ptr()));
    if image.is_null() {
        return None;
    }
    let hot = send_point(cursor, sel_registerName(c"hotSpot".as_ptr()));
    let size = send_size(image, sel_registerName(c"size".as_ptr()));
    if !size.width.is_finite()
        || !size.height.is_finite()
        || size.width <= 0.0
        || size.height <= 0.0
    {
        return None;
    }

    let scale = scale.clamp(1.0, 4.0);
    let w = (size.width * scale).round().clamp(
        f64::from(CursorImage::MIN_SIDE),
        f64::from(CursorImage::MAX_SIDE),
    ) as u32;
    let h = (size.height * scale).round().clamp(
        f64::from(CursorImage::MIN_SIDE),
        f64::from(CursorImage::MAX_SIDE),
    ) as u32;
    let hot_x = ((hot.x * scale).round() as i64).clamp(0, i64::from(w - 1)) as u32;
    let hot_y = ((hot.y * scale).round() as i64).clamp(0, i64::from(h - 1)) as u32;

    let mut proposed = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: f64::from(w),
            height: f64::from(h),
        },
    };
    // Returned CGImageRef is CF_RETURNS_NOT_RETAINED (autoreleased); do NOT call CGImageRelease.
    let cg_img = send_cg_image(
        image,
        sel_registerName(c"CGImageForProposedRect:context:hints:".as_ptr()),
        &mut proposed,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    );
    if cg_img.is_null() {
        return None;
    }

    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    let cs = {
        let srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        if srgb.is_null() {
            CGColorSpaceCreateDeviceRGB()
        } else {
            srgb
        }
    };
    let ctx = CGBitmapContextCreate(
        bgra.as_mut_ptr().cast::<c_void>(),
        w as usize,
        h as usize,
        8,
        (w as usize) * 4,
        cs,
        kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little,
    );
    CGColorSpaceRelease(cs);
    if ctx.is_null() {
        return None;
    }
    CGContextDrawImage(
        ctx,
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: f64::from(w),
                height: f64::from(h),
            },
        },
        cg_img,
    );
    CGContextRelease(ctx);

    let hash = cursor_hash(w, h, hot_x, hot_y, &bgra);
    let cursor_img = CursorImage::new(w, h, hot_x, hot_y, bgra).ok()?;
    Some((hash, Cursor::Image(cursor_img)))
}

/// Fast FNV-1a 64-bit fingerprint for cursor deduplication.
pub fn cursor_hash(w: u32, h: u32, hot_x: u32, hot_y: u32, bgra: &[u8]) -> u64 {
    let mut h_val: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [w, h, hot_x, hot_y] {
        for b in v.to_le_bytes() {
            h_val ^= u64::from(b);
            h_val = h_val.wrapping_mul(0x0100_0000_01b3);
        }
    }
    for &b in bgra {
        h_val ^= u64::from(b);
        h_val = h_val.wrapping_mul(0x0100_0000_01b3);
    }
    h_val
}
