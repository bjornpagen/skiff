//! Dedicated X11 desktop thread for cursor updates and asynchronous two-way MIME `CLIPBOARD`
//! sync (with full outbound & inbound ICCCM `INCR` transfers).
//!
//! Uses its **own** [`crate::seat::Wake`] instance and implements [`ClipboardSink`]
//! asynchronously so viewer clipboard pushes never stall input injection.

use super::clipboard::x11_owner::{answer_request, AnswerOutcome, Atoms};
use super::clipboard::{
    build_selection, filter_targets, InboundIncrState, OutboundIncrTransfer, OwnedSelections,
    SelectionSlot, MAX_CONCURRENT_OUTBOUND_INCR,
};
use super::connection::{said, AtomCache};
use super::cursor::publish_cursor;
use super::X11Error;
use crate::backend::BackendError;
use crate::backend::{
    sanitize_origin_title, x11_matches_delivery_requestor, ClipboardSink, DeliveryOutcome,
    DesktopSink, ResolvedWindow, WindowResolver,
};
use crate::protocol::{MimeType, Selection, MAX_SELECTION_BYTES};
use crate::seat::Wake;
use nix::poll::{poll, PollFd, PollFlags, PollTimeout};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::os::fd::AsFd;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, AtomEnum, ConnectionExt as _, EventMask, PropMode, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Upper bound waiting for the X11 desktop thread to claim `CLIPBOARD` + `PRIMARY` ownership
/// and complete an X11 server round-trip so an immediately following paste keystroke or middle-click
/// cannot race ahead on the separate `input` X11 connection and paste the previous selection.
const CLIPBOARD_OWN_TIMEOUT: Duration = Duration::from_millis(250);

enum ClipboardCommand {
    SetSelection {
        selection: Selection,
        ack: mpsc::SyncSender<()>,
    },
    ArmDelivery {
        selection: Selection,
        expected_client: Option<u32>,
        armed_ack: mpsc::SyncSender<()>,
        consumed_tx: mpsc::SyncSender<DeliveryOutcome>,
    },
    ResolveWindow {
        raw_id: u64,
        reply: mpsc::SyncSender<Option<ResolvedWindow>>,
    },
}

/// [`ClipboardSink`] forwarding viewer selections to the dedicated X11 desktop thread and
/// synchronizing X11 ownership establishment before returning to the control reader.
struct X11ClipboardSink {
    tx: mpsc::Sender<ClipboardCommand>,
    wake: Arc<Wake>,
}

impl ClipboardSink for X11ClipboardSink {
    fn set_selection(&self, selection: Selection) {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(ClipboardCommand::SetSelection {
                selection,
                ack: ack_tx,
            })
            .is_err()
        {
            log::error!("X11 desktop thread ended: clipboard update dropped");
            return;
        }
        self.wake.signal();
        if let Err(mpsc::RecvTimeoutError::Timeout) = ack_rx.recv_timeout(CLIPBOARD_OWN_TIMEOUT) {
            log::warn!("X11 clipboard ownership sync timed out after {CLIPBOARD_OWN_TIMEOUT:?}");
        }
    }
}

/// Handle allowing the X11 input injector to arm a `CLIPBOARD`-only selection on the desktop
/// thread and observe when the focused window finishes consuming the payload.
#[derive(Clone)]
pub(crate) struct X11DeliveryBridge {
    tx: mpsc::Sender<ClipboardCommand>,
    wake: Arc<Wake>,
}

impl X11DeliveryBridge {
    pub(crate) fn arm_delivery(
        &self,
        selection: Selection,
        expected_client: Option<u32>,
    ) -> Option<mpsc::Receiver<DeliveryOutcome>> {
        let (armed_tx, armed_rx) = mpsc::sync_channel(1);
        let (consumed_tx, consumed_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(ClipboardCommand::ArmDelivery {
                selection,
                expected_client,
                armed_ack: armed_tx,
                consumed_tx,
            })
            .is_err()
        {
            log::error!("X11 desktop thread ended: delivery arm dropped");
            return None;
        }
        self.wake.signal();
        match armed_rx.recv_timeout(CLIPBOARD_OWN_TIMEOUT) {
            Ok(()) => Some(consumed_rx),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                log::warn!("X11 delivery clipboard arm timed out after {CLIPBOARD_OWN_TIMEOUT:?}");
                None
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                log::error!("X11 desktop thread ended while arming delivery");
                None
            }
        }
    }
}

/// [`WindowResolver`] querying the dedicated X11 desktop thread (strictly acyclic
/// `query -> desktop`, bounded timeout) to verify window existence and read its title.
struct X11WindowResolver {
    tx: mpsc::Sender<ClipboardCommand>,
    wake: Arc<Wake>,
}

impl WindowResolver for X11WindowResolver {
    fn resolve_origin(&self, raw_window_id: u64) -> Option<ResolvedWindow> {
        if raw_window_id == 0 || u32::try_from(raw_window_id).is_err() {
            return None;
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(ClipboardCommand::ResolveWindow {
                raw_id: raw_window_id,
                reply: reply_tx,
            })
            .is_err()
        {
            log::error!("X11 desktop thread ended: window resolution dropped");
            return None;
        }
        self.wake.signal();
        match reply_rx.recv_timeout(CLIPBOARD_OWN_TIMEOUT) {
            Ok(resolved) => resolved,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                log::warn!(
                    "X11 window resolution for 0x{raw_window_id:x} timed out after {CLIPBOARD_OWN_TIMEOUT:?}"
                );
                None
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                log::error!("X11 desktop thread ended while resolving window 0x{raw_window_id:x}");
                None
            }
        }
    }
}

/// Handles exposed by the dedicated X11 desktop thread.
pub(crate) struct X11DesktopHandles {
    pub clipboard: Arc<dyn ClipboardSink>,
    pub delivery: X11DeliveryBridge,
    pub windows: Arc<dyn WindowResolver>,
}

/// Spawns the X11 desktop thread (cursor tracking + async two-way MIME clipboard sync +
/// verified window origin resolution).
pub fn spawn(
    display: String,
    desk: Arc<dyn DesktopSink>,
) -> Result<X11DesktopHandles, BackendError> {
    let (conn, n) = RustConnection::connect(Some(&display)).map_err(X11Error::from)?;
    let root = conn.setup().roots[n].root;
    conn.xfixes_query_version(5, 0)
        .map_err(X11Error::from)?
        .reply()
        .map_err(X11Error::from)?;
    let win = conn.generate_id().map_err(X11Error::from)?;
    conn.create_window(
        0,
        win,
        root,
        -10,
        -10,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &xproto::CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .map_err(X11Error::from)?;
    let atoms = Atoms::intern(&conn)?;
    conn.xfixes_select_cursor_input(root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)
        .map_err(X11Error::from)?;
    conn.xfixes_hide_cursor(root).map_err(X11Error::from)?;
    conn.xfixes_select_selection_input(
        root,
        atoms.clipboard,
        xfixes::SelectionEventMask::SET_SELECTION_OWNER,
    )
    .map_err(X11Error::from)?;
    conn.flush().map_err(X11Error::from)?;

    let (tx, rx) = mpsc::channel();
    let wake = Arc::new(Wake::new().map_err(X11Error::DesktopWake)?);
    let thread_wake = wake.clone();
    let desktop = Desktop {
        conn,
        win,
        atoms,
        desk,
        owned: OwnedSelections::new(),
        atoms_cache: AtomCache::new(),
        fetch: ClipFetch::Idle,
        outbound_incrs: HashMap::new(),
        last_published: None,
        pending_delivery: None,
    };

    std::thread::Builder::new()
        .name("desktop".into())
        .spawn(move || {
            if let Err(e) = desktop.run(&rx, &thread_wake) {
                log::error!("desktop X connection: {e}");
                crate::logging::exit(1);
            }
        })
        .map_err(|source| BackendError::Spawn {
            name: "desktop",
            source,
        })?;

    let delivery = X11DeliveryBridge {
        tx: tx.clone(),
        wake: wake.clone(),
    };
    let windows: Arc<dyn WindowResolver> = Arc::new(X11WindowResolver {
        tx: tx.clone(),
        wake: wake.clone(),
    });
    Ok(X11DesktopHandles {
        clipboard: Arc::new(X11ClipboardSink { tx, wake }),
        delivery,
        windows,
    })
}

enum TransferMode {
    Direct,
    Incr(InboundIncrState),
}

enum ClipFetch {
    Idle,
    AwaitingTargets,
    Fetching {
        active_atom: u32,
        active: MimeType,
        mode: TransferMode,
        pending: VecDeque<(u32, MimeType)>,
        fetched: Vec<(MimeType, Vec<u8>)>,
    },
}

struct PendingDelivery {
    tx: mpsc::SyncSender<DeliveryOutcome>,
    expected_client: Option<u32>,
}

struct Desktop {
    conn: RustConnection,
    win: u32,
    atoms: Atoms,
    desk: Arc<dyn DesktopSink>,
    owned: OwnedSelections,
    atoms_cache: AtomCache,
    fetch: ClipFetch,
    outbound_incrs: HashMap<(u32, u32), OutboundIncrTransfer>,
    last_published: Option<Selection>,
    pending_delivery: Option<PendingDelivery>,
}

impl Desktop {
    fn supersede_pending_delivery(&mut self) {
        if let Some(pending) = self.pending_delivery.take() {
            let _ = pending.tx.try_send(DeliveryOutcome::Superseded);
        }
    }

    fn run(
        mut self,
        rx: &mpsc::Receiver<ClipboardCommand>,
        wake: &Wake,
    ) -> Result<(), ConnectionError> {
        publish_cursor(&self.conn, self.desk.as_ref())?;
        loop {
            wake.drain();
            // Coalesce bursts of viewer clipboard pushes so only the latest takes ownership,
            // while preserving strict FIFO order with `ArmDelivery` commands.
            let mut pending_set: Option<(Selection, Vec<mpsc::SyncSender<()>>)> = None;
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    ClipboardCommand::SetSelection { selection, ack } => match &mut pending_set {
                        Some((latest, acks)) => {
                            *latest = selection;
                            acks.push(ack);
                        }
                        None => {
                            pending_set = Some((selection, vec![ack]));
                        }
                    },
                    ClipboardCommand::ArmDelivery {
                        selection,
                        expected_client,
                        armed_ack,
                        consumed_tx,
                    } => {
                        if let Some((sel, acks)) = pending_set.take() {
                            self.own(sel)?;
                            for ack in acks {
                                let _ = ack.try_send(());
                            }
                        }
                        self.own_for_deliver(selection, expected_client, consumed_tx)?;
                        let _ = armed_ack.try_send(());
                    }
                    ClipboardCommand::ResolveWindow { raw_id, reply } => {
                        let resolved = self.resolve_window(raw_id)?;
                        let _ = reply.try_send(resolved);
                    }
                }
            }
            if let Some((selection, acks)) = pending_set {
                self.own(selection)?;
                for ack in acks {
                    let _ = ack.try_send(());
                }
            }
            let Some(ev) = self.conn.poll_for_event()? else {
                let mut fds = [
                    PollFd::new(self.conn.stream().as_fd(), PollFlags::POLLIN),
                    PollFd::new(wake.waitable(), PollFlags::POLLIN),
                ];
                match poll(&mut fds, PollTimeout::NONE) {
                    Ok(_) | Err(nix::errno::Errno::EINTR) => {}
                    Err(e) => return Err(ConnectionError::IoError(e.into())),
                }
                continue;
            };
            self.handle_event(ev)?;
        }
    }

    fn own(&mut self, selection: Selection) -> Result<(), ConnectionError> {
        // On viewer reconnect with an unchanged local clipboard, avoid claiming PRIMARY if we
        // already own X11 CLIPBOARD with the identical Selection (preserves Linux highlight).
        let already_owning_same = self.owned.holds_clipboard(&selection)
            && said(self.conn.get_selection_owner(self.atoms.clipboard)?.reply())
                .is_some_and(|r| r.owner == self.win);
        if already_owning_same {
            return Ok(());
        }
        log::debug!(
            "X11 clipboard own: {} item(s), {} bytes",
            selection.representations().len(),
            selection.total_bytes()
        );
        self.supersede_pending_delivery();
        self.last_published = Some(selection.clone());
        self.owned.set_both(selection);
        self.fetch = ClipFetch::Idle;
        self.conn
            .set_selection_owner(self.win, self.atoms.clipboard, x11rb::CURRENT_TIME)?;
        self.conn
            .set_selection_owner(self.win, self.atoms.primary, x11rb::CURRENT_TIME)?;
        // Complete an X11 round-trip so the server is guaranteed to have processed both
        // SetSelectionOwner requests before any subsequent input event on the separate
        // `input` X11 connection can inject Ctrl+V / middle-click.
        let _ = said(self.conn.get_input_focus()?.reply());
        Ok(())
    }

    fn own_for_deliver(
        &mut self,
        selection: Selection,
        expected_client: Option<u32>,
        consumed_tx: mpsc::SyncSender<DeliveryOutcome>,
    ) -> Result<(), ConnectionError> {
        log::debug!(
            "X11 delivery arm: {} item(s), {} bytes, expected_client={expected_client:#x?}",
            selection.representations().len(),
            selection.total_bytes()
        );
        self.supersede_pending_delivery();
        self.pending_delivery = Some(PendingDelivery {
            tx: consumed_tx,
            expected_client,
        });
        self.last_published = Some(selection.clone());
        self.owned.set_clipboard_only(selection);
        self.fetch = ClipFetch::Idle;
        self.conn
            .set_selection_owner(self.win, self.atoms.clipboard, x11rb::CURRENT_TIME)?;
        // Complete an X11 round-trip so the server is guaranteed to have processed
        // SetSelectionOwner before the `input` X11 connection injects the paste chord.
        let _ = said(self.conn.get_input_focus()?.reply());
        Ok(())
    }

    fn read_window_title(&self, wid: u32) -> Result<Option<String>, ConnectionError> {
        let net_title = reply_or_none(
            self.conn
                .get_property(false, wid, self.atoms.net_wm_name, AtomEnum::ANY, 0, 256)?
                .reply(),
        )?
        .and_then(|reply| {
            std::str::from_utf8(&reply.value)
                .ok()
                .and_then(sanitize_origin_title)
        });
        if net_title.is_some() {
            return Ok(net_title);
        }
        let Some(reply) = reply_or_none(
            self.conn
                .get_property(false, wid, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 256)?
                .reply(),
        )?
        else {
            return Ok(None);
        };
        if reply.value.is_empty() {
            return Ok(None);
        }
        let raw = match std::str::from_utf8(&reply.value) {
            Ok(s) => Cow::Borrowed(s),
            Err(_) => Cow::Owned(reply.value.iter().map(|&b| char::from(b)).collect()),
        };
        Ok(sanitize_origin_title(&raw))
    }

    fn resolve_window(&self, raw_id: u64) -> Result<Option<ResolvedWindow>, ConnectionError> {
        let Ok(wid) = u32::try_from(raw_id) else {
            return Ok(None);
        };
        if wid == x11rb::NONE {
            return Ok(None);
        }
        if reply_or_none(self.conn.get_window_attributes(wid)?.reply())?.is_none() {
            log::debug!("X11 window 0x{wid:x} does not exist on this display");
            return Ok(None);
        }
        let title = self.read_window_title(wid)?;
        Ok(Some(ResolvedWindow {
            native_id: u64::from(wid),
            title,
        }))
    }

    fn handle_event(&mut self, ev: Event) -> Result<(), ConnectionError> {
        if let Event::XfixesCursorNotify(_) = ev {
            publish_cursor(&self.conn, self.desk.as_ref())?;
        } else if let Event::XfixesSelectionNotify(e) = ev {
            if e.owner != self.win && e.owner != x11rb::NONE {
                self.fetch = ClipFetch::AwaitingTargets;
                self.conn.convert_selection(
                    self.win,
                    self.atoms.clipboard,
                    self.atoms.targets,
                    self.atoms.prop,
                    x11rb::CURRENT_TIME,
                )?;
                self.conn.flush()?;
            }
        } else if let Event::SelectionNotify(e) = ev {
            self.on_selection_notify(e)?;
        } else if let Event::PropertyNotify(e) = ev {
            if e.window == self.win
                && e.atom == self.atoms.prop
                && e.state == xproto::Property::NEW_VALUE
            {
                self.on_incr_chunk()?;
            } else if e.state == xproto::Property::DELETE {
                self.on_outbound_incr_delete(e.window, e.atom)?;
            }
        } else if let Event::DestroyNotify(e) = ev {
            self.outbound_incrs.retain(|&(win, _), _| win != e.window);
        } else if let Event::SelectionRequest(e) = ev {
            self.on_selection_request(e)?;
        } else if let Event::SelectionClear(e) = ev {
            if let Some(slot) = self.atoms.slot_for(e.selection) {
                // Ignore stale SelectionClear events queued before our most recent SetSelectionOwner.
                let still_ours = said(self.conn.get_selection_owner(e.selection)?.reply())
                    .is_some_and(|r| r.owner == self.win);
                if !still_ours {
                    self.owned.clear(slot);
                    if slot == SelectionSlot::Clipboard {
                        self.supersede_pending_delivery();
                    }
                }
            }
        }
        Ok(())
    }

    fn on_selection_notify(
        &mut self,
        e: xproto::SelectionNotifyEvent,
    ) -> Result<(), ConnectionError> {
        if e.selection != self.atoms.clipboard {
            return Ok(());
        }

        if e.target == self.atoms.targets {
            if !matches!(self.fetch, ClipFetch::AwaitingTargets) {
                if e.property != x11rb::NONE {
                    let _ = self.conn.delete_property(self.win, e.property);
                }
                return Ok(());
            }
            if e.property == x11rb::NONE {
                self.fetch = ClipFetch::Idle;
                return Ok(());
            }
            let reply = self
                .conn
                .get_property(true, self.win, e.property, AtomEnum::ANY, 0, u32::MAX / 4)?
                .reply();
            let Some(r) = said(reply) else {
                self.fetch = ClipFetch::Idle;
                return Ok(());
            };
            let offered: Vec<(u32, String)> = r
                .value32()
                .map(|it| {
                    it.filter_map(|atom| self.atoms_cache.name(&self.conn, atom).map(|n| (atom, n)))
                        .collect()
                })
                .unwrap_or_default();
            self.advance_fetch(filter_targets(&offered).into(), Vec::new())?;
            self.conn.flush()?;
            return Ok(());
        }

        // Verify `e.target` strictly matches the currently awaited target atom so stale
        // notifications from an earlier aborted fetch never corrupt our state machine.
        let target_matches = matches!(
            self.fetch,
            ClipFetch::Fetching { active_atom, .. } if active_atom == e.target
        );
        if !target_matches {
            if e.property != x11rb::NONE {
                let _ = self.conn.delete_property(self.win, e.property);
                self.conn.flush()?;
            }
            return Ok(());
        }

        if e.property == x11rb::NONE {
            if let ClipFetch::Fetching {
                pending, fetched, ..
            } = std::mem::replace(&mut self.fetch, ClipFetch::Idle)
            {
                self.advance_fetch(pending, fetched)?;
            }
            self.conn.flush()?;
            return Ok(());
        }

        let reply = self
            .conn
            .get_property(true, self.win, e.property, AtomEnum::ANY, 0, u32::MAX / 4)?
            .reply();
        let Some(r) = said(reply) else {
            if let ClipFetch::Fetching {
                pending, fetched, ..
            } = std::mem::replace(&mut self.fetch, ClipFetch::Idle)
            {
                self.advance_fetch(pending, fetched)?;
            }
            self.conn.flush()?;
            return Ok(());
        };

        if r.type_ == self.atoms.incr {
            if let ClipFetch::Fetching { mode, .. } = &mut self.fetch {
                *mode = TransferMode::Incr(InboundIncrState::new());
            }
        } else if let ClipFetch::Fetching {
            active,
            pending,
            mut fetched,
            ..
        } = std::mem::replace(&mut self.fetch, ClipFetch::Idle)
        {
            if r.value.len() <= MAX_SELECTION_BYTES {
                fetched.push((active, r.value));
            } else {
                log::warn!(
                    "dropping X11 clipboard representation {} ({} bytes > {MAX_SELECTION_BYTES})",
                    active.as_str(),
                    r.value.len()
                );
            }
            self.advance_fetch(pending, fetched)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn on_incr_chunk(&mut self) -> Result<(), ConnectionError> {
        if !matches!(
            self.fetch,
            ClipFetch::Fetching {
                mode: TransferMode::Incr(_),
                ..
            }
        ) {
            return Ok(());
        }
        let reply = self
            .conn
            .get_property(
                true,
                self.win,
                self.atoms.prop,
                AtomEnum::ANY,
                0,
                u32::MAX / 4,
            )?
            .reply();
        if let Some(r) = said(reply) {
            if r.value.is_empty() {
                if let ClipFetch::Fetching {
                    active,
                    mode: TransferMode::Incr(state),
                    pending,
                    mut fetched,
                    ..
                } = std::mem::replace(&mut self.fetch, ClipFetch::Idle)
                {
                    if let Some(data) = state.finish() {
                        fetched.push((active, data));
                    } else {
                        log::warn!(
                            "aborted oversized X11 INCR clipboard representation {}",
                            active.as_str()
                        );
                    }
                    self.advance_fetch(pending, fetched)?;
                }
            } else if let ClipFetch::Fetching {
                mode: TransferMode::Incr(state),
                ..
            } = &mut self.fetch
            {
                state.push_chunk(&r.value);
            }
        }
        self.conn.flush()?;
        Ok(())
    }

    fn on_outbound_incr_delete(
        &mut self,
        requestor: u32,
        prop: u32,
    ) -> Result<(), ConnectionError> {
        let key = (requestor, prop);
        let Some(transfer) = self.outbound_incrs.get_mut(&key) else {
            return Ok(());
        };
        let target = transfer.target;
        let completed = match transfer.next_chunk() {
            Some(chunk) => {
                if let Err(e) =
                    self.conn
                        .change_property8(PropMode::REPLACE, requestor, prop, target, chunk)
                {
                    self.outbound_incrs.remove(&key);
                    return Err(e);
                }
                None
            }
            None => {
                // Send zero-length terminator completing the ICCCM INCR transfer.
                let wrote_term = self
                    .conn
                    .change_property8(PropMode::REPLACE, requestor, prop, target, &[])
                    .is_ok();
                let removed = self.outbound_incrs.remove(&key);
                if wrote_term {
                    removed.and_then(|tr| tr.on_complete)
                } else {
                    None
                }
            }
        };
        self.conn.flush()?;
        if let Some(tx) = completed {
            let _ = tx.try_send(DeliveryOutcome::Consumed);
        }
        Ok(())
    }

    fn advance_fetch(
        &mut self,
        mut pending: VecDeque<(u32, MimeType)>,
        fetched: Vec<(MimeType, Vec<u8>)>,
    ) -> Result<(), ConnectionError> {
        if let Some((atom, mime)) = pending.pop_front() {
            self.fetch = ClipFetch::Fetching {
                active_atom: atom,
                active: mime,
                mode: TransferMode::Direct,
                pending,
                fetched,
            };
            self.conn.convert_selection(
                self.win,
                self.atoms.clipboard,
                atom,
                self.atoms.prop,
                x11rb::CURRENT_TIME,
            )?;
            return Ok(());
        }
        self.fetch = ClipFetch::Idle;
        if let Some(selection) = build_selection(fetched) {
            if self.last_published.as_ref() != Some(&selection)
                && self.desk.set_selection(selection.clone())
            {
                self.last_published = Some(selection);
            }
        }
        Ok(())
    }

    fn on_selection_request(
        &mut self,
        e: xproto::SelectionRequestEvent,
    ) -> Result<(), ConnectionError> {
        // Evict stale outbound INCR transfers before starting a new one.
        let now = Instant::now();
        self.outbound_incrs.retain(|_, tr| !tr.is_expired(now));

        let prop = std::num::NonZeroU32::new(e.property).map_or(e.target, |p| p.get());
        let outcome = match self
            .atoms
            .slot_for(e.selection)
            .and_then(|slot| self.owned.get(slot))
        {
            Some(sel) => answer_request(
                &self.conn,
                self.win,
                &self.atoms,
                sel,
                &e,
                prop,
                &mut self.atoms_cache,
            )?,
            None => AnswerOutcome::Refused,
        };
        let is_clipboard_payload =
            e.selection == self.atoms.clipboard && e.target != self.atoms.targets;
        let is_matching_consumer = if is_clipboard_payload {
            if let Some(pending) = self.pending_delivery.as_ref() {
                let id_mask = self.conn.setup().resource_id_mask;
                let clip_mgr_owner = said(
                    self.conn
                        .get_selection_owner(self.atoms.clipboard_manager)?
                        .reply(),
                )
                .map_or(0, |r| r.owner);
                let matched = x11_matches_delivery_requestor(
                    e.requestor,
                    pending.expected_client,
                    clip_mgr_owner,
                    id_mask,
                );
                if !matched {
                    log::debug!(
                        "X11 delivery ignoring non-target SelectionRequest from 0x{:x} (clip_mgr=0x{:x}, expected={:#x?})",
                        e.requestor,
                        clip_mgr_owner,
                        pending.expected_client
                    );
                }
                matched
            } else {
                false
            }
        } else {
            false
        };
        let (given, direct_consumed) = match outcome {
            AnswerOutcome::Refused => (false, false),
            AnswerOutcome::Direct => (true, is_matching_consumer),
            AnswerOutcome::Incr(mut transfer) => {
                if is_matching_consumer {
                    transfer.on_complete = self.pending_delivery.take().map(|p| p.tx);
                }
                if self.outbound_incrs.len() >= MAX_CONCURRENT_OUTBOUND_INCR {
                    // Drop the oldest transfer to keep memory strictly bounded.
                    if let Some(&oldest_key) = self
                        .outbound_incrs
                        .iter()
                        .min_by_key(|(_, tr)| tr.started)
                        .map(|(k, _)| k)
                    {
                        self.outbound_incrs.remove(&oldest_key);
                    }
                }
                self.outbound_incrs.insert((e.requestor, prop), transfer);
                (true, false)
            }
        };
        let notify = xproto::SelectionNotifyEvent {
            response_type: xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: if given { prop } else { x11rb::NONE },
        };
        self.conn
            .send_event(false, e.requestor, EventMask::NO_EVENT, notify)?;
        self.conn.flush()?;
        if direct_consumed {
            if let Some(pending) = self.pending_delivery.take() {
                let _ = pending.tx.try_send(DeliveryOutcome::Consumed);
            }
        }
        Ok(())
    }
}

fn reply_or_none<T>(res: Result<T, ReplyError>) -> Result<Option<T>, ConnectionError> {
    match res {
        Ok(v) => Ok(Some(v)),
        Err(ReplyError::X11Error(_)) => Ok(None),
        Err(ReplyError::ConnectionError(e)) => Err(e),
    }
}
