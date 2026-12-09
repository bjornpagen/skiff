//! Platform-neutral cursor image packing into premultiplied BGRA8 [`Cursor`].

use crate::protocol::{Cursor, CursorImage};

/// Packs native premultiplied ARGB32 words (0xAARRGGBB, as returned by XFixes / Wayland
/// `WL_SHM_FORMAT_ARGB8888` / CoreGraphics 32BGRA) into a validated [`Cursor`].
///
/// On little-endian hosts `u32::to_le_bytes` produces `[B, G, R, A]` directly without any
/// un-premultiplying math. Zero-dimension cursors map to [`Cursor::Hidden`]; dimensions
/// exceeding `CursorImage::MAX_SIDE` are cropped to fit; hot spots are clamped in bounds.
pub fn cursor_from_argb32(
    width: u32,
    height: u32,
    hot_x: u32,
    hot_y: u32,
    argb32: &[u32],
) -> Option<Cursor> {
    if width == 0 || height == 0 {
        return Some(Cursor::Hidden);
    }
    let w = width.min(CursorImage::MAX_SIDE);
    let h = height.min(CursorImage::MAX_SIDE);
    if (argb32.len() as u64) < u64::from(width) * u64::from(h) {
        return None;
    }
    let mut bgra = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for row in 0..h as usize {
        let start = row * (width as usize);
        for &word in &argb32[start..start + (w as usize)] {
            bgra.extend_from_slice(&word.to_le_bytes());
        }
    }
    let hx = hot_x.min(w - 1);
    let hy = hot_y.min(h - 1);
    CursorImage::new(w, h, hx, hy, bgra).ok().map(Cursor::Image)
}
