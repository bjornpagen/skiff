//! Direct read-only SysV SHM attachment to Xvfb's `-shmem` XWD framebuffer.

/// SysV shared-memory segment attached to this process; detached on drop.
pub(crate) struct ShmBuf {
    ptr: *mut u8,
    len: usize,
    pub shmid: i32,
}

unsafe impl Send for ShmBuf {}

impl ShmBuf {
    fn attach(shmid: i32, len: usize, flags: libc::c_int) -> Result<Self, String> {
        // SAFETY: shmat attaches SysV shared memory or returns -1.
        let ptr = unsafe { libc::shmat(shmid, std::ptr::null(), flags) };
        if ptr as isize == -1 {
            return Err(format!(
                "shmat {shmid}: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self {
            ptr: ptr.cast(),
            len,
            shmid,
        })
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        // SAFETY: mapped for `len` bytes until Drop detaches.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for ShmBuf {
    fn drop(&mut self) {
        // SAFETY: pointer obtained from `shmat`, detached once.
        unsafe { libc::shmdt(self.ptr.cast()) };
    }
}

/// Attached Xvfb framebuffer segment with XWD pixel offset and row stride.
pub(crate) struct Framebuffer {
    pub fb: ShmBuf,
    pub offset: usize,
    pub stride: usize,
}

/// Resolves the PID of the local X server for `display` from `/tmp/.X<N>-lock`.
pub(crate) fn xserver_pid(display: &str) -> Result<u32, String> {
    let n = match display.rsplit_once(':') {
        Some((_, after)) => match after.split_once('.') {
            Some((n, _)) => n,
            None => after,
        },
        None => return Err(format!("DISPLAY={display:?} names no display")),
    };
    let n: u32 = n
        .parse()
        .map_err(|_| format!("DISPLAY={display:?} names no display"))?;
    let lock = format!("/tmp/.X{n}-lock");
    let pid = std::fs::read_to_string(&lock).map_err(|e| format!("{lock}: {e}"))?;
    pid.trim()
        .parse()
        .map_err(|_| format!("{lock} holds no pid: {pid:?}"))
}

fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]])
}

const XWD_HEADER_SIZE: usize = 0;
const XWD_FILE_VERSION: usize = 1;
const XWD_PIXMAP_WIDTH: usize = 4;
const XWD_PIXMAP_HEIGHT: usize = 5;
const XWD_BITS_PER_PIXEL: usize = 11;
const XWD_BYTES_PER_LINE: usize = 12;
const XWD_NCOLORS: usize = 19;
const XWD_VERSION: u32 = 7;
const XWD_COLOR: usize = 12;

/// Attaches the 32-bit XWD shared-memory framebuffer owned by Xvfb `pid`.
pub(crate) fn framebuffer(pid: u32, width: u32, height: u32) -> Result<Framebuffer, String> {
    const TABLE: &str = "/proc/sysvipc/shm";
    let table = std::fs::read_to_string(TABLE).map_err(|e| format!("{TABLE}: {e}"))?;
    let rows = table
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().collect::<Vec<_>>());
    rows.filter_map(|f| {
        let shmid = f.get(1)?.parse::<i32>().ok()?;
        let size = f.get(3)?.parse::<usize>().ok()?;
        let cpid = f.get(4)?.parse::<u32>().ok()?;
        (cpid == pid && size >= (width * height * 4) as usize).then_some((shmid, size))
    })
    .find_map(|(shmid, size)| {
        let fb = ShmBuf::attach(shmid, size, libc::SHM_RDONLY).ok()?;
        let b = fb.as_slice();
        let (w, h, bpp, bpl) = (
            be32(b, XWD_PIXMAP_WIDTH),
            be32(b, XWD_PIXMAP_HEIGHT),
            be32(b, XWD_BITS_PER_PIXEL),
            be32(b, XWD_BYTES_PER_LINE) as usize,
        );
        let offset = be32(b, XWD_HEADER_SIZE) as usize + be32(b, XWD_NCOLORS) as usize * XWD_COLOR;
        let fits = be32(b, XWD_FILE_VERSION) == XWD_VERSION
            && w >= width
            && h >= height
            && bpp == 32
            && bpl >= (w * 4) as usize
            && offset + bpl * h as usize <= size;
        fits.then_some(Framebuffer {
            fb,
            offset,
            stride: bpl,
        })
    })
    .ok_or_else(|| format!("no segment of pid {pid} (Xvfb run without -shmem?) holds the screen"))
}
