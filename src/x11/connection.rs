//! Shared X11 connection, atom interning, and error-handling helpers.

use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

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
