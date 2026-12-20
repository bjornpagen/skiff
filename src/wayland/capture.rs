//! Native Wayland screen & cursor capture using `ext_image_copy_capture_v1` +
//! `ext_image_capture_source_v1` (with `zwlr_screencopy_v1` fallback) and double-buffered
//! `wl_shm` (`memfd_create`) buffers.
//!
//! - Collects compositor-reported `damage` rects into [`crate::video::Damage`].
//! - Implements [`crate::backend::Capture`] with pollable Wayland socket fd (`EventSource::Poll`),
//!   idle pause/resume (`set_active`), parallel band conversion (`Rows::convert_bands`), and
//!   clean `snapshot()`.
//! - Captures hardware cursor shapes via `ext_image_copy_capture_cursor_session_v1` and pushes
//!   premultiplied BGRA8 [`Cursor`] updates directly to [`crate::backend::DesktopSink::set_cursor`].

use crate::protocol::{Cursor, CursorImage};

/// Clips a signed Wayland damage rectangle `(x, y, width, height)` to `[0..max_w) x [0..max_h)`.
pub fn clip_damage_rect(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    max_w: u32,
    max_h: u32,
) -> Option<(u32, u32, u32, u32)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let x0 = x.max(0) as u64;
    let y0 = y.max(0) as u64;
    let x1 = (i64::from(x) + i64::from(width)).max(0) as u64;
    let y1 = (i64::from(y) + i64::from(height)).max(0) as u64;
    let left = x0.min(u64::from(max_w)) as u32;
    let right = x1.min(u64::from(max_w)) as u32;
    let top = y0.min(u64::from(max_h)) as u32;
    let bot = y1.min(u64::from(max_h)) as u32;
    (right > left && bot > top).then_some((left, top, right, bot))
}

/// Vertically flips an image buffer in place (`height` rows of `stride` bytes) when a
/// `zwlr_screencopy_frame_v1` reports `Flags::YInvert`.
pub fn flip_bgrx_rows_in_place(buf: &mut [u8], stride: usize, height: usize) {
    if stride == 0 || height <= 1 || buf.len() < stride * height {
        return;
    }
    for row in 0..(height / 2) {
        let top_start = row * stride;
        let bot_start = (height - 1 - row) * stride;
        let (head, tail) = buf.split_at_mut(bot_start);
        head[top_start..top_start + stride].swap_with_slice(&mut tail[..stride]);
    }
}

/// Copies `width * height * 4` contiguous BGRX bytes from a possibly padded `stride` buffer.
pub fn copy_contiguous_bgrx(src: &[u8], stride: usize, width: u32, height: u32) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let h = height as usize;
    if stride == row_bytes && src.len() >= row_bytes * h {
        return src[..row_bytes * h].to_vec();
    }
    let mut out = Vec::with_capacity(row_bytes * h);
    for row in 0..h {
        let start = row * stride;
        if let Some(slice) = src.get(start..start + row_bytes) {
            out.extend_from_slice(slice);
        }
    }
    out
}

/// Packs a Wayland `WL_SHM_FORMAT_ARGB8888` (native LE `[B, G, R, A]`) cursor buffer into a
/// validated premultiplied BGRA8 [`Cursor`].
pub fn cursor_from_shm_bgra(
    width: u32,
    height: u32,
    stride: usize,
    hot_x: i32,
    hot_y: i32,
    data: &[u8],
) -> Option<Cursor> {
    if width == 0 || height == 0 {
        return Some(Cursor::Hidden);
    }
    let w = width.min(CursorImage::MAX_SIDE);
    let h = height.min(CursorImage::MAX_SIDE);
    let row_bytes = (w as usize) * 4;
    if stride < row_bytes || data.len() < stride * (h as usize) {
        return None;
    }
    let mut bgra = Vec::with_capacity(row_bytes * (h as usize));
    for row in 0..(h as usize) {
        let start = row * stride;
        bgra.extend_from_slice(&data[start..start + row_bytes]);
    }
    let hx = (hot_x.max(0) as u32).min(w - 1);
    let hy = (hot_y.max(0) as u32).min(h - 1);
    CursorImage::new(w, h, hx, hy, bgra).ok().map(Cursor::Image)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::backend::{BackendError, WaylandBackendError};
    use crate::backend::{Capture, CaptureFactory, DesktopSink, EventSource};
    use crate::convert::{Rows, I420};
    use crate::video::{ActiveMap, Band, Damage, Pending};
    use crate::wayland::{connect_wayland, pack_size};
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Instant;
    use wayland_client::backend::WaylandError;
    use wayland_client::globals::{registry_queue_init, GlobalListContents};
    use wayland_client::protocol::{
        wl_buffer, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    };
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
    use wayland_protocols::ext::image_capture_source::v1::client::{
        ext_image_capture_source_v1, ext_output_image_capture_source_manager_v1,
    };
    use wayland_protocols::ext::image_copy_capture::v1::client::{
        ext_image_copy_capture_cursor_session_v1, ext_image_copy_capture_frame_v1,
        ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
    };
    use wayland_protocols_wlr::screencopy::v1::client::{
        zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
    };

    /// Factory creating fresh Wayland SHM [`WaylandCapturer`]s on startup and after resizes.
    pub struct WaylandCaptureFactory {
        display: String,
        desk: Arc<dyn DesktopSink>,
        shared_size: Arc<AtomicU64>,
    }

    impl WaylandCaptureFactory {
        pub fn new(
            display: String,
            desk: Arc<dyn DesktopSink>,
            shared_size: Arc<AtomicU64>,
        ) -> Self {
            Self {
                display,
                desk,
                shared_size,
            }
        }
    }

    impl CaptureFactory for WaylandCaptureFactory {
        type Capturer = WaylandCapturer;

        fn build(&mut self, convert_threads: usize) -> Result<Self::Capturer, String> {
            self.build_typed(convert_threads).map_err(|e| e.to_string())
        }

        fn build_typed(&mut self, convert_threads: usize) -> Result<Self::Capturer, BackendError> {
            WaylandCapturer::new(
                &self.display,
                self.desk.clone(),
                self.shared_size.clone(),
                convert_threads,
            )
        }
    }

    /// RAII `memfd_create` + `mmap` + `wl_shm_pool` + `wl_buffer`.
    struct ShmBuffer {
        _fd: OwnedFd,
        pool: wl_shm_pool::WlShmPool,
        buffer: wl_buffer::WlBuffer,
        ptr: *mut u8,
        len: usize,
        width: u32,
        height: u32,
        stride: usize,
    }

    // SAFETY: `ShmBuffer` owns the private `memfd` mapping exclusively; front/back swapping
    // ensures we never read a buffer while the compositor is copying into it.
    unsafe impl Send for ShmBuffer {}

    impl ShmBuffer {
        fn new(
            shm: &wl_shm::WlShm,
            qh: &QueueHandle<CaptureState>,
            width: u32,
            height: u32,
            stride: usize,
            format: wl_shm::Format,
        ) -> Result<Self, BackendError> {
            let len = stride
                .checked_mul(height as usize)
                .ok_or(WaylandBackendError::ShmOverflow)?
                .max(4);
            let name = c"skiff-wl-shm";
            // SAFETY: valid NUL-terminated name and `MFD_CLOEXEC` flag.
            let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
            if raw_fd < 0 {
                return Err(WaylandBackendError::Memfd(std::io::Error::last_os_error()).into());
            }
            // SAFETY: freshly created file descriptor owned solely by us.
            let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
            // SAFETY: valid owned fd and positive length.
            let rc = unsafe { libc::ftruncate(raw_fd, len as libc::off_t) };
            if rc < 0 {
                return Err(WaylandBackendError::Truncate(std::io::Error::last_os_error()).into());
            }
            // SAFETY: valid fd of length `len`, mapping read-write shared for `wl_shm`.
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    raw_fd,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(WaylandBackendError::Map(std::io::Error::last_os_error()).into());
            }
            let pool = shm.create_pool(fd.as_fd(), len as i32, qh, ());
            let buffer = pool.create_buffer(
                0,
                width as i32,
                height as i32,
                stride as i32,
                format,
                qh,
                (),
            );
            Ok(Self {
                _fd: fd,
                pool,
                buffer,
                ptr: ptr.cast::<u8>(),
                len,
                width,
                height,
                stride,
            })
        }

        fn as_slice(&self) -> &[u8] {
            // SAFETY: `self.ptr` is mapped for `self.len` bytes.
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }

        fn as_mut_slice(&mut self) -> &mut [u8] {
            // SAFETY: `&mut self` guarantees exclusive access to this buffer.
            unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
        }
    }

    impl Drop for ShmBuffer {
        fn drop(&mut self) {
            self.buffer.destroy();
            self.pool.destroy();
            // SAFETY: `self.ptr` was returned by `mmap` with length `self.len`.
            unsafe {
                libc::munmap(self.ptr.cast::<libc::c_void>(), self.len);
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum SessionRole {
        Output,
        Cursor,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum FrameRole {
        Output,
        Cursor,
    }

    #[derive(Clone, Copy, Debug)]
    struct RawRect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum FrameOutcome {
        Pending,
        Ready,
        FailedRebuild,
        FailedRetry,
    }

    struct CaptureState {
        // Output constraints from ext_image_copy_capture_session_v1 or zwlr_screencopy_frame_v1.
        out_size: Option<(u32, u32)>,
        out_stride: Option<usize>,
        out_format: Option<wl_shm::Format>,
        out_constraints_done: bool,
        out_stopped: bool,
        out_frame_damage: Vec<RawRect>,
        out_frame_y_invert: bool,
        out_frame_outcome: FrameOutcome,
        out_wlr_buffer_ready: bool,

        // Cursor session state (ext_image_copy_capture_cursor_session_v1).
        has_pointer_cap: bool,
        cursor_size: Option<(u32, u32)>,
        cursor_format: Option<wl_shm::Format>,
        cursor_constraints_updated: bool,
        cursor_hotspot: (i32, i32),
        cursor_left: bool,
        cursor_frame_outcome: FrameOutcome,
    }

    impl CaptureState {
        fn new() -> Self {
            Self {
                out_size: None,
                out_stride: None,
                out_format: None,
                out_constraints_done: false,
                out_stopped: false,
                out_frame_damage: Vec::new(),
                out_frame_y_invert: false,
                out_frame_outcome: FrameOutcome::Pending,
                out_wlr_buffer_ready: false,
                has_pointer_cap: false,
                cursor_size: None,
                cursor_format: None,
                cursor_constraints_updated: false,
                cursor_hotspot: (0, 0),
                cursor_left: false,
                cursor_frame_outcome: FrameOutcome::Pending,
            }
        }
    }

    fn pick_bgrx_format(
        current: Option<wl_shm::Format>,
        incoming: wl_shm::Format,
    ) -> Option<wl_shm::Format> {
        if incoming == wl_shm::Format::Xrgb8888 {
            Some(wl_shm::Format::Xrgb8888)
        } else if incoming == wl_shm::Format::Argb8888 && current != Some(wl_shm::Format::Xrgb8888)
        {
            Some(wl_shm::Format::Argb8888)
        } else {
            current
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for CaptureState {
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

    impl Dispatch<wl_shm::WlShm, ()> for CaptureState {
        fn event(
            _: &mut Self,
            _: &wl_shm::WlShm,
            _: wl_shm::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_shm_pool::WlShmPool, ()> for CaptureState {
        fn event(
            _: &mut Self,
            _: &wl_shm_pool::WlShmPool,
            _: wl_shm_pool::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_buffer::WlBuffer, ()> for CaptureState {
        fn event(
            _: &mut Self,
            _: &wl_buffer::WlBuffer,
            _: wl_buffer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_output::WlOutput, ()> for CaptureState {
        fn event(
            _: &mut Self,
            _: &wl_output::WlOutput,
            _: wl_output::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for CaptureState {
        fn event(
            state: &mut Self,
            _: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(caps),
            } = event
            {
                state.has_pointer_cap = caps.contains(wl_seat::Capability::Pointer);
            }
        }
    }

    impl Dispatch<wl_pointer::WlPointer, ()> for CaptureState {
        fn event(
            _: &mut Self,
            _: &wl_pointer::WlPointer,
            _: wl_pointer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl
        Dispatch<
            ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
            (),
        > for CaptureState
    {
        fn event(
            _: &mut Self,
            _: &ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
            _: ext_output_image_capture_source_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ext_image_capture_source_v1::ExtImageCaptureSourceV1, ()> for CaptureState {
        fn event(
            _: &mut Self,
            _: &ext_image_capture_source_v1::ExtImageCaptureSourceV1,
            _: ext_image_capture_source_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1, ()>
        for CaptureState
    {
        fn event(
            _: &mut Self,
            _: &ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
            _: ext_image_copy_capture_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, SessionRole>
        for CaptureState
    {
        fn event(
            state: &mut Self,
            _: &ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
            event: ext_image_copy_capture_session_v1::Event,
            role: &SessionRole,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match (*role, event) {
                (
                    SessionRole::Output,
                    ext_image_copy_capture_session_v1::Event::BufferSize { width, height },
                ) => {
                    state.out_size = Some((width, height));
                    state.out_stride = Some((width as usize) * 4);
                }
                (
                    SessionRole::Output,
                    ext_image_copy_capture_session_v1::Event::ShmFormat {
                        format: WEnum::Value(fmt),
                    },
                ) => {
                    state.out_format = pick_bgrx_format(state.out_format, fmt);
                }
                (SessionRole::Output, ext_image_copy_capture_session_v1::Event::Done) => {
                    state.out_constraints_done = true;
                }
                (SessionRole::Output, ext_image_copy_capture_session_v1::Event::Stopped) => {
                    state.out_stopped = true;
                }
                (
                    SessionRole::Cursor,
                    ext_image_copy_capture_session_v1::Event::BufferSize { width, height },
                ) => {
                    state.cursor_size = Some((width, height));
                }
                (
                    SessionRole::Cursor,
                    ext_image_copy_capture_session_v1::Event::ShmFormat {
                        format: WEnum::Value(fmt),
                    },
                ) => {
                    if fmt == wl_shm::Format::Argb8888 {
                        state.cursor_format = Some(fmt);
                    }
                }
                (
                    SessionRole::Output | SessionRole::Cursor,
                    ext_image_copy_capture_session_v1::Event::ShmFormat {
                        format: WEnum::Unknown(_),
                    },
                ) => {}
                (SessionRole::Cursor, ext_image_copy_capture_session_v1::Event::Done) => {
                    state.cursor_constraints_updated = true;
                }
                (SessionRole::Cursor, ext_image_copy_capture_session_v1::Event::Stopped) => {
                    state.cursor_left = true;
                }
                (
                    SessionRole::Output | SessionRole::Cursor,
                    ext_image_copy_capture_session_v1::Event::DmabufDevice { .. }
                    | ext_image_copy_capture_session_v1::Event::DmabufFormat { .. },
                ) => {}
                _ => {}
            }
        }
    }

    impl Dispatch<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, FrameRole>
        for CaptureState
    {
        fn event(
            state: &mut Self,
            _: &ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
            event: ext_image_copy_capture_frame_v1::Event,
            role: &FrameRole,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match (*role, event) {
                (
                    FrameRole::Output,
                    ext_image_copy_capture_frame_v1::Event::Damage {
                        x,
                        y,
                        width,
                        height,
                    },
                ) => {
                    state.out_frame_damage.push(RawRect {
                        x,
                        y,
                        w: width,
                        h: height,
                    });
                }
                (FrameRole::Output, ext_image_copy_capture_frame_v1::Event::Ready) => {
                    state.out_frame_outcome = FrameOutcome::Ready;
                }
                (FrameRole::Output, ext_image_copy_capture_frame_v1::Event::Failed { reason }) => {
                    state.out_frame_outcome = match reason {
                        WEnum::Value(
                            ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints
                            | ext_image_copy_capture_frame_v1::FailureReason::Stopped,
                        ) => FrameOutcome::FailedRebuild,
                        WEnum::Value(ext_image_copy_capture_frame_v1::FailureReason::Unknown)
                        | WEnum::Unknown(_) => FrameOutcome::FailedRetry,
                        WEnum::Value(_) => FrameOutcome::FailedRebuild,
                    };
                }
                (FrameRole::Cursor, ext_image_copy_capture_frame_v1::Event::Ready) => {
                    state.cursor_frame_outcome = FrameOutcome::Ready;
                }
                (FrameRole::Cursor, ext_image_copy_capture_frame_v1::Event::Failed { .. }) => {
                    state.cursor_frame_outcome = FrameOutcome::FailedRetry;
                }
                (
                    FrameRole::Output | FrameRole::Cursor,
                    ext_image_copy_capture_frame_v1::Event::Transform { .. }
                    | ext_image_copy_capture_frame_v1::Event::PresentationTime { .. },
                )
                | (FrameRole::Cursor, ext_image_copy_capture_frame_v1::Event::Damage { .. }) => {}
                _ => {}
            }
        }
    }

    impl Dispatch<ext_image_copy_capture_cursor_session_v1::ExtImageCopyCaptureCursorSessionV1, ()>
        for CaptureState
    {
        fn event(
            state: &mut Self,
            _: &ext_image_copy_capture_cursor_session_v1::ExtImageCopyCaptureCursorSessionV1,
            event: ext_image_copy_capture_cursor_session_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                ext_image_copy_capture_cursor_session_v1::Event::Hotspot { x, y } => {
                    state.cursor_hotspot = (x, y);
                }
                ext_image_copy_capture_cursor_session_v1::Event::Leave => {
                    state.cursor_left = true;
                }
                ext_image_copy_capture_cursor_session_v1::Event::Enter
                | ext_image_copy_capture_cursor_session_v1::Event::Position { .. } => {}
                _ => {}
            }
        }
    }

    impl Dispatch<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()> for CaptureState {
        fn event(
            _: &mut Self,
            _: &zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
            _: zwlr_screencopy_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for CaptureState {
        fn event(
            state: &mut Self,
            proxy: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
            event: zwlr_screencopy_frame_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_screencopy_frame_v1::Event::Buffer {
                    format,
                    width,
                    height,
                    stride,
                } => {
                    if let WEnum::Value(fmt) = format {
                        if matches!(fmt, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888) {
                            state.out_size = Some((width, height));
                            state.out_stride = Some(stride as usize);
                            state.out_format = Some(fmt);
                        }
                    }
                    if proxy.version() < 3 {
                        state.out_wlr_buffer_ready = true;
                    }
                }
                zwlr_screencopy_frame_v1::Event::BufferDone => {
                    state.out_wlr_buffer_ready = true;
                }
                zwlr_screencopy_frame_v1::Event::Flags { flags } => match flags {
                    WEnum::Value(f) => {
                        state.out_frame_y_invert =
                            f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
                    }
                    WEnum::Unknown(_) => {}
                },
                zwlr_screencopy_frame_v1::Event::Damage {
                    x,
                    y,
                    width,
                    height,
                } => {
                    state.out_frame_damage.push(RawRect {
                        x: x as i32,
                        y: y as i32,
                        w: width as i32,
                        h: height as i32,
                    });
                }
                zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                    state.out_frame_outcome = FrameOutcome::Ready;
                }
                zwlr_screencopy_frame_v1::Event::Failed => {
                    state.out_frame_outcome = FrameOutcome::FailedRebuild;
                }
                zwlr_screencopy_frame_v1::Event::LinuxDmabuf { .. } => {}
                _ => {}
            }
        }
    }

    struct CursorCapture {
        cursor_session:
            ext_image_copy_capture_cursor_session_v1::ExtImageCopyCaptureCursorSessionV1,
        cap_session: ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        _pointer: wl_pointer::WlPointer,
        buffer: Option<ShmBuffer>,
        in_flight: Option<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1>,
    }

    impl Drop for CursorCapture {
        fn drop(&mut self) {
            if let Some(f) = self.in_flight.take() {
                f.destroy();
            }
            self.cap_session.destroy();
            self.cursor_session.destroy();
        }
    }

    enum CaptureProtocol {
        ExtCopy(Box<ExtCopyState>),
        WlrScreencopy {
            mgr: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
            in_flight: Option<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1>,
            copied: bool,
        },
    }

    struct ExtCopyState {
        _source_mgr:
            ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        _copy_mgr: ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
        source: ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        session: ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        in_flight: Option<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1>,
        buf_initialized: [bool; 2],
        buf_damage: [Vec<RawRect>; 2],
        cursor: Option<CursorCapture>,
    }

    /// Native Wayland screen capturer implementing [`Capture`].
    pub struct WaylandCapturer {
        conn: Connection,
        queue: EventQueue<CaptureState>,
        state: CaptureState,
        shm: wl_shm::WlShm,
        output: wl_output::WlOutput,
        proto: CaptureProtocol,
        width: u32,
        height: u32,
        stride: usize,
        buffers: [ShmBuffer; 2],
        front: usize,
        active: bool,
        needs_rebuild: bool,
        damage: Damage,
        rows: Rows,
        desk: Arc<dyn DesktopSink>,
    }

    impl WaylandCapturer {
        pub fn new(
            display: &str,
            desk: Arc<dyn DesktopSink>,
            shared_size: Arc<AtomicU64>,
            convert_threads: usize,
        ) -> Result<Self, BackendError> {
            let conn = connect_wayland(display)?;
            let (globals, mut queue) =
                registry_queue_init::<CaptureState>(&conn).map_err(|source| {
                    WaylandBackendError::Registry {
                        operation: "Wayland capture registry",
                        source,
                    }
                })?;
            let qh = queue.handle();
            let mut state = CaptureState::new();

            let shm: wl_shm::WlShm = globals
                .bind(&qh, 1..=1, ())
                .map_err(WaylandBackendError::MissingShm)?;
            let output: wl_output::WlOutput = globals
                .bind(&qh, 1..=4, ())
                .map_err(WaylandBackendError::MissingOutput)?;
            let seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=9, ()).ok();
            queue
                .roundtrip(&mut state)
                .map_err(|source| WaylandBackendError::Dispatch {
                    operation: "Wayland initial roundtrip",
                    source,
                })?;

            let ext_source_mgr: Option<
                ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
            > = globals.bind(&qh, 1..=1, ()).ok();
            let ext_copy_mgr: Option<
                ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
            > = globals.bind(&qh, 1..=1, ()).ok();

            if let (Some(source_mgr), Some(copy_mgr)) = (ext_source_mgr, ext_copy_mgr) {
                return Self::open_ext(
                    conn,
                    queue,
                    state,
                    shm,
                    output,
                    seat,
                    source_mgr,
                    copy_mgr,
                    desk,
                    shared_size,
                    convert_threads,
                );
            }

            let wlr_mgr: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1 = globals
                .bind(&qh, 1..=3, ())
                .map_err(WaylandBackendError::NoCapture)?;
            Self::open_wlr(
                conn,
                queue,
                state,
                shm,
                output,
                wlr_mgr,
                desk,
                shared_size,
                convert_threads,
            )
        }

        #[allow(clippy::too_many_arguments)]
        fn open_ext(
            conn: Connection,
            mut queue: EventQueue<CaptureState>,
            mut state: CaptureState,
            shm: wl_shm::WlShm,
            output: wl_output::WlOutput,
            seat: Option<wl_seat::WlSeat>,
            source_mgr: ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
            copy_mgr: ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
            desk: Arc<dyn DesktopSink>,
            shared_size: Arc<AtomicU64>,
            convert_threads: usize,
        ) -> Result<Self, BackendError> {
            let qh = queue.handle();
            let source = source_mgr.create_source(&output, &qh, ());
            let cursor = match (seat, state.has_pointer_cap) {
                (Some(s), true) => {
                    let pointer = s.get_pointer(&qh, ());
                    let cursor_session =
                        copy_mgr.create_pointer_cursor_session(&source, &pointer, &qh, ());
                    let cap_session = cursor_session.get_capture_session(&qh, SessionRole::Cursor);
                    Some(CursorCapture {
                        cursor_session,
                        cap_session,
                        _pointer: pointer,
                        buffer: None,
                        in_flight: None,
                    })
                }
                (Some(_) | None, _) => None,
            };
            let options = if cursor.is_some() {
                ext_image_copy_capture_manager_v1::Options::empty()
            } else {
                ext_image_copy_capture_manager_v1::Options::PaintCursors
            };
            let session = copy_mgr.create_session(&source, options, &qh, SessionRole::Output);
            while !state.out_constraints_done && !state.out_stopped {
                queue.blocking_dispatch(&mut state).map_err(|source| {
                    WaylandBackendError::Dispatch {
                        operation: "ext capture constraints dispatch",
                        source,
                    }
                })?;
            }
            if state.out_stopped {
                return Err(WaylandBackendError::ExtStopped.into());
            }
            let (width, height) = state
                .out_size
                .filter(|&(w, h)| w > 0 && h > 0)
                .ok_or(WaylandBackendError::ExtSize)?;
            let format = state.out_format.ok_or(WaylandBackendError::ExtFormat)?;
            let stride = (width as usize) * 4;
            shared_size.store(pack_size(width, height), Ordering::Relaxed);

            let buffers = [
                ShmBuffer::new(&shm, &qh, width, height, stride, format)?,
                ShmBuffer::new(&shm, &qh, width, height, stride, format)?,
            ];

            // Capture initial synchronous frame into buffer 0 so front pixels are valid on start.
            state.out_frame_outcome = FrameOutcome::Pending;
            state.out_frame_damage.clear();
            let init_frame = session.create_frame(&qh, FrameRole::Output);
            init_frame.attach_buffer(&buffers[0].buffer);
            init_frame.damage_buffer(0, 0, width as i32, height as i32);
            init_frame.capture();
            while state.out_frame_outcome == FrameOutcome::Pending {
                queue.blocking_dispatch(&mut state).map_err(|source| {
                    WaylandBackendError::Dispatch {
                        operation: "ext initial frame dispatch",
                        source,
                    }
                })?;
            }
            init_frame.destroy();
            if state.out_frame_outcome != FrameOutcome::Ready {
                return Err(WaylandBackendError::ExtFrame.into());
            }
            state.out_frame_damage.clear();
            state.out_frame_outcome = FrameOutcome::Pending;

            let proto = CaptureProtocol::ExtCopy(Box::new(ExtCopyState {
                _source_mgr: source_mgr,
                _copy_mgr: copy_mgr,
                source,
                session,
                in_flight: None,
                buf_initialized: [true, false],
                buf_damage: [Vec::new(), Vec::new()],
                cursor,
            }));
            let mut cap = Self {
                conn,
                queue,
                state,
                shm,
                output,
                proto,
                width,
                height,
                stride,
                buffers,
                front: 0,
                active: true,
                needs_rebuild: false,
                damage: Damage::new(width, height),
                rows: Rows::new(convert_threads)?,
                desk,
            };
            cap.submit_next_frame()?;
            cap.pump_cursor()?;
            log::info!("Wayland ext_image_copy_capture_v1 ready ({width}x{height})");
            Ok(cap)
        }

        #[allow(clippy::too_many_arguments)]
        fn open_wlr(
            conn: Connection,
            mut queue: EventQueue<CaptureState>,
            mut state: CaptureState,
            shm: wl_shm::WlShm,
            output: wl_output::WlOutput,
            mgr: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
            desk: Arc<dyn DesktopSink>,
            shared_size: Arc<AtomicU64>,
            convert_threads: usize,
        ) -> Result<Self, BackendError> {
            let qh = queue.handle();
            // Probe format/dimensions and acquire initial synchronous frame into buffer 0.
            let probe = mgr.capture_output(1, &output, &qh, ());
            while !state.out_wlr_buffer_ready && state.out_frame_outcome == FrameOutcome::Pending {
                queue.blocking_dispatch(&mut state).map_err(|source| {
                    WaylandBackendError::Dispatch {
                        operation: "wlr screencopy probe dispatch",
                        source,
                    }
                })?;
            }
            let (width, height) = state
                .out_size
                .filter(|&(w, h)| w > 0 && h > 0)
                .ok_or(WaylandBackendError::WlrSize)?;
            let stride = state.out_stride.unwrap_or((width as usize) * 4);
            let format = state.out_format.ok_or(WaylandBackendError::WlrFormat)?;
            shared_size.store(pack_size(width, height), Ordering::Relaxed);

            let mut buffers = [
                ShmBuffer::new(&shm, &qh, width, height, stride, format)?,
                ShmBuffer::new(&shm, &qh, width, height, stride, format)?,
            ];
            probe.copy(&buffers[0].buffer);
            while state.out_frame_outcome == FrameOutcome::Pending {
                queue.blocking_dispatch(&mut state).map_err(|source| {
                    WaylandBackendError::Dispatch {
                        operation: "wlr initial frame dispatch",
                        source,
                    }
                })?;
            }
            probe.destroy();
            if state.out_frame_outcome != FrameOutcome::Ready {
                return Err(WaylandBackendError::WlrFrame.into());
            }
            if state.out_frame_y_invert {
                flip_bgrx_rows_in_place(buffers[0].as_mut_slice(), stride, height as usize);
            }
            state.out_frame_damage.clear();
            state.out_frame_y_invert = false;
            state.out_wlr_buffer_ready = false;
            state.out_frame_outcome = FrameOutcome::Pending;

            let mut cap = Self {
                conn,
                queue,
                state,
                shm,
                output,
                proto: CaptureProtocol::WlrScreencopy {
                    mgr,
                    in_flight: None,
                    copied: false,
                },
                width,
                height,
                stride,
                buffers,
                front: 0,
                active: true,
                needs_rebuild: false,
                damage: Damage::new(width, height),
                rows: Rows::new(convert_threads)?,
                desk,
            };
            cap.submit_next_frame()?;
            log::info!("Wayland zwlr_screencopy_v1 ready ({width}x{height})");
            Ok(cap)
        }

        fn submit_next_frame(&mut self) -> Result<(), BackendError> {
            if !self.active || self.needs_rebuild {
                return Ok(());
            }
            let qh = self.queue.handle();
            let back = 1 - self.front;
            match &mut self.proto {
                CaptureProtocol::ExtCopy(ext) => {
                    if ext.in_flight.is_some() {
                        return Ok(());
                    }
                    self.state.out_frame_outcome = FrameOutcome::Pending;
                    self.state.out_frame_damage.clear();
                    let frame = ext.session.create_frame(&qh, FrameRole::Output);
                    frame.attach_buffer(&self.buffers[back].buffer);
                    if !ext.buf_initialized[back]
                        || ext.buf_damage[back].len() > 64
                        || ext.buf_damage[back].is_empty()
                    {
                        frame.damage_buffer(0, 0, self.width as i32, self.height as i32);
                    } else {
                        for r in &ext.buf_damage[back] {
                            if r.w > 0 && r.h > 0 && r.x >= 0 && r.y >= 0 {
                                frame.damage_buffer(r.x, r.y, r.w, r.h);
                            }
                        }
                    }
                    frame.capture();
                    ext.in_flight = Some(frame);
                }
                CaptureProtocol::WlrScreencopy {
                    mgr,
                    in_flight,
                    copied,
                } => {
                    if in_flight.is_some() {
                        return Ok(());
                    }
                    self.state.out_wlr_buffer_ready = false;
                    self.state.out_frame_outcome = FrameOutcome::Pending;
                    self.state.out_frame_damage.clear();
                    self.state.out_frame_y_invert = false;
                    let frame = mgr.capture_output(1, &self.output, &qh, ());
                    *in_flight = Some(frame);
                    *copied = false;
                }
            }
            self.queue
                .flush()
                .map_err(|source| WaylandBackendError::Transport {
                    operation: "Wayland capture flush",
                    source,
                })?;
            Ok(())
        }

        fn pump_cursor(&mut self) -> Result<(), BackendError> {
            let CaptureProtocol::ExtCopy(ext) = &mut self.proto else {
                return Ok(());
            };
            let Some(cur) = ext.cursor.as_mut() else {
                return Ok(());
            };
            if self.state.cursor_left {
                self.state.cursor_left = false;
                self.desk.set_cursor(Cursor::Hidden);
            }
            if self.state.cursor_constraints_updated {
                self.state.cursor_constraints_updated = false;
                if let (Some((cw, ch)), Some(fmt)) =
                    (self.state.cursor_size, self.state.cursor_format)
                {
                    if cw > 0 && ch > 0 {
                        let qh = self.queue.handle();
                        if let Some(old) = cur.in_flight.take() {
                            old.destroy();
                        }
                        if let Ok(buf) =
                            ShmBuffer::new(&self.shm, &qh, cw, ch, (cw as usize) * 4, fmt)
                        {
                            cur.buffer = Some(buf);
                        }
                    }
                }
            }
            match self.state.cursor_frame_outcome {
                FrameOutcome::Ready => {
                    self.state.cursor_frame_outcome = FrameOutcome::Pending;
                    if let Some(f) = cur.in_flight.take() {
                        f.destroy();
                    }
                    if let Some(buf) = &cur.buffer {
                        if let Some(cursor) = cursor_from_shm_bgra(
                            buf.width,
                            buf.height,
                            buf.stride,
                            self.state.cursor_hotspot.0,
                            self.state.cursor_hotspot.1,
                            buf.as_slice(),
                        ) {
                            self.desk.set_cursor(cursor);
                        }
                    }
                }
                FrameOutcome::FailedRebuild | FrameOutcome::FailedRetry => {
                    self.state.cursor_frame_outcome = FrameOutcome::Pending;
                    if let Some(f) = cur.in_flight.take() {
                        f.destroy();
                    }
                }
                FrameOutcome::Pending => {}
            }
            if self.active && cur.in_flight.is_none() {
                if let Some(buf) = &cur.buffer {
                    let qh = self.queue.handle();
                    let f = cur.cap_session.create_frame(&qh, FrameRole::Cursor);
                    f.attach_buffer(&buf.buffer);
                    f.damage_buffer(0, 0, buf.width as i32, buf.height as i32);
                    f.capture();
                    cur.in_flight = Some(f);
                    let _ = self.queue.flush();
                }
            }
            Ok(())
        }
    }

    impl Drop for WaylandCapturer {
        fn drop(&mut self) {
            match &mut self.proto {
                CaptureProtocol::ExtCopy(ext) => {
                    if let Some(f) = ext.in_flight.take() {
                        f.destroy();
                    }
                    ext.cursor = None;
                    ext.session.destroy();
                    ext.source.destroy();
                }
                CaptureProtocol::WlrScreencopy { in_flight, .. } => {
                    if let Some(f) = in_flight.take() {
                        f.destroy();
                    }
                }
            }
            let _ = self.queue.flush();
        }
    }

    impl Capture for WaylandCapturer {
        fn size(&self) -> (u32, u32) {
            (self.width, self.height)
        }

        fn event_source(&self) -> EventSource<'_> {
            if self.needs_rebuild {
                EventSource::Ready
            } else {
                EventSource::Poll(self.conn.as_fd())
            }
        }

        fn pump(&mut self) -> Result<(), String> {
            self.pump_typed().map_err(|e| e.to_string())
        }

        fn pump_typed(&mut self) -> Result<(), BackendError> {
            self.queue
                .flush()
                .map_err(|source| WaylandBackendError::Transport {
                    operation: "Wayland flush",
                    source,
                })?;
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|source| WaylandBackendError::Dispatch {
                    operation: "Wayland dispatch",
                    source,
                })?;
            if let Some(guard) = self.queue.prepare_read() {
                match guard.read() {
                    Ok(_) => {}
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => {
                        return Err(WaylandBackendError::Transport {
                            operation: "Wayland read",
                            source: e,
                        }
                        .into())
                    }
                }
            }
            self.queue
                .dispatch_pending(&mut self.state)
                .map_err(|source| WaylandBackendError::Dispatch {
                    operation: "Wayland dispatch",
                    source,
                })?;

            if self.state.out_stopped
                || self
                    .state
                    .out_size
                    .is_some_and(|s| s != (self.width, self.height))
            {
                self.needs_rebuild = true;
                return Ok(());
            }

            // For zwlr_screencopy: once the compositor reports buffer constraints on an
            // in-flight frame, issue `copy_with_damage` (v2+) or `copy` (v1) onto the back buffer.
            if let CaptureProtocol::WlrScreencopy {
                in_flight: Some(frame),
                copied,
                ..
            } = &mut self.proto
            {
                if self.state.out_wlr_buffer_ready && !*copied {
                    if self.state.out_stride != Some(self.stride) {
                        self.needs_rebuild = true;
                        return Ok(());
                    }
                    let back = 1 - self.front;
                    if frame.version() >= 2 {
                        frame.copy_with_damage(&self.buffers[back].buffer);
                    } else {
                        frame.copy(&self.buffers[back].buffer);
                    }
                    *copied = true;
                    self.queue
                        .flush()
                        .map_err(|source| WaylandBackendError::Transport {
                            operation: "Wayland screencopy copy flush",
                            source,
                        })?;
                }
            }

            match self.state.out_frame_outcome {
                FrameOutcome::Ready => {
                    self.state.out_frame_outcome = FrameOutcome::Pending;
                    let old_front = self.front;
                    let back = 1 - self.front;
                    if self.state.out_frame_y_invert {
                        flip_bgrx_rows_in_place(
                            self.buffers[back].as_mut_slice(),
                            self.stride,
                            self.height as usize,
                        );
                        self.state.out_frame_y_invert = false;
                    }
                    self.front = back;

                    let raw_rects = std::mem::take(&mut self.state.out_frame_damage);
                    let now = Instant::now();
                    let mut recorded_any = false;
                    for r in &raw_rects {
                        if let Some((l, t, ri, b)) =
                            clip_damage_rect(r.x, r.y, r.w, r.h, self.width, self.height)
                        {
                            self.damage.add_rect(l, t, ri, b, now);
                            recorded_any = true;
                        }
                    }
                    if !recorded_any {
                        self.damage.add_rect(0, 0, self.width, self.height, now);
                    }

                    match &mut self.proto {
                        CaptureProtocol::ExtCopy(ext) => {
                            if let Some(f) = ext.in_flight.take() {
                                f.destroy();
                            }
                            ext.buf_initialized[back] = true;
                            ext.buf_damage[back].clear();
                            ext.buf_damage[old_front].extend_from_slice(&raw_rects);
                        }
                        CaptureProtocol::WlrScreencopy {
                            in_flight, copied, ..
                        } => {
                            if let Some(f) = in_flight.take() {
                                f.destroy();
                            }
                            *copied = false;
                        }
                    }

                    self.submit_next_frame()?;
                }
                FrameOutcome::FailedRebuild => {
                    self.state.out_frame_outcome = FrameOutcome::Pending;
                    self.needs_rebuild = true;
                }
                FrameOutcome::FailedRetry => {
                    self.state.out_frame_outcome = FrameOutcome::Pending;
                    match &mut self.proto {
                        CaptureProtocol::ExtCopy(ext) => {
                            if let Some(f) = ext.in_flight.take() {
                                f.destroy();
                            }
                        }
                        CaptureProtocol::WlrScreencopy {
                            in_flight, copied, ..
                        } => {
                            if let Some(f) = in_flight.take() {
                                f.destroy();
                            }
                            *copied = false;
                        }
                    }
                    self.submit_next_frame()?;
                }
                FrameOutcome::Pending => {}
            }

            self.pump_cursor()?;
            Ok(())
        }

        fn set_active(&mut self, active: bool) -> Result<(), String> {
            self.set_active_typed(active).map_err(|e| e.to_string())
        }

        fn set_active_typed(&mut self, active: bool) -> Result<(), BackendError> {
            if self.active == active {
                return Ok(());
            }
            self.active = active;
            if active {
                // Force full buffer damage on resume so nothing missed while idle is stale.
                if let CaptureProtocol::ExtCopy(ext) = &mut self.proto {
                    ext.buf_initialized[1 - self.front] = false;
                }
                self.submit_next_frame()?;
                self.pump_cursor()?;
            } else {
                match &mut self.proto {
                    CaptureProtocol::ExtCopy(ext) => {
                        if let Some(f) = ext.in_flight.take() {
                            f.destroy();
                        }
                        if let Some(cur) = &mut ext.cursor {
                            if let Some(cf) = cur.in_flight.take() {
                                cf.destroy();
                            }
                        }
                    }
                    CaptureProtocol::WlrScreencopy {
                        in_flight, copied, ..
                    } => {
                        if let Some(f) = in_flight.take() {
                            f.destroy();
                        }
                        *copied = false;
                    }
                }
                self.queue
                    .flush()
                    .map_err(|source| WaylandBackendError::Transport {
                        operation: "Wayland pause flush",
                        source,
                    })?;
            }
            Ok(())
        }

        fn needs_rebuild(&self) -> bool {
            self.needs_rebuild
        }

        fn pending(&self) -> Pending {
            self.damage.pending()
        }

        fn clear_damage(&mut self) {
            self.damage.clear();
        }

        fn take_damage_into(&mut self, dst: &mut ActiveMap) -> Pending {
            self.damage.take_into(dst)
        }

        fn full(&self) -> Band {
            Band {
                x0: 0,
                y0: 0,
                x1: self.width,
                y1: self.height,
            }
        }

        fn snapshot(&mut self) -> Result<Vec<u8>, String> {
            self.snapshot_typed().map_err(|e| e.to_string())
        }

        fn snapshot_typed(&mut self) -> Result<Vec<u8>, BackendError> {
            Ok(copy_contiguous_bgrx(
                self.buffers[self.front].as_slice(),
                self.stride,
                self.width,
                self.height,
            ))
        }

        fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String> {
            self.capture_into_typed(dst, bands)
                .map_err(|e| e.to_string())
        }

        fn capture_into_typed(
            &mut self,
            dst: &mut I420,
            bands: &[Band],
        ) -> Result<(), BackendError> {
            if bands.is_empty() {
                return Ok(());
            }
            self.rows
                .convert_bands(self.buffers[self.front].as_slice(), self.stride, dst, bands)
                .map_err(BackendError::from)
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::WaylandCaptureFactory;
