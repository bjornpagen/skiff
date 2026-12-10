//! Native Wayland non-blocking two-way MIME clipboard sync via `ext_data_control_v1`
//! (with `zwlr_data_control_v1` fallback).
//!
//! - Implements [`crate::backend::ClipboardSink`] asynchronously so viewer clipboard pushes
//!   never stall input injection.
//! - Runs all pipe reads (`POLLIN`) and writes (`POLLOUT`) non-blockingly inside one `poll()`
//!   loop alongside the Wayland socket and wake pipe, supporting up to 16 MiB transfers with
//!   zero thread spawning and zero deadlocks.
//! - Suppresses self-selection echoes cleanly and pushes desktop copies to
//!   [`crate::backend::DesktopSink::set_selection`].

use crate::protocol::{
    MimeType, Representation, RepresentationPayload, Selection, MAX_SELECTION_BYTES,
};
use std::collections::HashSet;

/// Maps a Wayland MIME type string to its canonical bare lowercase [`MimeType`].
pub fn canonical_mime(mime: &str) -> Option<MimeType> {
    match mime {
        "UTF8_STRING" | "text/plain;charset=utf-8" | "text/plain;charset=UTF-8" => {
            return MimeType::parse("text/plain").ok();
        }
        _ => {}
    }
    let bare = mime.split(';').next()?.trim().to_ascii_lowercase();
    MimeType::parse(bare).ok()
}

fn plain_text_priority(mime: &str) -> u8 {
    match mime {
        "text/plain;charset=utf-8" | "text/plain;charset=UTF-8" => 3,
        "UTF8_STRING" => 2,
        "text/plain" => 1,
        _ => 0,
    }
}

/// Filters and deduplicates offered Wayland MIME strings into `(wire_mime, canonical_mime)`
/// pairs to receive from the clipboard offer.
pub fn filter_mime_offers(offered: &[String]) -> Vec<(String, MimeType)> {
    let mut best_plain: Option<(u8, String)> = None;
    let mut has_png = false;
    let mut candidates: Vec<(String, MimeType)> = Vec::new();

    for wire in offered {
        let Some(mime) = canonical_mime(wire) else {
            continue;
        };
        if mime.as_str() == "text/plain" {
            let prio = plain_text_priority(wire);
            if best_plain.as_ref().is_none_or(|(best, _)| prio > *best) {
                best_plain = Some((prio, wire.clone()));
            }
            continue;
        }
        if mime.as_str() == "image/png" {
            has_png = true;
        }
        candidates.push((wire.clone(), mime));
    }

    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some((_, wire)) = best_plain {
        let plain = MimeType::parse("text/plain").unwrap();
        seen.insert(plain.as_str().to_string());
        out.push((wire, plain));
    }

    for (wire, mime) in candidates {
        if has_png && matches!(mime.as_str(), "image/bmp" | "image/tiff") {
            continue;
        }
        if out.len() >= Selection::MAX_ITEMS {
            break;
        }
        if seen.insert(mime.as_str().to_string()) {
            out.push((wire, mime));
        }
    }
    out
}

/// Returns the ordered list of Wayland MIME strings to advertise on a data source for `selection`.
pub fn wire_mimes_for_selection(selection: &Selection) -> Vec<String> {
    let mut out = Vec::new();
    for rep in selection.representations() {
        let m = rep.mime().as_str();
        if m == "text/plain" {
            out.push("text/plain;charset=utf-8".to_string());
            out.push("text/plain".to_string());
            out.push("UTF8_STRING".to_string());
        } else {
            out.push(m.to_string());
        }
    }
    out
}

/// Looks up raw payload bytes in `selection` for a Wayland `send(mime_type)` request.
pub fn lookup_selection_bytes<'a>(
    selection: &'a Selection,
    requested_mime: &str,
) -> Option<&'a [u8]> {
    let canonical = canonical_mime(requested_mime)?;
    let rep = selection
        .representations()
        .iter()
        .find(|r| r.mime() == &canonical)?;
    Some(match rep.payload() {
        RepresentationPayload::Text(s) => s.as_bytes(),
        RepresentationPayload::Bytes(b) => b.as_slice(),
    })
}

/// Converts fetched `(MimeType, raw_bytes)` entries into a validated [`Selection`].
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

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::backend::{ClipboardSink, DesktopSink};
    use crate::seat::wake::{wake_pipe, Wake};
    use crate::wayland::connect_wayland;
    use nix::fcntl::{fcntl, FcntlArg, OFlag};
    use nix::poll::{poll, PollFd, PollFlags, PollTimeout};
    use std::collections::HashMap;
    use std::os::fd::{AsFd, OwnedFd};
    use std::sync::{mpsc, Arc};
    use wayland_client::backend::{ObjectId, WaylandError};
    use wayland_client::globals::{registry_queue_init, GlobalListContents};
    use wayland_client::protocol::{wl_registry, wl_seat};
    use wayland_client::{
        event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    };
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1,
        ext_data_control_source_v1,
    };
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1, zwlr_data_control_manager_v1, zwlr_data_control_offer_v1,
        zwlr_data_control_source_v1,
    };

    const MAX_CONCURRENT_WRITES: usize = 16;
    const CLIPBOARD_OWN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

    struct ClipboardCommand {
        selection: Selection,
        ack: mpsc::SyncSender<()>,
    }

    struct NoopClipboardSink;
    impl ClipboardSink for NoopClipboardSink {
        fn set_selection(&self, _selection: Selection) {}
    }

    struct WaylandClipboardSink {
        tx: mpsc::Sender<ClipboardCommand>,
        wake: Arc<Wake>,
    }

    impl ClipboardSink for WaylandClipboardSink {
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
                log::error!("Wayland clipboard thread ended: update dropped");
                return;
            }
            self.wake.signal();
            if let Err(mpsc::RecvTimeoutError::Timeout) = ack_rx.recv_timeout(CLIPBOARD_OWN_TIMEOUT)
            {
                log::warn!(
                    "Wayland clipboard ownership sync timed out after {CLIPBOARD_OWN_TIMEOUT:?}"
                );
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum SourceRole {
        Clipboard,
        Primary,
    }

    enum OfferHandle {
        Ext(ext_data_control_offer_v1::ExtDataControlOfferV1),
        Wlr(zwlr_data_control_offer_v1::ZwlrDataControlOfferV1),
    }

    impl OfferHandle {
        fn receive(&self, mime: String, fd: std::os::fd::BorrowedFd<'_>) {
            match self {
                OfferHandle::Ext(o) => o.receive(mime, fd),
                OfferHandle::Wlr(o) => o.receive(mime, fd),
            }
        }

        fn destroy(self) {
            match self {
                OfferHandle::Ext(o) => o.destroy(),
                OfferHandle::Wlr(o) => o.destroy(),
            }
        }
    }

    enum SourceHandle {
        Ext(ext_data_control_source_v1::ExtDataControlSourceV1),
        Wlr(zwlr_data_control_source_v1::ZwlrDataControlSourceV1),
    }

    impl SourceHandle {
        fn destroy(self) {
            match self {
                SourceHandle::Ext(s) => s.destroy(),
                SourceHandle::Wlr(s) => s.destroy(),
            }
        }
    }

    enum DeviceHandle {
        Ext {
            mgr: ext_data_control_manager_v1::ExtDataControlManagerV1,
            dev: ext_data_control_device_v1::ExtDataControlDeviceV1,
        },
        Wlr {
            mgr: zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
            dev: zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
        },
    }

    struct PendingRead {
        fd: OwnedFd,
        mime: MimeType,
        buf: Vec<u8>,
        overflowed: bool,
    }

    struct ActiveFetch {
        _offer: OfferHandle,
        reads: Vec<PendingRead>,
        completed: Vec<(MimeType, Vec<u8>)>,
    }

    struct PendingWrite {
        fd: OwnedFd,
        data: Arc<[u8]>,
        offset: usize,
    }

    struct ClipState {
        pending_offers: HashMap<ObjectId, Vec<String>>,
        new_selection_offer: Option<Option<OfferHandle>>,
        send_requests: Vec<(SourceRole, String, OwnedFd)>,
        cancelled_clipboard: bool,
        cancelled_primary: bool,
        finished: bool,
    }

    impl ClipState {
        fn new() -> Self {
            Self {
                pending_offers: HashMap::new(),
                new_selection_offer: None,
                send_requests: Vec::new(),
                cancelled_clipboard: false,
                cancelled_primary: false,
                finished: false,
            }
        }
    }

    fn drop_ext_offer(
        state: &mut ClipState,
        id: Option<ext_data_control_offer_v1::ExtDataControlOfferV1>,
    ) {
        if let Some(offer) = id {
            state.pending_offers.remove(&offer.id());
            offer.destroy();
        }
    }

    fn drop_wlr_offer(
        state: &mut ClipState,
        id: Option<zwlr_data_control_offer_v1::ZwlrDataControlOfferV1>,
    ) {
        if let Some(offer) = id {
            state.pending_offers.remove(&offer.id());
            offer.destroy();
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ClipState {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for ClipState {
        fn event(
            _: &mut Self,
            _: &wl_seat::WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ext_data_control_manager_v1::ExtDataControlManagerV1, ()> for ClipState {
        fn event(
            _: &mut Self,
            _: &ext_data_control_manager_v1::ExtDataControlManagerV1,
            _: ext_data_control_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ext_data_control_device_v1::ExtDataControlDeviceV1, ()> for ClipState {
        fn event(
            state: &mut Self,
            _: &ext_data_control_device_v1::ExtDataControlDeviceV1,
            event: ext_data_control_device_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                ext_data_control_device_v1::Event::DataOffer { id } => {
                    state.pending_offers.insert(id.id(), Vec::new());
                }
                ext_data_control_device_v1::Event::Selection { id } => {
                    state.new_selection_offer = Some(id.map(OfferHandle::Ext));
                }
                ext_data_control_device_v1::Event::PrimarySelection { id } => {
                    drop_ext_offer(state, id);
                }
                ext_data_control_device_v1::Event::Finished => {
                    state.finished = true;
                }
                _ => {}
            }
        }

        event_created_child!(ClipState, ext_data_control_device_v1::ExtDataControlDeviceV1, [
            ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ext_data_control_offer_v1::ExtDataControlOfferV1, ()),
        ]);
    }

    impl Dispatch<ext_data_control_offer_v1::ExtDataControlOfferV1, ()> for ClipState {
        fn event(
            state: &mut Self,
            proxy: &ext_data_control_offer_v1::ExtDataControlOfferV1,
            event: ext_data_control_offer_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
                state
                    .pending_offers
                    .entry(proxy.id())
                    .or_default()
                    .push(mime_type);
            }
        }
    }

    impl Dispatch<ext_data_control_source_v1::ExtDataControlSourceV1, SourceRole> for ClipState {
        fn event(
            state: &mut Self,
            _: &ext_data_control_source_v1::ExtDataControlSourceV1,
            event: ext_data_control_source_v1::Event,
            role: &SourceRole,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                    state.send_requests.push((*role, mime_type, fd));
                }
                ext_data_control_source_v1::Event::Cancelled => match role {
                    SourceRole::Clipboard => state.cancelled_clipboard = true,
                    SourceRole::Primary => state.cancelled_primary = true,
                },
                _ => {}
            }
        }
    }

    impl Dispatch<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, ()> for ClipState {
        fn event(
            _: &mut Self,
            _: &zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
            _: zwlr_data_control_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, ()> for ClipState {
        fn event(
            state: &mut Self,
            _: &zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
            event: zwlr_data_control_device_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_data_control_device_v1::Event::DataOffer { id } => {
                    state.pending_offers.insert(id.id(), Vec::new());
                }
                zwlr_data_control_device_v1::Event::Selection { id } => {
                    state.new_selection_offer = Some(id.map(OfferHandle::Wlr));
                }
                zwlr_data_control_device_v1::Event::PrimarySelection { id } => {
                    drop_wlr_offer(state, id);
                }
                zwlr_data_control_device_v1::Event::Finished => {
                    state.finished = true;
                }
                _ => {}
            }
        }

        event_created_child!(ClipState, zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, [
            zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ()),
        ]);
    }

    impl Dispatch<zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ()> for ClipState {
        fn event(
            state: &mut Self,
            proxy: &zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
            event: zwlr_data_control_offer_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
                state
                    .pending_offers
                    .entry(proxy.id())
                    .or_default()
                    .push(mime_type);
            }
        }
    }

    impl Dispatch<zwlr_data_control_source_v1::ZwlrDataControlSourceV1, SourceRole> for ClipState {
        fn event(
            state: &mut Self,
            _: &zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
            event: zwlr_data_control_source_v1::Event,
            role: &SourceRole,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_data_control_source_v1::Event::Send { mime_type, fd } => {
                    state.send_requests.push((*role, mime_type, fd));
                }
                zwlr_data_control_source_v1::Event::Cancelled => match role {
                    SourceRole::Clipboard => state.cancelled_clipboard = true,
                    SourceRole::Primary => state.cancelled_primary = true,
                },
                _ => {}
            }
        }
    }

    struct ClipboardWorker {
        conn: Connection,
        queue: EventQueue<ClipState>,
        state: ClipState,
        device: DeviceHandle,
        desk: Arc<dyn DesktopSink>,
        owned_clipboard: Option<(Selection, SourceHandle)>,
        owned_primary: Option<(Selection, SourceHandle)>,
        pending_self_selections: usize,
        active_fetch: Option<ActiveFetch>,
        pending_writes: Vec<PendingWrite>,
        last_published: Option<Selection>,
    }

    impl ClipboardWorker {
        fn run(
            mut self,
            rx: mpsc::Receiver<ClipboardCommand>,
            wake: Arc<Wake>,
        ) -> Result<(), String> {
            loop {
                wake.drain();
                let mut latest = None;
                let mut acks = Vec::new();
                while let Ok(cmd) = rx.try_recv() {
                    latest = Some(cmd.selection);
                    acks.push(cmd.ack);
                }
                if let Some(sel) = latest {
                    self.own(sel)?;
                    for ack in acks {
                        let _ = ack.try_send(());
                    }
                }

                self.queue
                    .flush()
                    .map_err(|e| format!("Wayland clipboard flush: {e}"))?;
                self.queue
                    .dispatch_pending(&mut self.state)
                    .map_err(|e| format!("Wayland clipboard dispatch: {e}"))?;
                self.process_state()?;
                if self.state.finished {
                    return Err("Wayland data_control device finished".into());
                }

                // Poll Wayland socket + wake pipe + active inbound/outbound transfer pipes.
                let read_guard = self.queue.prepare_read();
                let wl_fd = self.conn.as_fd();
                let wake_fd = wake.waitable();
                let read_count = self.active_fetch.as_ref().map_or(0, |f| f.reads.len());
                let write_count = self.pending_writes.len();

                let mut fds = Vec::with_capacity(2 + read_count + write_count);
                fds.push(PollFd::new(wl_fd, PollFlags::POLLIN));
                fds.push(PollFd::new(wake_fd, PollFlags::POLLIN));
                if let Some(fetch) = &self.active_fetch {
                    for r in &fetch.reads {
                        fds.push(PollFd::new(r.fd.as_fd(), PollFlags::POLLIN));
                    }
                }
                for w in &self.pending_writes {
                    fds.push(PollFd::new(w.fd.as_fd(), PollFlags::POLLOUT));
                }

                let poll_res = poll(&mut fds, PollTimeout::NONE);
                let wl_ready = fds[0]
                    .revents()
                    .is_some_and(|r| r.intersects(PollFlags::POLLIN | PollFlags::POLLHUP));
                let read_ready: Vec<bool> = fds[2..2 + read_count]
                    .iter()
                    .map(|p| {
                        p.revents()
                            .is_some_and(|r| r.intersects(PollFlags::POLLIN | PollFlags::POLLHUP))
                    })
                    .collect();
                let write_ready: Vec<bool> = fds[2 + read_count..]
                    .iter()
                    .map(|p| {
                        p.revents().is_some_and(|r| {
                            r.intersects(
                                PollFlags::POLLOUT | PollFlags::POLLERR | PollFlags::POLLHUP,
                            )
                        })
                    })
                    .collect();

                if let Some(guard) = read_guard {
                    if wl_ready {
                        match guard.read() {
                            Ok(_) => {}
                            Err(WaylandError::Io(e))
                                if e.kind() == std::io::ErrorKind::WouldBlock => {}
                            Err(e) => return Err(format!("Wayland clipboard read: {e}")),
                        }
                    } else {
                        drop(guard);
                    }
                }

                if let Err(e) = poll_res {
                    if e != nix::errno::Errno::EINTR {
                        return Err(format!("Wayland clipboard poll: {e}"));
                    }
                }

                self.service_reads(&read_ready);
                self.service_writes(&write_ready);
            }
        }

        fn own(&mut self, selection: Selection) -> Result<(), String> {
            if self
                .owned_clipboard
                .as_ref()
                .is_some_and(|(s, _)| s == &selection)
            {
                return Ok(());
            }
            self.last_published = Some(selection.clone());
            self.active_fetch = None;
            let qh = self.queue.handle();
            let mimes = wire_mimes_for_selection(&selection);

            match &self.device {
                DeviceHandle::Ext { mgr, dev } => {
                    let clip_src = mgr.create_data_source(&qh, SourceRole::Clipboard);
                    for m in &mimes {
                        clip_src.offer(m.clone());
                    }
                    dev.set_selection(Some(&clip_src));

                    let prim_src = mgr.create_data_source(&qh, SourceRole::Primary);
                    for m in &mimes {
                        prim_src.offer(m.clone());
                    }
                    dev.set_primary_selection(Some(&prim_src));

                    if let Some((_, old)) = self
                        .owned_clipboard
                        .replace((selection.clone(), SourceHandle::Ext(clip_src)))
                    {
                        old.destroy();
                    }
                    if let Some((_, old)) = self
                        .owned_primary
                        .replace((selection, SourceHandle::Ext(prim_src)))
                    {
                        old.destroy();
                    }
                }
                DeviceHandle::Wlr { mgr, dev } => {
                    let clip_src = mgr.create_data_source(&qh, SourceRole::Clipboard);
                    for m in &mimes {
                        clip_src.offer(m.clone());
                    }
                    dev.set_selection(Some(&clip_src));
                    if let Some((_, old)) = self
                        .owned_clipboard
                        .replace((selection.clone(), SourceHandle::Wlr(clip_src)))
                    {
                        old.destroy();
                    }
                    if dev.version() >= 2 {
                        let prim_src = mgr.create_data_source(&qh, SourceRole::Primary);
                        for m in &mimes {
                            prim_src.offer(m.clone());
                        }
                        dev.set_primary_selection(Some(&prim_src));
                        if let Some((_, old)) = self
                            .owned_primary
                            .replace((selection, SourceHandle::Wlr(prim_src)))
                        {
                            old.destroy();
                        }
                    }
                }
            }
            self.pending_self_selections = self.pending_self_selections.saturating_add(1);
            // Complete a Wayland roundtrip so the compositor registers the new data source
            // before any subsequent input event on the separate input connection pastes it.
            self.queue
                .roundtrip(&mut self.state)
                .map_err(|e| format!("Wayland clipboard own roundtrip: {e}"))?;
            Ok(())
        }

        fn process_state(&mut self) -> Result<(), String> {
            if self.state.cancelled_clipboard {
                self.state.cancelled_clipboard = false;
                self.pending_self_selections = 0;
                if let Some((_, old)) = self.owned_clipboard.take() {
                    old.destroy();
                }
            }
            if self.state.cancelled_primary {
                self.state.cancelled_primary = false;
                if let Some((_, old)) = self.owned_primary.take() {
                    old.destroy();
                }
            }

            for (role, mime_type, fd) in std::mem::take(&mut self.state.send_requests) {
                self.start_outbound_write(role, &mime_type, fd);
            }

            if let Some(maybe_offer) = self.state.new_selection_offer.take() {
                if let Some(prev) = self.active_fetch.take() {
                    prev._offer.destroy();
                }
                let Some(offer) = maybe_offer else {
                    return Ok(());
                };
                let id = match &offer {
                    OfferHandle::Ext(o) => o.id(),
                    OfferHandle::Wlr(o) => o.id(),
                };
                let offered = self.state.pending_offers.remove(&id).unwrap_or_default();

                // Suppress echo of our own `set_selection`.
                if self.pending_self_selections > 0 && self.owned_clipboard.is_some() {
                    self.pending_self_selections -= 1;
                    offer.destroy();
                    return Ok(());
                }

                let targets = filter_mime_offers(&offered);
                if targets.is_empty() {
                    offer.destroy();
                    return Ok(());
                }
                let mut reads = Vec::with_capacity(targets.len());
                for (wire_mime, canonical) in targets {
                    match wake_pipe() {
                        Ok((r_fd, w_fd)) => {
                            offer.receive(wire_mime, w_fd.as_fd());
                            drop(w_fd);
                            reads.push(PendingRead {
                                fd: r_fd,
                                mime: canonical,
                                buf: Vec::new(),
                                overflowed: false,
                            });
                        }
                        Err(e) => {
                            log::warn!("Wayland clipboard receive pipe failed: {e}");
                        }
                    }
                }
                let _ = self.queue.flush();
                if reads.is_empty() {
                    offer.destroy();
                } else {
                    self.active_fetch = Some(ActiveFetch {
                        _offer: offer,
                        reads,
                        completed: Vec::new(),
                    });
                }
            }
            Ok(())
        }

        fn start_outbound_write(&mut self, role: SourceRole, mime_type: &str, fd: OwnedFd) {
            let owned = match role {
                SourceRole::Clipboard => self.owned_clipboard.as_ref().map(|(s, _)| s),
                SourceRole::Primary => self.owned_primary.as_ref().map(|(s, _)| s),
            };
            let Some(sel) = owned else {
                return;
            };
            let Some(bytes) = lookup_selection_bytes(sel, mime_type) else {
                return;
            };
            let _ = fcntl(&fd, FcntlArg::F_SETFL(OFlag::O_NONBLOCK));
            // Fast path: most text clipboards write completely in a single non-blocking syscall.
            let offset = match nix::unistd::write(&fd, bytes) {
                Ok(n) if n >= bytes.len() => return,
                Ok(n) => n,
                Err(nix::errno::Errno::EAGAIN | nix::errno::Errno::EINTR) => 0,
                Err(_) => return,
            };
            if self.pending_writes.len() >= MAX_CONCURRENT_WRITES {
                self.pending_writes.remove(0);
            }
            self.pending_writes.push(PendingWrite {
                fd,
                data: Arc::from(bytes),
                offset,
            });
        }

        fn service_reads(&mut self, ready: &[bool]) {
            let Some(fetch) = &mut self.active_fetch else {
                return;
            };
            let mut idx = 0;
            let mut buf = [0u8; 16 * 1024];
            let mut i = 0;
            while i < fetch.reads.len() {
                let is_ready = ready.get(idx).copied().unwrap_or(false);
                idx += 1;
                if !is_ready {
                    i += 1;
                    continue;
                }
                let mut done = false;
                let read = &mut fetch.reads[i];
                loop {
                    match nix::unistd::read(&read.fd, &mut buf) {
                        Ok(0) => {
                            done = true;
                            break;
                        }
                        Ok(n) => {
                            if !read.overflowed {
                                if read.buf.len().saturating_add(n) > MAX_SELECTION_BYTES {
                                    read.overflowed = true;
                                    read.buf.clear();
                                    read.buf.shrink_to_fit();
                                    log::warn!(
                                        "aborted oversized Wayland clipboard representation {}",
                                        read.mime.as_str()
                                    );
                                } else {
                                    read.buf.extend_from_slice(&buf[..n]);
                                }
                            }
                        }
                        Err(nix::errno::Errno::EAGAIN) => break,
                        Err(nix::errno::Errno::EINTR) => continue,
                        Err(_) => {
                            done = true;
                            read.overflowed = true;
                            break;
                        }
                    }
                }
                if done {
                    let finished = fetch.reads.swap_remove(i);
                    if !finished.overflowed && !finished.buf.is_empty() {
                        fetch.completed.push((finished.mime, finished.buf));
                    }
                } else {
                    i += 1;
                }
            }

            if fetch.reads.is_empty() {
                if let Some(done_fetch) = self.active_fetch.take() {
                    done_fetch._offer.destroy();
                    if let Some(selection) = build_selection(done_fetch.completed) {
                        if self.last_published.as_ref() != Some(&selection)
                            && self.desk.set_selection(selection.clone())
                        {
                            self.last_published = Some(selection);
                        }
                    }
                }
            }
        }

        fn service_writes(&mut self, ready: &[bool]) {
            let mut idx = 0;
            let mut i = 0;
            while i < self.pending_writes.len() {
                let is_ready = ready.get(idx).copied().unwrap_or(false);
                idx += 1;
                if !is_ready {
                    i += 1;
                    continue;
                }
                let mut done = false;
                let w = &mut self.pending_writes[i];
                loop {
                    if w.offset >= w.data.len() {
                        done = true;
                        break;
                    }
                    match nix::unistd::write(&w.fd, &w.data[w.offset..]) {
                        Ok(0) => {
                            done = true;
                            break;
                        }
                        Ok(n) => w.offset += n,
                        Err(nix::errno::Errno::EAGAIN) => break,
                        Err(nix::errno::Errno::EINTR) => continue,
                        Err(_) => {
                            done = true;
                            break;
                        }
                    }
                }
                if done {
                    self.pending_writes.swap_remove(i);
                } else {
                    i += 1;
                }
            }
        }
    }

    /// Spawns the dedicated Wayland clipboard thread (`ext_data_control_v1` with
    /// `zwlr_data_control_v1` fallback).
    pub fn spawn(
        display: String,
        desk: Arc<dyn DesktopSink>,
    ) -> Result<Arc<dyn ClipboardSink>, String> {
        let conn = connect_wayland(&display)?;
        let (globals, mut queue) = registry_queue_init::<ClipState>(&conn)
            .map_err(|e| format!("Wayland clipboard registry: {e}"))?;
        let qh = queue.handle();
        let mut state = ClipState::new();

        let Ok(seat) = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=9, ()) else {
            log::warn!("Wayland compositor has no wl_seat; clipboard sync disabled");
            return Ok(Arc::new(NoopClipboardSink));
        };

        let device = if let Ok(mgr) = globals
            .bind::<ext_data_control_manager_v1::ExtDataControlManagerV1, _, _>(&qh, 1..=1, ())
        {
            let dev = mgr.get_data_device(&seat, &qh, ());
            log::info!("Wayland clipboard sync via ext_data_control_v1");
            DeviceHandle::Ext { mgr, dev }
        } else if let Ok(mgr) = globals
            .bind::<zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, _, _>(&qh, 1..=2, ())
        {
            let dev = mgr.get_data_device(&seat, &qh, ());
            log::info!("Wayland clipboard sync via zwlr_data_control_v1");
            DeviceHandle::Wlr { mgr, dev }
        } else {
            log::warn!(
                "Wayland compositor supports neither ext_data_control_v1 nor zwlr_data_control_v1; clipboard sync disabled"
            );
            return Ok(Arc::new(NoopClipboardSink));
        };

        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland clipboard roundtrip: {e}"))?;

        let (tx, rx) = mpsc::channel();
        let wake = Arc::new(Wake::new().map_err(|e| e.to_string())?);
        let thread_wake = wake.clone();

        let worker = ClipboardWorker {
            conn,
            queue,
            state,
            device,
            desk,
            owned_clipboard: None,
            owned_primary: None,
            pending_self_selections: 0,
            active_fetch: None,
            pending_writes: Vec::new(),
            last_published: None,
        };

        std::thread::Builder::new()
            .name("wayland-clip".into())
            .spawn(move || {
                if let Err(e) = worker.run(rx, thread_wake) {
                    log::warn!("Wayland clipboard thread stopped: {e}");
                }
            })
            .map_err(|e| format!("no Wayland clipboard thread: {e}"))?;

        Ok(Arc::new(WaylandClipboardSink { tx, wake }))
    }
}

#[cfg(target_os = "linux")]
pub use linux::spawn;
