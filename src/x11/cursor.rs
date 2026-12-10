//! XFixes cursor image fetch -> premultiplied BGRA8 `protocol::Cursor`.

use super::connection::said;
use crate::backend::DesktopSink;
use crate::video::cursor::cursor_from_argb32;
use x11rb::errors::ConnectionError;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

/// Reads the current XFixes cursor image and updates `desk` with premultiplied BGRA8 pixels.
pub(crate) fn publish_cursor(
    conn: &RustConnection,
    desk: &dyn DesktopSink,
) -> Result<(), ConnectionError> {
    let Some(img) = said(conn.xfixes_get_cursor_image()?.reply()) else {
        return Ok(());
    };
    if let Some(cursor) = cursor_from_argb32(
        u32::from(img.width),
        u32::from(img.height),
        u32::from(img.xhot),
        u32::from(img.yhot),
        &img.cursor_image,
    ) {
        desk.set_cursor(cursor);
    }
    Ok(())
}
