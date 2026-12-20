//! Standard X11 screen capture: MIT-SHM `XShmGetImage` into one reusable attached SHM
//! segment, driven by `XDamage` (`ReportLevel::NON_EMPTY` + `damage_subtract` +
//! `XFixesFetchRegion`).
//!
//! Works uniformly on headless `Xorg` (`xf86-video-dummy`), GPU `Xorg`, and `Xvfb` with
//! zero server-specific hacks and zero live-framebuffer aliasing UB.

use super::X11Error;
use crate::backend::BackendError;
use crate::backend::{Capture, CaptureFactory, EventSource};
use crate::convert::{Rows, I420};
use crate::video::{ActiveMap, Band, Damage, Pending};
use std::os::fd::AsFd;
use std::time::Instant;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::damage::{self, ConnectionExt as _};
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt as _, EventMask, ImageFormat,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// Factory creating fresh X11 MIT-SHM [`Capturer`]s on startup and after resolution changes.
pub struct X11CaptureFactory {
    display: String,
}

impl X11CaptureFactory {
    pub fn new(display: String) -> Self {
        Self { display }
    }
}

impl CaptureFactory for X11CaptureFactory {
    type Capturer = Capturer;

    fn build(&mut self, convert_threads: usize) -> Result<Self::Capturer, String> {
        self.build_typed(convert_threads).map_err(|e| e.to_string())
    }

    fn build_typed(&mut self, convert_threads: usize) -> Result<Self::Capturer, BackendError> {
        Capturer::new(&self.display, convert_threads)
    }
}

/// Reusable SysV SHM pixel buffer attached to both this process and the X server.
struct ShmSegment {
    seg: shm::Seg,
    ptr: *mut u8,
    len: usize,
}

// SAFETY: `ShmSegment` owns the process mapping exclusively; X server writes only occur
// during synchronous `shm_get_image().reply()` calls while `&mut self` is held.
unsafe impl Send for ShmSegment {}

impl ShmSegment {
    fn attach(conn: &RustConnection, len: usize) -> Result<Self, X11Error> {
        let alloc_len = len.max(4);
        // SAFETY: `shmget` with `IPC_PRIVATE` creates a private SysV shared memory segment.
        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, alloc_len, libc::IPC_CREAT | 0o600) };
        if shmid < 0 {
            return Err(X11Error::ShmGet {
                alloc_len,
                source: std::io::Error::last_os_error(),
            });
        }
        // SAFETY: `shmid` is valid; attaching read-write at kernel-chosen address.
        let addr = unsafe { libc::shmat(shmid, std::ptr::null(), 0) };
        if addr == (-1isize) as *mut libc::c_void {
            let err = std::io::Error::last_os_error();
            // SAFETY: removing failed segment immediately.
            unsafe {
                libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            }
            return Err(X11Error::ShmAt(err));
        }

        let seg = match conn.generate_id() {
            Ok(id) => id,
            Err(e) => {
                // SAFETY: cleaning up mapping and segment before returning error.
                unsafe {
                    libc::shmdt(addr);
                    libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
                }
                return Err(X11Error::ShmId(e));
            }
        };

        let attach_res = conn
            .shm_attach(seg, shmid as u32, false)
            .map_err(X11Error::ShmAttachSend)
            .and_then(|cookie| cookie.check().map_err(X11Error::ShmAttach));

        // Mark segment for automatic kernel removal once both processes detach (prevents
        // SysV SHM leaks even on SIGKILL).
        // SAFETY: `shmid` is valid; Linux keeps the segment alive while attached.
        unsafe {
            libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
        }

        if let Err(e) = attach_res {
            // SAFETY: X server never attached; release our mapping.
            unsafe {
                libc::shmdt(addr);
            }
            return Err(e);
        }

        Ok(Self {
            seg,
            ptr: addr.cast::<u8>(),
            len,
        })
    }

    fn as_slice(&self) -> &[u8] {
        // SAFETY: `self.ptr` is valid for `self.len` bytes and no X11 write is in flight
        // whenever callers read after `shm_get_image().reply()`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for ShmSegment {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` was returned by `shmat` and is detached exactly once here.
        unsafe {
            libc::shmdt(self.ptr.cast::<libc::c_void>());
        }
    }
}

/// Closed lifecycle of the root window's `XDamage` subscription (`ReportLevel::NON_EMPTY`).
///
/// By construction, `server_dirty` exists only while subscribed: pausing destroys the X11
/// damage object and drops the flag, and subscribing always begins in `server_dirty: true`
/// because `XDamageCreate` initializes the server's damage region to the entire root window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DamageWatch {
    Paused,
    Active {
        id: damage::Damage,
        server_dirty: bool,
    },
}

impl DamageWatch {
    fn create(conn: &RustConnection, root: u32) -> Result<Self, X11Error> {
        let id = conn.generate_id()?;
        conn.damage_create(id, root, damage::ReportLevel::NON_EMPTY)
            .map_err(X11Error::DamageCreateSend)?
            .check()
            .map_err(X11Error::DamageCreate)?;
        conn.flush()?;
        Ok(Self::Active {
            id,
            server_dirty: true,
        })
    }
}

/// Standard MIT-SHM + `XDamage` (`NON_EMPTY` + `XFixesFetchRegion`) capturer.
pub struct Capturer {
    conn: RustConnection,
    root: u32,
    pub width: u32,
    pub height: u32,
    stride: usize,
    resize_pending: bool,
    watch: DamageWatch,
    shm: ShmSegment,
    parts_region: xfixes::Region,
    damage: Damage,
    rows: Rows,
}

impl Capturer {
    pub fn new(display: &str, convert_threads: usize) -> Result<Self, BackendError> {
        let (conn, screen_num) =
            RustConnection::connect(Some(display)).map_err(X11Error::CaptureConnect)?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        if screen.root_depth != 24 && screen.root_depth != 32 {
            return Err(X11Error::RootDepth(screen.root_depth).into());
        }
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )
        .map_err(X11Error::from)?
        .check()
        .map_err(X11Error::from)?;

        let geometry = conn
            .get_geometry(root)
            .map_err(X11Error::from)?
            .reply()
            .map_err(X11Error::from)?;
        let width = u32::from(geometry.width);
        let height = u32::from(geometry.height);
        if width == 0 || height == 0 {
            return Err(X11Error::RootGeometry { width, height }.into());
        }

        conn.extension_information(shm::X11_EXTENSION_NAME)
            .map_err(X11Error::from)?
            .ok_or(X11Error::NoShm)?;
        conn.shm_query_version()
            .map_err(X11Error::from)?
            .reply()
            .map_err(X11Error::from)?;
        conn.damage_query_version(1, 1)
            .map_err(X11Error::from)?
            .reply()
            .map_err(X11Error::from)?;
        conn.xfixes_query_version(5, 0)
            .map_err(X11Error::from)?
            .reply()
            .map_err(X11Error::from)?;

        let stride = (width as usize)
            .checked_mul(4)
            .ok_or(X11Error::StrideOverflow)?;
        let fb_len = stride
            .checked_mul(height as usize)
            .ok_or(X11Error::FramebufferOverflow)?;
        let shm = ShmSegment::attach(&conn, fb_len)?;

        let parts_region = conn.generate_id().map_err(X11Error::from)?;
        conn.xfixes_create_region(parts_region, &[])
            .map_err(X11Error::from)?
            .check()
            .map_err(X11Error::from)?;

        let watch = DamageWatch::create(&conn, root)?;

        log::info!("X11 MIT-SHM + XDamage (NON_EMPTY) capture ready ({width}x{height})");
        let mut cap = Self {
            conn,
            root,
            width,
            height,
            stride,
            resize_pending: false,
            watch,
            shm,
            parts_region,
            damage: Damage::new(width, height),
            rows: Rows::new(convert_threads)?,
        };
        cap.drain_x11_events()?;
        Ok(cap)
    }

    /// Non-blockingly drains every event already buffered inside `x11rb`'s userspace queue
    /// (e.g. pulled off the socket during synchronous `.reply()`/`.check()` calls) plus any
    /// bytes currently readable on the X11 socket, updating `resize_pending` and `watch` so
    /// `EventSource` can never ask `ppoll(fd)` to sleep on an already-read `DamageNotify`.
    fn drain_x11_events(&mut self) -> Result<(), X11Error> {
        while let Some(ev) = self.conn.poll_for_event()? {
            if let Event::ConfigureNotify(e) = &ev {
                if e.window == self.root
                    && (u32::from(e.width), u32::from(e.height)) != (self.width, self.height)
                {
                    self.resize_pending = true;
                }
            }
            if let Event::DamageNotify(e) = ev {
                if let DamageWatch::Active { id, server_dirty } = &mut self.watch {
                    if e.damage == *id {
                        *server_dirty = true;
                    }
                }
            }
        }
        Ok(())
    }

    fn grab_strips(&mut self, strips: &[(u32, u32)]) -> Result<(), X11Error> {
        if strips.is_empty() {
            return Ok(());
        }
        let mut cookies = Vec::with_capacity(strips.len());
        for &(y0, y1) in strips {
            let h = y1.saturating_sub(y0);
            if h == 0 {
                continue;
            }
            let offset =
                u32::try_from((y0 as usize) * self.stride).map_err(|_| X11Error::ShmOffset)?;
            let cookie = self
                .conn
                .shm_get_image(
                    self.root,
                    0,
                    y0 as i16,
                    self.width as u16,
                    h as u16,
                    !0u32,
                    u8::from(ImageFormat::Z_PIXMAP),
                    self.shm.seg,
                    offset,
                )
                .map_err(X11Error::GetImageSend)?;
            cookies.push(cookie);
        }
        for cookie in cookies {
            cookie.reply().map_err(X11Error::GetImageReply)?;
        }
        // Any DamageNotify/ConfigureNotify arriving during XShmGetImage().reply() was read
        // out of the kernel socket into x11rb's userspace queue; drain it immediately.
        self.drain_x11_events()
    }
}

impl Drop for Capturer {
    fn drop(&mut self) {
        if let DamageWatch::Active { id, .. } =
            std::mem::replace(&mut self.watch, DamageWatch::Paused)
        {
            let _ = self.conn.damage_destroy(id);
        }
        let _ = self.conn.xfixes_destroy_region(self.parts_region);
        let _ = self.conn.shm_detach(self.shm.seg);
        let _ = self.conn.flush();
    }
}

impl Capture for Capturer {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn event_source(&self) -> EventSource<'_> {
        match (self.resize_pending, self.watch) {
            (true, _)
            | (
                _,
                DamageWatch::Active {
                    server_dirty: true, ..
                },
            ) => EventSource::Ready,
            (
                false,
                DamageWatch::Paused
                | DamageWatch::Active {
                    server_dirty: false,
                    ..
                },
            ) => EventSource::Poll(self.conn.stream().as_fd()),
        }
    }

    fn pump(&mut self) -> Result<(), String> {
        self.pump_typed().map_err(|e| e.to_string())
    }

    fn pump_typed(&mut self) -> Result<(), BackendError> {
        self.drain_x11_events()?;
        if let DamageWatch::Active { id, server_dirty } = &mut self.watch {
            if *server_dirty {
                let dmg_id = *id;
                *server_dirty = false;
                self.conn
                    .damage_subtract(dmg_id, x11rb::NONE, self.parts_region)
                    .map_err(X11Error::DamageSubtract)?;
                let reply = self
                    .conn
                    .xfixes_fetch_region(self.parts_region)
                    .map_err(X11Error::FetchRegionSend)?
                    .reply()
                    .map_err(X11Error::FetchRegionReply)?;
                let now = Instant::now();
                if !reply.rectangles.is_empty() {
                    for rect in &reply.rectangles {
                        let (left, right) = on_screen(rect.x, rect.width, self.width);
                        let (top, bot) = on_screen(rect.y, rect.height, self.height);
                        if right > left && bot > top {
                            self.damage.add_rect(left, top, right, bot, now);
                        }
                    }
                } else if reply.extents.width > 0 && reply.extents.height > 0 {
                    let (left, right) = on_screen(reply.extents.x, reply.extents.width, self.width);
                    let (top, bot) = on_screen(reply.extents.y, reply.extents.height, self.height);
                    if right > left && bot > top {
                        self.damage.add_rect(left, top, right, bot, now);
                    }
                }
                // Drain any DamageNotify/ConfigureNotify buffered by x11rb while waiting
                // for xfixes_fetch_region().reply() so `event_source()` stays exact.
                self.drain_x11_events()?;
            }
        }
        Ok(())
    }

    fn set_active(&mut self, active: bool) -> Result<(), String> {
        self.set_active_typed(active).map_err(|e| e.to_string())
    }

    fn set_active_typed(&mut self, active: bool) -> Result<(), BackendError> {
        match (active, self.watch) {
            (true, DamageWatch::Paused) => {
                self.watch = DamageWatch::create(&self.conn, self.root)?;
                self.drain_x11_events()?;
            }
            (true, DamageWatch::Active { .. }) | (false, DamageWatch::Paused) => {}
            (false, DamageWatch::Active { id, .. }) => {
                self.watch = DamageWatch::Paused;
                let _ = self.conn.damage_destroy(id);
                self.conn.flush().map_err(X11Error::from)?;
                self.drain_x11_events()?;
            }
        }
        Ok(())
    }

    fn needs_rebuild(&self) -> bool {
        self.resize_pending
    }

    fn pending(&self) -> Pending {
        self.damage.pending()
    }

    fn clear_damage(&mut self) {
        self.damage.clear();
        // Reset the X server's damage region before full-screen capture (StartKey) so
        // NON_EMPTY is armed for any draw occurring during or after XShmGetImage.
        if let DamageWatch::Active { id, server_dirty } = &mut self.watch {
            *server_dirty = false;
            let _ = self.conn.damage_subtract(*id, x11rb::NONE, x11rb::NONE);
            let _ = self.conn.flush();
        }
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
        self.grab_strips(&[(0, self.height)])?;
        Ok(self.shm.as_slice().to_vec())
    }

    fn capture_into(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), String> {
        self.capture_into_typed(dst, bands)
            .map_err(|e| e.to_string())
    }

    fn capture_into_typed(&mut self, dst: &mut I420, bands: &[Band]) -> Result<(), BackendError> {
        if bands.is_empty() {
            return Ok(());
        }
        let strips = merge_y_strips(bands, self.height);
        self.grab_strips(&strips)?;
        self.rows
            .convert_bands(self.shm.as_slice(), self.stride, dst, bands)
            .map_err(BackendError::from)
    }
}

/// Merges `bands`' vertical `[y0, y1)` intervals into sorted, disjoint horizontal strips
/// clamped to `0..=height`, ensuring pipelined `XShmGetImage` requests never overlap.
fn merge_y_strips(bands: &[Band], height: u32) -> Vec<(u32, u32)> {
    let mut intervals: Vec<(u32, u32)> = bands
        .iter()
        .filter_map(|b| {
            let y0 = b.y0.min(height);
            let y1 = b.y1.min(height);
            (y1 > y0 && b.x1 > b.x0).then_some((y0, y1))
        })
        .collect();
    intervals.sort_unstable_by_key(|&(y0, _)| y0);
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(intervals.len());
    for (y0, y1) in intervals {
        match merged.last_mut() {
            Some(last) if y0 <= last.1 => last.1 = last.1.max(y1),
            Some(_) | None => merged.push((y0, y1)),
        }
    }
    merged
}

fn on_screen(at: i16, len: u16, end: u32) -> (u32, u32) {
    let held = |v: i32| v.max(0).unsigned_abs().min(end);
    let at = i32::from(at);
    (held(at), held(at + i32::from(len)))
}
