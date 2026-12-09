//! Dedicated X11 desktop thread for cursor updates and two-way MIME `CLIPBOARD` sync.
//!
//! Uses its **own** [`crate::seat::Wake`] instance, never sharing the capture thread's pipe.

use super::clipboard::x11_owner::{answer_request, Atoms};
use super::clipboard::{build_selection, filter_targets, OwnedSelections};
use super::connection::{atom_name, said};
use super::cursor::publish_cursor;
use crate::protocol::{MimeType, Selection, MAX_SELECTION_BYTES};
use crate::seat::{Desk, Wake};
use nix::poll::{poll, PollFd, PollFlags, PollTimeout};
use std::collections::{HashMap, VecDeque};
use std::os::fd::AsFd;
use std::sync::{mpsc, Arc};
use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, EventMask, WindowClass};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// Handle allowing the input thread to synchronously set X11 `CLIPBOARD` before a paste.
#[derive(Clone)]
pub struct ClipboardHandle {
    tx: mpsc::Sender<(Selection, mpsc::SyncSender<()>)>,
    wake: Arc<Wake>,
}

impl ClipboardHandle {
    pub fn set_blocking(&self, selection: Selection) {
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        if self.tx.send((selection, done_tx)).is_err() {
            log::error!("desktop thread ended: clipboard not set");
            return;
        }
        self.wake.signal();
        if done_rx.recv().is_err() {
            log::error!("desktop thread ended before confirming clipboard ownership");
        }
    }
}

/// Spawns the X11 desktop thread (cursor tracking + MIME clipboard sync).
pub fn spawn(display: String, desk: Arc<Desk>) -> Result<ClipboardHandle, String> {
    let (conn, n) = RustConnection::connect(Some(&display)).map_err(|e| e.to_string())?;
    let root = conn.setup().roots[n].root;
    conn.xfixes_query_version(5, 0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let win = conn.generate_id().map_err(|e| e.to_string())?;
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
    .map_err(|e| e.to_string())?;
    let atoms = Atoms::intern(&conn)?;
    conn.xfixes_select_cursor_input(root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)
        .map_err(|e| e.to_string())?;
    conn.xfixes_hide_cursor(root).map_err(|e| e.to_string())?;
    conn.xfixes_select_selection_input(
        root,
        atoms.clipboard,
        xfixes::SelectionEventMask::SET_SELECTION_OWNER,
    )
    .map_err(|e| e.to_string())?;
    conn.flush().map_err(|e| e.to_string())?;

    let (tx, rx) = mpsc::channel();
    let wake = Arc::new(Wake::new().map_err(|e| e.to_string())?);
    let thread_wake = wake.clone();
    let desktop = Desktop {
        conn,
        win,
        atoms,
        desk,
        owned: OwnedSelections::new(),
        atom_cache: HashMap::new(),
        fetch: ClipFetch::Idle,
        last_published: None,
    };

    std::thread::Builder::new()
        .name("desktop".into())
        .spawn(move || {
            if let Err(e) = desktop.run(&rx, &thread_wake) {
                log::error!("desktop X connection: {e}");
                crate::logging::exit(1);
            }
        })
        .map_err(|e| format!("no desktop thread: {e}"))?;

    Ok(ClipboardHandle { tx, wake })
}

enum TransferMode {
    Direct,
    Incr(Vec<u8>),
}

enum ClipFetch {
    Idle,
    AwaitingTargets,
    Fetching {
        active: MimeType,
        mode: TransferMode,
        pending: VecDeque<(u32, MimeType)>,
        fetched: Vec<(MimeType, Vec<u8>)>,
    },
}

struct Desktop {
    conn: RustConnection,
    win: u32,
    atoms: Atoms,
    desk: Arc<Desk>,
    owned: OwnedSelections,
    atom_cache: HashMap<String, u32>,
    fetch: ClipFetch,
    last_published: Option<Selection>,
}

impl Desktop {
    fn run(
        mut self,
        rx: &mpsc::Receiver<(Selection, mpsc::SyncSender<()>)>,
        wake: &Wake,
    ) -> Result<(), ConnectionError> {
        publish_cursor(&self.conn, &self.desk)?;
        loop {
            wake.drain();
            while let Ok((selection, done)) = rx.try_recv() {
                self.own(selection)?;
                let _ = done.send(());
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
        // already own X11 CLIPBOARD with the identical Selection (preserves any Linux highlight).
        let already_owning_same = self.owned.holds_clipboard(&selection)
            && said(self.conn.get_selection_owner(self.atoms.clipboard)?.reply())
                .is_some_and(|r| r.owner == self.win);
        if already_owning_same {
            return Ok(());
        }
        self.last_published = Some(selection.clone());
        self.owned.set_both(selection);
        self.fetch = ClipFetch::Idle;
        self.conn
            .set_selection_owner(self.win, self.atoms.clipboard, x11rb::CURRENT_TIME)?;
        self.conn
            .set_selection_owner(self.win, self.atoms.primary, x11rb::CURRENT_TIME)?;
        let _ = said(self.conn.get_selection_owner(self.atoms.clipboard)?.reply());
        Ok(())
    }

    fn handle_event(&mut self, ev: Event) -> Result<(), ConnectionError> {
        if let Event::XfixesCursorNotify(_) = ev {
            publish_cursor(&self.conn, &self.desk)?;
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
            if e.atom == self.atoms.prop && e.state == xproto::Property::NEW_VALUE {
                self.on_incr_chunk()?;
            }
        } else if let Event::SelectionRequest(e) = ev {
            self.on_selection_request(e)?;
        } else if let Event::SelectionClear(e) = ev {
            if let Some(slot) = self.atoms.slot_for(e.selection) {
                self.owned.clear(slot);
            }
        }
        Ok(())
    }

    fn on_selection_notify(
        &mut self,
        e: xproto::SelectionNotifyEvent,
    ) -> Result<(), ConnectionError> {
        if e.property == x11rb::NONE {
            match std::mem::replace(&mut self.fetch, ClipFetch::Idle) {
                ClipFetch::Idle | ClipFetch::AwaitingTargets => {}
                ClipFetch::Fetching {
                    pending, fetched, ..
                } => {
                    self.advance_fetch(pending, fetched)?;
                }
            }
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
        let Some(r) = said(reply) else {
            return Ok(());
        };
        if e.target == self.atoms.targets {
            if !matches!(self.fetch, ClipFetch::AwaitingTargets) {
                return Ok(());
            }
            let offered: Vec<(u32, String)> = r
                .value32()
                .map(|it| {
                    it.filter_map(|atom| atom_name(&self.conn, atom).map(|n| (atom, n)))
                        .collect()
                })
                .unwrap_or_default();
            self.advance_fetch(filter_targets(&offered).into(), Vec::new())?;
        } else if r.type_ == self.atoms.incr {
            if let ClipFetch::Fetching { mode, .. } = &mut self.fetch {
                *mode = TransferMode::Incr(Vec::new());
            }
        } else if let ClipFetch::Fetching {
            active,
            pending,
            mut fetched,
            ..
        } = std::mem::replace(&mut self.fetch, ClipFetch::Idle)
        {
            fetched.push((active, r.value));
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
                    mode: TransferMode::Incr(data),
                    pending,
                    mut fetched,
                } = std::mem::replace(&mut self.fetch, ClipFetch::Idle)
                {
                    fetched.push((active, data));
                    self.advance_fetch(pending, fetched)?;
                }
            } else if let ClipFetch::Fetching {
                mode: TransferMode::Incr(buf),
                ..
            } = &mut self.fetch
            {
                if buf.len().saturating_add(r.value.len()) <= MAX_SELECTION_BYTES {
                    buf.extend_from_slice(&r.value);
                }
            }
        }
        self.conn.flush()?;
        Ok(())
    }

    fn advance_fetch(
        &mut self,
        mut pending: VecDeque<(u32, MimeType)>,
        fetched: Vec<(MimeType, Vec<u8>)>,
    ) -> Result<(), ConnectionError> {
        if let Some((atom, mime)) = pending.pop_front() {
            self.fetch = ClipFetch::Fetching {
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
        let prop = std::num::NonZeroU32::new(e.property).map_or(e.target, |p| p.get());
        let given = match self
            .atoms
            .slot_for(e.selection)
            .and_then(|slot| self.owned.get(slot))
        {
            Some(sel) => {
                answer_request(&self.conn, &self.atoms, sel, &e, prop, &mut self.atom_cache)?
            }
            None => false,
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
        Ok(())
    }
}
