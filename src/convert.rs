//! Unified pixel color representation, I420 picture storage, and parallel BGRX -> I420
//! conversion through libyuv, split across threads by row bands.

/// Closed color representation shared by `I420` initialization, `libyuv` conversion, and
/// `av1::color` CICP sequence-header signaling. Changing the pipeline's color space updates
/// this single enum and forces exhaustive updates across every consumer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    /// 8-bit sRGB primaries & transfer, BT.601 matrix, full range `[0..=255]` (`libyuv::ARGBToJ420`).
    /// Preserves all 256 gray levels 1:1 (`#000000 -> Y=0`, `#ffffff -> Y=255`, neutral UV=128)
    /// and uses libyuv's NEON DotProd / I8MM / SVE2 / AVX2 kernels (present in Ubuntu 26.04's
    /// `libyuv-dev 0.0.1922`, which does not yet ship `ARGBToI420Matrix` / `kArgbF709Constants`).
    SrgbFullBt601,
}

/// The pipeline's one color space.
pub const COLOR: ColorSpace = ColorSpace::SrgbFullBt601;

impl ColorSpace {
    /// Neutral black luma sample for uninitialized picture storage.
    pub const fn black_y(self) -> u8 {
        match self {
            ColorSpace::SrgbFullBt601 => 0,
        }
    }

    /// Neutral achromatic chroma sample (`Cb = Cr = 128`).
    pub const fn neutral_uv(self) -> u8 {
        match self {
            ColorSpace::SrgbFullBt601 => 128,
        }
    }
}

#[cfg(target_os = "linux")]
extern "C" {
    fn ARGBToJ420(
        src_argb: *const u8,
        src_stride_argb: i32,
        dst_yj: *mut u8,
        dst_stride_yj: i32,
        dst_uj: *mut u8,
        dst_stride_uj: i32,
        dst_vj: *mut u8,
        dst_stride_vj: i32,
        width: i32,
        height: i32,
    ) -> i32;
}

/// Minimum pixel rows per conversion worker band before fanning out to additional threads.
///
/// @limitKind provisional
/// @owner voxl: src/convert.rs (Rows::convert)
/// @unit pixel rows
/// @scope one dirty band split across the persistent conversion workers
/// @guards waking worker threads over `mpsc::sync_channel` for sub-64-row bands (e.g. a
///   single blinking terminal line) costs more synchronization latency than converting inline
/// @measure benchmark `Rows::convert` on metis-box across 16, 32, 64, 128 row bands on 8 workers
/// @origin carried from the initial `Rows::convert` implementation (8a2e301)
/// @recorded 2026-12-09
#[cfg(target_os = "linux")]
const MIN_ROWS_PER_WORKER: usize = 64;

#[derive(Clone)]
pub struct I420 {
    pub width: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

impl I420 {
    pub fn new(width: usize, height: usize) -> Self {
        let cw = width.div_ceil(2);
        let ch = height.div_ceil(2);
        I420 {
            width,
            y: vec![COLOR.black_y(); width * height],
            u: vec![COLOR.neutral_uv(); cw * ch],
            v: vec![COLOR.neutral_uv(); cw * ch],
        }
    }

    pub fn stride_uv(&self) -> usize {
        self.width.div_ceil(2)
    }
}

/// Threads that convert bands of rows of a capture, started once with their capturer and
/// kept: a capture starts no thread. The thread that asks converts a band itself.
#[cfg(target_os = "linux")]
pub struct Rows {
    workers: Vec<Worker>,
}

#[cfg(target_os = "linux")]
struct Worker {
    task: std::sync::mpsc::SyncSender<Band>,
    done: std::sync::mpsc::Receiver<()>,
}

/// Minimum sub-rect width in pixels before fanning out conversion rows across workers.
///
/// @limitKind provisional
/// @owner voxl: src/convert.rs (`Rows::convert`)
/// @unit pixels
/// @scope horizontal width of one dirty band before waking worker threads
/// @guards waking worker threads over `mpsc::sync_channel` for narrow bands (e.g. a
///   vertical scrollbar or cursor column) costs more synchronization latency than converting inline
/// @measure benchmark `Rows::convert` on metis-box across 64, 128, 256, 512 px sub-rect widths
/// @origin added with `[x0..x1)` sub-rect conversion (2026-12-09)
/// @recorded 2026-12-09
#[cfg(target_os = "linux")]
const MIN_WIDTH_FOR_WORKERS: usize = 256;

/// Rows `a..b`, columns `x0..x1` of a BGRX picture at `src` (`src_stride` bytes a row) into
/// an I420 one of width `w` (chroma rows `suv` bytes): raw pointers, valid while
/// `Rows::convert`, which holds the two pictures borrowed, waits for every band it handed out.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
struct Band {
    src: *const u8,
    src_stride: usize,
    y: *mut u8,
    u: *mut u8,
    v: *mut u8,
    w: usize,
    suv: usize,
    x0: usize,
    x1: usize,
    a: usize,
    b: usize,
}

// SAFETY: a band's pointers are to pictures `Rows::convert` keeps borrowed until the band
// is done, and bands of one call write disjoint rows.
#[cfg(target_os = "linux")]
unsafe impl Send for Band {}

#[cfg(target_os = "linux")]
impl Band {
    /// SAFETY: the pointers are valid for the band's rows/columns, which nothing else writes.
    unsafe fn run(self) {
        let Band {
            src,
            src_stride,
            y,
            u,
            v,
            w,
            suv,
            x0,
            x1,
            a,
            b,
        } = self;
        match COLOR {
            ColorSpace::SrgbFullBt601 => unsafe {
                ARGBToJ420(
                    src.add(a * src_stride + x0 * 4),
                    src_stride as i32,
                    y.add(a * w + x0),
                    w as i32,
                    u.add((a / 2) * suv + (x0 / 2)),
                    suv as i32,
                    v.add((a / 2) * suv + (x0 / 2)),
                    suv as i32,
                    (x1 - x0) as i32,
                    (b - a) as i32,
                );
            },
        }
    }
}

#[cfg(target_os = "linux")]
impl Rows {
    /// `threads` in all: the caller's own and `threads - 1` workers.
    pub fn new(threads: usize) -> Result<Rows, String> {
        let workers = (1..threads.max(1))
            .map(|_| {
                let (task, tasks) = std::sync::mpsc::sync_channel::<Band>(1);
                let (finished, done) = std::sync::mpsc::sync_channel::<()>(1);
                std::thread::Builder::new()
                    .name("convert".into())
                    .spawn(move || {
                        while let Ok(band) = tasks.recv() {
                            // SAFETY: as `Band` says; the asker waits for `finished`.
                            unsafe { band.run() };
                            if finished.send(()).is_err() {
                                return;
                            }
                        }
                    })
                    .map_err(|e| format!("no conversion thread: {e}"))?;
                Ok(Worker { task, done })
            })
            .collect::<Result<_, String>>()?;
        Ok(Rows { workers })
    }

    /// Converts pixels `[x0, x1) x [y0, y1)` (`x0` and `y0` even-aligned for 4:2:0) of `src`
    /// into `dst`, fanning out across workers when the band is wide and tall enough to amortize
    /// channel wakes.
    pub fn convert(
        &self,
        src: &[u8],
        src_stride: usize,
        dst: &mut I420,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
    ) -> Result<(), String> {
        let rows = y1.saturating_sub(y0);
        let cols = x1.saturating_sub(x0);
        if rows == 0 || cols == 0 {
            return Ok(());
        }
        debug_assert!(x0 & 1 == 0 && y0 & 1 == 0);
        let max_workers = if cols >= MIN_WIDTH_FOR_WORKERS {
            (rows / MIN_ROWS_PER_WORKER).max(1)
        } else {
            1
        };
        let n = (self.workers.len() + 1).clamp(1, max_workers);
        let chunk = (rows.div_ceil(n) + 1) & !1;
        let (y, u, v) = (dst.y.as_mut_ptr(), dst.u.as_mut_ptr(), dst.v.as_mut_ptr());
        let (w, suv) = (dst.width, dst.stride_uv());
        let band = |a: usize, b: usize| Band {
            src: src.as_ptr(),
            src_stride,
            y,
            u,
            v,
            w,
            suv,
            x0,
            x1,
            a,
            b,
        };
        let mut handed = 0;
        let mut a = y0;
        let mut failed = None;
        while a < y1 {
            let b = (a + chunk).min(y1);
            match (b == y1, self.workers.get(handed)) {
                (false, Some(w)) => match w.task.send(band(a, b)) {
                    Ok(()) => handed += 1,
                    Err(_) => {
                        failed = Some("a conversion thread has ended");
                        break;
                    }
                },
                // The last band, or one past the workers: this thread's own.
                (true, _) | (false, None) => {
                    // SAFETY: `src` and `dst` are borrowed for the call, and no worker
                    // writes these rows.
                    unsafe { band(a, b).run() };
                }
            }
            a = b;
        }
        // Every band handed out is done before the pictures are let go.
        for w in &self.workers[..handed] {
            if w.done.recv().is_err() {
                failed = Some("a conversion thread has ended");
            }
        }
        match failed {
            None => Ok(()),
            Some(why) => Err(why.into()),
        }
    }
}
