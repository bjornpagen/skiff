//! Shared X11 connection, atom interning/caching, and error-handling helpers.

use std::collections::HashMap;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// Maximum cached atom <-> name entries to bound memory even under hostile X11 clients.
const MAX_ATOM_CACHE: usize = 4_096;

/// Interns an X11 atom by ASCII name.
pub(crate) fn intern_atom(conn: &RustConnection, name: &str) -> Result<u32, String> {
    Ok(conn
        .intern_atom(false, name.as_bytes())
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?
        .atom)
}

/// Resolves an X11 atom ID back to its UTF-8 name, if valid UTF-8.
pub(crate) fn atom_name(conn: &RustConnection, atom: u32) -> Option<String> {
    let reply = said(conn.get_atom_name(atom).ok()?.reply())?;
    String::from_utf8(reply.name).ok()
}

/// Bidirectional bounded cache for X11 atom <-> UTF-8 name lookups to eliminate redundant
/// `GetAtomName` / `InternAtom` round-trips during clipboard transfers.
#[derive(Default)]
pub(crate) struct AtomCache {
    name_to_atom: HashMap<String, u32>,
    atom_to_name: HashMap<u32, String>,
}

impl AtomCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn intern(&mut self, conn: &RustConnection, name: &str) -> Option<u32> {
        if let Some(&atom) = self.name_to_atom.get(name) {
            return Some(atom);
        }
        let atom = intern_atom(conn, name).ok()?;
        if self.name_to_atom.len() < MAX_ATOM_CACHE {
            self.name_to_atom.insert(name.to_string(), atom);
            self.atom_to_name.insert(atom, name.to_string());
        }
        Some(atom)
    }

    pub(crate) fn name(&mut self, conn: &RustConnection, atom: u32) -> Option<String> {
        if let Some(cached) = self.atom_to_name.get(&atom) {
            return Some(cached.clone());
        }
        let resolved = atom_name(conn, atom)?;
        if self.atom_to_name.len() < MAX_ATOM_CACHE {
            self.atom_to_name.insert(atom, resolved.clone());
            self.name_to_atom.entry(resolved.clone()).or_insert(atom);
        }
        Some(resolved)
    }
}

/// Logs and skips non-fatal X11 reply errors (e.g. a disappeared selection requestor).
pub(crate) fn said<T>(reply: Result<T, ReplyError>) -> Option<T> {
    match reply {
        Ok(r) => Some(r),
        Err(e) => {
            log::warn!("X11 request refused: {e}");
            None
        }
    }
}

/// Unwraps an X11 connection send; a broken X connection ends the daemon so the service
/// manager restarts it alongside the desktop.
pub(crate) fn sent<T, E: std::fmt::Display>(r: Result<T, E>) -> T {
    match r {
        Ok(t) => t,
        Err(e) => {
            log::error!("X11 connection failed: {e}");
            crate::logging::exit(1)
        }
    }
}
