//! X11 screen capture: direct XShm framebuffer read from Xvfb `-shmem`, driven by XDamage.
//!
//! Refuses startup without MIT-SHM, XDamage, XFixes, and Xvfb's shared memory framebuffer.

use super::xvfb::{self, Framebuffer, ShmBuf};
use crate::convert::{Rows, I420};
use crate::seat::Waitable;
use crate::video::capture::Capture;
use crate::video::{ActiveMap, Band, Damage, Pending};
use std::os::fd::AsFd;
use std::time::Instant;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::damage::{self, ConnectionExt as _};
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// Xvfb direct-SHM capturer driven by XDamage raw rectangles.
pub struct Capturer {
    conn: RustConnection,
    root: u32,
    pub width: u32,
    pub height: u32,
    resize_pending: bool,
    stride: usize,
    fb: ShmBuf,
    offset: usize,
    _damage: u32,
    damage: Damage,
    rows: Rows,
}

impl Capturer {
    pub fn new(display: &str, convert_threads: usize) -> Result<Self, String> {
        let (conn, screen_num) =
            RustConnection::connect(Some(display)).map_err(|e| format!("X connect: {e}"))?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )
        .map_err(|e| e.to_string())?
        .check()
        .map_err(|e| e.to_string())?;
        let geometry = conn
            .get_geometry(root)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let width = u32::from(geometry.width);
        let height = u32::from(geometry.height);
        if screen.root_depth != 24 && screen.root_depth != 32 {
            return Err(format!("unsupported root depth {}", screen.root_depth));
        }
        conn.extension_information(shm::X11_EXTENSION_NAME)
            .map_err(|e| e.to_string())?
            .ok_or("no MIT-SHM")?;
        conn.shm_query_version()
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        conn.damage_query_version(1, 1)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        conn.xfixes_query_version(5, 0)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let Framebuffer { fb, offset, stride } =
            xvfb::xserver_pid(display).and_then(|pid| xvfb::framebuffer(pid, width, height))?;
        log::info!(
            "capturing directly from Xvfb framebuffer (shmid {})",
            fb.shmid
        );
        let damage = conn.generate_id().map_err(|e| e.to_string())?;
        conn.damage_create(damage, root, damage::ReportLevel::RAW_RECTANGLES)
            .map_err(|e| e.to_string())?;
        conn.flush().map_err(|e| e.to_string())?;
        Ok(Self {
            conn,
            root,
            width,
            height,
            resize_pending: false,
            stride,
            fb,
            offset,
            _damage: damage,
            damage: Damage::new(width, height),
            rows: Rows::new(convert_threads)?,
        })
    }

    fn pixels(&self) -> &[u8] {
        let image = self.fb.as_slice();
        &image[self.offset..self.offset + self.stride * (self.height as usize)]
    }

    fn snapshot_grabbed(&mut self) -> Result<Vec<u8>, String> {
        self.conn
            .get_input_focus()
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        self.pump()?;
        let (row, h) = (self.width as usize * 4, self.height as usize);
        let mut out = Vec::with_capacity(row * h);
        for line in self.pixels().chunks_exact(self.stride).take(h) {
            out.extend_from_slice(&line[..row]);
        }
        Ok(out)
    }
}

impl Capture for Capturer {
    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn fd(&self) -> Waitable<'_> {
        self.conn.stream().as_fd()
    }

    fn pump(&mut self) -> Result<(), String> {
        while let Some(ev) = self.conn.poll_for_event().map_err(|e| e.to_string())? {
            if let Event::ConfigureNotify(e) = &ev {
                if e.window == self.root
                    && (u32::from(e.width), u32::from(e.height)) != (self.width, self.height)
                {
                    self.resize_pending = true;
                }
            }
            if let Event::DamageNotify(e) = ev {
                let (top, bot) = on_screen(e.area.y, e.area.height, self.height);
                let (left, right) = on_screen(e.area.x, e.area.width, self.width);
                if bot > top && right > left {
                    self.damage.add_rect(left, top, right, bot, Instant::now());
                }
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
        self.conn.grab_server().map_err(|e| e.to_string())?;
        let shot = self.snapshot_grabbed();
        self.conn.ungrab_server().map_err(|e| e.to_string())?;
        self.conn.flush().map_err(|e| e.to_string())?;
        shot
    }

    fn grab(&mut self, _band: Band) -> Result<(), String> {
        Ok(())
    }

    fn convert(&self, dst: &mut I420, band: Band) -> Result<(), String> {
        self.rows.convert(
            self.pixels(),
            self.stride,
            dst,
            band.x0 as usize,
            band.y0 as usize,
            band.x1 as usize,
            band.y1 as usize,
        )
    }
}

fn on_screen(at: i16, len: u16, end: u32) -> (u32, u32) {
    let held = |v: i32| v.max(0).unsigned_abs().min(end);
    let at = i32::from(at);
    (held(at), held(at + i32::from(len)))
}
