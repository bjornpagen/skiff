//! Unified pixel color representation, invariant-preserving I420 picture storage,
//! parallel BGRX -> full-range BT.601 I420 conversion (libyuv on Linux, Accelerate/vImage on
//! macOS), and NV12 (`420f`) -> I420 de-interleaving.

use crate::video::Band;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;

#[derive(Debug, thiserror::Error)]
pub enum ConvertError {
    #[error("{kind} [{x0}..{x1})x[{y0}..{y1}) out of bounds for {width}x{height}")]
    Bounds {
        kind: &'static str,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        width: usize,
        height: usize,
    },
    #[error("{kind} origin ({x0}, {y0}) must be even-aligned for 4:2:0")]
    Alignment {
        kind: &'static str,
        x0: usize,
        y0: usize,
    },
    #[error("convert {name} {val} exceeds i32::MAX")]
    Range { name: &'static str, val: usize },
    #[error("{0} row bytes overflow")]
    RowOverflow(&'static str),
    #[error("{0} size overflow")]
    SizeOverflow(&'static str),
    #[cfg(test)]
    #[error("NV12 Y stride {src_y_stride} smaller than band x1 {x1}")]
    YStride { src_y_stride: usize, x1: usize },
    #[error("{name} {stride} smaller than required {needed}")]
    Stride {
        name: &'static str,
        stride: usize,
        needed: usize,
    },
    #[error("{name} length {len} smaller than required {needed}")]
    Length {
        name: &'static str,
        len: usize,
        needed: usize,
    },
    #[error("no conversion thread: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("a conversion thread has ended")]
    WorkerEnded,
    #[cfg(target_os = "linux")]
    #[error("libyuv ARGBToJ420 failed: {0}")]
    Libyuv(i32),
    #[cfg(target_os = "macos")]
    #[error("vImageConvert_ARGBToYpCbCr_GenerateConversion failed: {0}")]
    VImageSetup(isize),
    #[cfg(target_os = "macos")]
    #[error("vImageConvert_ARGB8888To420Yp8_Cb8_Cr8 failed: {0}")]
    VImageConvert(isize),
}

/// Closed color representation shared by `I420` initialization, pixel conversion, and
/// `av1::color` CICP sequence-header signaling. Changing the pipeline's color space updates
/// this single enum and forces exhaustive updates across every consumer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    /// 8-bit sRGB primaries & transfer, BT.601 matrix, full range `[0..=255]`.
    /// Preserves all 256 gray levels 1:1 (`#000000 -> Y=0`, `#ffffff -> Y=255`, neutral UV=128)
    /// and uses `libyuv::ARGBToJ420` on Linux and Apple `Accelerate`/`vImage` on macOS.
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

/// Minimum pixel rows per conversion worker band before fanning out to additional threads.
///
/// @limitKind provisional
/// @owner skiff: src/convert.rs (`Rows::convert_bands`)
/// @unit pixel rows
/// @scope dirty bands split across the persistent conversion workers
/// @guards waking worker threads over `mpsc::sync_channel` for sub-64-row bands (e.g. a
///   single blinking terminal line) costs more synchronization latency than converting inline
/// @measure benchmark `Rows::convert_bands` across 16, 32, 64, 128 row bands on 8 workers
/// @origin carried from the initial `Rows::convert` implementation (8a2e301)
/// @recorded 2026-12-09
const MIN_ROWS_PER_WORKER: usize = 64;

/// Minimum sub-rect width in pixels before fanning out conversion rows across workers.
///
/// @limitKind provisional
/// @owner skiff: src/convert.rs (`Rows::convert_bands`)
/// @unit pixels
/// @scope horizontal width of one dirty band before waking worker threads
/// @guards waking worker threads over `mpsc::sync_channel` for narrow bands (e.g. a
///   vertical scrollbar or cursor column) costs more synchronization latency than converting inline
/// @measure benchmark `Rows::convert_bands` across 64, 128, 256, 512 px sub-rect widths
/// @origin added with `[x0..x1)` sub-rect conversion (2026-12-09)
/// @recorded 2026-12-09
const MIN_WIDTH_FOR_WORKERS: usize = 256;

/// Minimum pixel area per worker slice to amortize a single worker-pool barrier wakeup.
const MIN_PIXELS_PER_WORKER: usize = MIN_ROWS_PER_WORKER * MIN_WIDTH_FOR_WORKERS;

/// Invariant-preserving planar 4:2:0 YCbCr picture buffer (`I420`).
///
/// Plane buffers are encapsulated so safe callers can never desynchronize plane lengths from
/// `(width, height)`, preventing out-of-bounds writes in C FFI conversion kernels.
#[derive(Clone)]
pub struct I420 {
    width: usize,
    height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

impl I420 {
    pub fn new(width: usize, height: usize) -> Self {
        let cw = width.div_ceil(2);
        let ch = height.div_ceil(2);
        let y_len = width
            .checked_mul(height)
            .expect("I420 luma plane byte count overflow");
        let uv_len = cw
            .checked_mul(ch)
            .expect("I420 chroma plane byte count overflow");
        I420 {
            width,
            height,
            y: vec![COLOR.black_y(); y_len],
            u: vec![COLOR.neutral_uv(); uv_len],
            v: vec![COLOR.neutral_uv(); uv_len],
        }
    }

    pub const fn width(&self) -> usize {
        self.width
    }

    pub const fn height(&self) -> usize {
        self.height
    }

    pub const fn stride_y(&self) -> usize {
        self.width
    }

    pub const fn stride_uv(&self) -> usize {
        self.width.div_ceil(2)
    }

    pub const fn chroma_height(&self) -> usize {
        self.height.div_ceil(2)
    }

    pub fn y(&self) -> &[u8] {
        &self.y
    }

    pub fn u(&self) -> &[u8] {
        &self.u
    }

    pub fn v(&self) -> &[u8] {
        &self.v
    }

    pub fn y_mut(&mut self) -> &mut [u8] {
        &mut self.y
    }

    pub fn u_mut(&mut self) -> &mut [u8] {
        &mut self.u
    }

    pub fn v_mut(&mut self) -> &mut [u8] {
        &mut self.v
    }

    pub fn planes_mut(&mut self) -> (&mut [u8], &mut [u8], &mut [u8]) {
        (&mut self.y, &mut self.u, &mut self.v)
    }
}

/// Converts bi-planar full-range NV12 (`420f`: luma plane `src_y` + interleaved CbCr plane
/// `src_uv`) into planar `dst` across all requested `bands`.
///
/// Validates all coordinates, even 4:2:0 alignment, strides, and slice bounds before copying.
#[cfg(test)]
pub fn convert_nv12_to_i420(
    src_y: &[u8],
    src_y_stride: usize,
    src_uv: &[u8],
    src_uv_stride: usize,
    dst: &mut I420,
    bands: &[Band],
) -> Result<(), ConvertError> {
    let w = dst.width;
    let h = dst.height;
    let suv = dst.stride_uv();

    // Validate all bands up front before mutating `dst`.
    for band in bands {
        let (x0, y0, x1, y1) = (
            band.x0 as usize,
            band.y0 as usize,
            band.x1 as usize,
            band.y1 as usize,
        );
        if x0 > x1 || y0 > y1 || x1 > w || y1 > h {
            return Err(ConvertError::Bounds {
                kind: "NV12 band",
                x0,
                y0,
                x1,
                y1,
                width: w,
                height: h,
            });
        }
        if x0 == x1 || y0 == y1 {
            continue;
        }
        if (x0 & 1) != 0 || (y0 & 1) != 0 {
            return Err(ConvertError::Alignment {
                kind: "NV12 band",
                x0,
                y0,
            });
        }
        if src_y_stride < x1 {
            return Err(ConvertError::YStride { src_y_stride, x1 });
        }
        let y_need = (y1 - 1)
            .checked_mul(src_y_stride)
            .and_then(|o| o.checked_add(x1))
            .ok_or(ConvertError::SizeOverflow("NV12 Y plane"))?;
        if src_y.len() < y_need {
            return Err(ConvertError::Length {
                name: "NV12 Y buffer",
                len: src_y.len(),
                needed: y_need,
            });
        }
        let cx1 = x1.div_ceil(2);
        let cy1 = y1.div_ceil(2);
        let uv_row_bytes = cx1
            .checked_mul(2)
            .ok_or(ConvertError::RowOverflow("NV12 UV"))?;
        if src_uv_stride < uv_row_bytes {
            return Err(ConvertError::Stride {
                name: "NV12 UV stride",
                stride: src_uv_stride,
                needed: uv_row_bytes,
            });
        }
        let uv_need = (cy1 - 1)
            .checked_mul(src_uv_stride)
            .and_then(|o| o.checked_add(uv_row_bytes))
            .ok_or(ConvertError::SizeOverflow("NV12 UV plane"))?;
        if src_uv.len() < uv_need {
            return Err(ConvertError::Length {
                name: "NV12 UV buffer",
                len: src_uv.len(),
                needed: uv_need,
            });
        }
    }

    let (dst_y, dst_u, dst_v) = dst.planes_mut();
    for band in bands {
        let (x0, y0, x1, y1) = (
            band.x0 as usize,
            band.y0 as usize,
            band.x1 as usize,
            band.y1 as usize,
        );
        if x0 == x1 || y0 == y1 {
            continue;
        }
        for row in y0..y1 {
            let src_row = &src_y[row * src_y_stride + x0..row * src_y_stride + x1];
            let dst_row = &mut dst_y[row * w + x0..row * w + x1];
            dst_row.copy_from_slice(src_row);
        }
        let cx0 = x0 / 2;
        let cx1 = x1.div_ceil(2);
        let cy0 = y0 / 2;
        let cy1 = y1.div_ceil(2);
        for cy in cy0..cy1 {
            let uv_row = &src_uv[cy * src_uv_stride + cx0 * 2..cy * src_uv_stride + cx1 * 2];
            let u_row = &mut dst_u[cy * suv + cx0..cy * suv + cx1];
            let v_row = &mut dst_v[cy * suv + cx0..cy * suv + cx1];
            for ((pair, u_out), v_out) in uv_row
                .as_chunks::<2>()
                .0
                .iter()
                .zip(u_row.iter_mut())
                .zip(v_row.iter_mut())
            {
                *u_out = pair[0];
                *v_out = pair[1];
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{ColorSpace, ConvertError, ConvertJob, COLOR};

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

    /// SAFETY: all pointers, strides, and dimensions in `job` have been validated in bounds
    /// and non-overlapping with any concurrent worker band.
    pub(super) unsafe fn convert_bgrx_to_i420(job: ConvertJob) -> Result<(), ConvertError> {
        let ConvertJob {
            src,
            src_stride,
            y,
            u,
            v,
            stride_y,
            stride_uv,
            x0,
            y0,
            cols,
            rows,
        } = job;
        match COLOR {
            ColorSpace::SrgbFullBt601 => {
                let rc = ARGBToJ420(
                    src.add(y0 * src_stride + x0 * 4),
                    src_stride as i32,
                    y.add(y0 * stride_y + x0),
                    stride_y as i32,
                    u.add((y0 / 2) * stride_uv + (x0 / 2)),
                    stride_uv as i32,
                    v.add((y0 / 2) * stride_uv + (x0 / 2)),
                    stride_uv as i32,
                    cols as i32,
                    rows as i32,
                );
                if rc != 0 {
                    return Err(ConvertError::Libyuv(rc));
                }
                Ok(())
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{ColorSpace, ConvertError, ConvertJob, COLOR};
    use std::ffi::c_void;
    use std::sync::OnceLock;

    type VImageError = isize;
    type VImageFlags = u32;
    type VImageArgbType = u32;
    type VImageYpCbCrType = u32;

    const KV_IMAGE_NO_ERROR: VImageError = 0;
    const KV_IMAGE_DO_NOT_TILE: VImageFlags = 16;
    const KV_IMAGE_ARGB8888: VImageArgbType = 0;
    const KV_IMAGE_420_YP8_CB8_CR8: VImageYpCbCrType = 3;

    /// Permute map mapping BGRA/BGRX (`[B, G, R, X]`) to vImage's ARGB channel order.
    const PERMUTE_BGRX: [u8; 4] = [3, 2, 1, 0];

    #[repr(C)]
    struct VImageBuffer {
        data: *mut c_void,
        height: usize,
        width: usize,
        row_bytes: usize,
    }

    #[repr(C)]
    struct VImageArgbToYpCbCrMatrix {
        r_yp: f32,
        g_yp: f32,
        b_yp: f32,
        r_cb: f32,
        g_cb: f32,
        b_cb_r_cr: f32,
        g_cr: f32,
        b_cr: f32,
    }

    #[repr(C, align(16))]
    #[derive(Clone, Copy)]
    struct VImageArgbToYpCbCr {
        opaque: [u8; 128],
    }

    // SAFETY: per Apple vImage docs, an initialized `vImage_ARGBToYpCbCr` is immutable and
    // safe to share across threads concurrently.
    unsafe impl Send for VImageArgbToYpCbCr {}
    unsafe impl Sync for VImageArgbToYpCbCr {}

    #[repr(C)]
    struct VImageYpCbCrPixelRange {
        yp_bias: i32,
        cbcr_bias: i32,
        yp_range_max: i32,
        cbcr_range_max: i32,
        yp_max: i32,
        yp_min: i32,
        cbcr_max: i32,
        cbcr_min: i32,
    }

    extern "C" {
        static kvImage_ARGBToYpCbCrMatrix_ITU_R_601_4: *const VImageArgbToYpCbCrMatrix;

        fn vImageConvert_ARGBToYpCbCr_GenerateConversion(
            matrix: *const VImageArgbToYpCbCrMatrix,
            pixel_range: *const VImageYpCbCrPixelRange,
            out_info: *mut VImageArgbToYpCbCr,
            in_argb_type: VImageArgbType,
            out_ypcbcr_type: VImageYpCbCrType,
            flags: VImageFlags,
        ) -> VImageError;

        fn vImageConvert_ARGB8888To420Yp8_Cb8_Cr8(
            src: *const VImageBuffer,
            dest_yp: *const VImageBuffer,
            dest_cb: *const VImageBuffer,
            dest_cr: *const VImageBuffer,
            info: *const VImageArgbToYpCbCr,
            permute_map: *const u8,
            flags: VImageFlags,
        ) -> VImageError;
    }

    static FULL_RANGE_BT601: OnceLock<Result<VImageArgbToYpCbCr, VImageError>> = OnceLock::new();

    fn bt601_full_info() -> Result<&'static VImageArgbToYpCbCr, ConvertError> {
        FULL_RANGE_BT601
            .get_or_init(|| {
                let range = VImageYpCbCrPixelRange {
                    yp_bias: 0,
                    cbcr_bias: 128,
                    yp_range_max: 255,
                    cbcr_range_max: 255,
                    yp_max: 255,
                    yp_min: 0,
                    cbcr_max: 255,
                    cbcr_min: 0,
                };
                let mut info = VImageArgbToYpCbCr { opaque: [0u8; 128] };
                // SAFETY: `kvImage_ARGBToYpCbCrMatrix_ITU_R_601_4` is a framework-provided
                // constant matrix pointer; `range` and `info` are valid stack structs.
                let err = unsafe {
                    vImageConvert_ARGBToYpCbCr_GenerateConversion(
                        kvImage_ARGBToYpCbCrMatrix_ITU_R_601_4,
                        &range,
                        &mut info,
                        KV_IMAGE_ARGB8888,
                        KV_IMAGE_420_YP8_CB8_CR8,
                        0,
                    )
                };
                if err != KV_IMAGE_NO_ERROR {
                    return Err(err);
                }
                Ok(info)
            })
            .as_ref()
            .map_err(|&status| ConvertError::VImageSetup(status))
    }

    /// Computes exact full-range BT.601 Y/Cb/Cr for one pixel `[B, G, R, _]`, used only for
    /// trailing 1-pixel right/bottom edges when dimensions are odd.
    #[inline]
    fn bgrx_to_full_bt601(b: u8, g: u8, r: u8) -> (u8, u8, u8) {
        let (rf, gf, bf) = (f32::from(r), f32::from(g), f32::from(b));
        let y = (0.299 * rf + 0.587 * gf + 0.114 * bf)
            .round()
            .clamp(0.0, 255.0) as u8;
        let cb = (128.0 - 0.168_736 * rf - 0.331_264 * gf + 0.5 * bf)
            .round()
            .clamp(0.0, 255.0) as u8;
        let cr = (128.0 + 0.5 * rf - 0.418_688 * gf - 0.081_312 * bf)
            .round()
            .clamp(0.0, 255.0) as u8;
        (y, cb, cr)
    }

    /// SAFETY: all pointers, strides, and dimensions in `job` have been validated in bounds
    /// and non-overlapping with any concurrent worker band.
    pub(super) unsafe fn convert_bgrx_to_i420(job: ConvertJob) -> Result<(), ConvertError> {
        let ConvertJob {
            src,
            src_stride,
            y,
            u,
            v,
            stride_y,
            stride_uv,
            x0,
            y0,
            cols,
            rows,
        } = job;
        match COLOR {
            ColorSpace::SrgbFullBt601 => {
                let info = bt601_full_info()?;
                let even_cols = cols & !1;
                let even_rows = rows & !1;

                if even_cols > 0 && even_rows > 0 {
                    let src_buf = VImageBuffer {
                        data: src.add(y0 * src_stride + x0 * 4) as *mut c_void,
                        height: even_rows,
                        width: even_cols,
                        row_bytes: src_stride,
                    };
                    let yp_buf = VImageBuffer {
                        data: y.add(y0 * stride_y + x0).cast(),
                        height: even_rows,
                        width: even_cols,
                        row_bytes: stride_y,
                    };
                    let cb_buf = VImageBuffer {
                        data: u.add((y0 / 2) * stride_uv + (x0 / 2)).cast(),
                        height: even_rows / 2,
                        width: even_cols / 2,
                        row_bytes: stride_uv,
                    };
                    let cr_buf = VImageBuffer {
                        data: v.add((y0 / 2) * stride_uv + (x0 / 2)).cast(),
                        height: even_rows / 2,
                        width: even_cols / 2,
                        row_bytes: stride_uv,
                    };
                    let err = vImageConvert_ARGB8888To420Yp8_Cb8_Cr8(
                        &src_buf,
                        &yp_buf,
                        &cb_buf,
                        &cr_buf,
                        info,
                        PERMUTE_BGRX.as_ptr(),
                        KV_IMAGE_DO_NOT_TILE,
                    );
                    if err != KV_IMAGE_NO_ERROR {
                        return Err(ConvertError::VImageConvert(err));
                    }
                }

                // Trailing odd right column (for rows `y0..y0 + even_rows`).
                if cols > even_cols && even_rows > 0 {
                    let x = x0 + even_cols;
                    let cx = x / 2;
                    let mut r = 0;
                    while r < even_rows {
                        let py0 = y0 + r;
                        let py1 = py0 + 1;
                        let p0 = src.add(py0 * src_stride + x * 4);
                        let p1 = src.add(py1 * src_stride + x * 4);
                        let (l0, cb0, cr0) = bgrx_to_full_bt601(*p0, *p0.add(1), *p0.add(2));
                        let (l1, cb1, cr1) = bgrx_to_full_bt601(*p1, *p1.add(1), *p1.add(2));
                        *y.add(py0 * stride_y + x) = l0;
                        *y.add(py1 * stride_y + x) = l1;
                        let cy = py0 / 2;
                        *u.add(cy * stride_uv + cx) =
                            (u16::from(cb0) + u16::from(cb1)).div_ceil(2) as u8;
                        *v.add(cy * stride_uv + cx) =
                            (u16::from(cr0) + u16::from(cr1)).div_ceil(2) as u8;
                        r += 2;
                    }
                }

                // Trailing odd bottom row (for all columns `x0..x0 + cols`).
                if rows > even_rows {
                    let py = y0 + even_rows;
                    let cy = py / 2;
                    let mut c = 0;
                    while c < cols {
                        let px = x0 + c;
                        let p0 = src.add(py * src_stride + px * 4);
                        let (l0, cb0, cr0) = bgrx_to_full_bt601(*p0, *p0.add(1), *p0.add(2));
                        *y.add(py * stride_y + px) = l0;
                        let cx = px / 2;
                        if c + 1 < cols {
                            let p1 = src.add(py * src_stride + (px + 1) * 4);
                            let (l1, cb1, cr1) = bgrx_to_full_bt601(*p1, *p1.add(1), *p1.add(2));
                            *y.add(py * stride_y + px + 1) = l1;
                            *u.add(cy * stride_uv + cx) =
                                (u16::from(cb0) + u16::from(cb1)).div_ceil(2) as u8;
                            *v.add(cy * stride_uv + cx) =
                                (u16::from(cr0) + u16::from(cr1)).div_ceil(2) as u8;
                        } else {
                            *u.add(cy * stride_uv + cx) = cb0;
                            *v.add(cy * stride_uv + cx) = cr0;
                        }
                        c += 2;
                    }
                }
                Ok(())
            }
        }
    }
}

/// Persistent worker pool converting BGRX dirty bands into `I420` across threads.
///
/// All bands for a frame fan out in a single worker-pool barrier, and dropping `Rows` joins
/// every worker thread cleanly.
pub struct Rows {
    workers: Vec<Worker>,
}

struct Worker {
    task: Option<SyncSender<WorkBatch>>,
    done: Receiver<Result<(), ConvertError>>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for Rows {
    fn drop(&mut self) {
        // Close every task channel first so all workers wake and exit in parallel.
        for w in &mut self.workers {
            w.task.take();
        }
        for w in &mut self.workers {
            if let Some(handle) = w.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

/// One validated, chroma-disjoint rectangular sub-band to convert.
#[derive(Clone, Copy)]
struct ConvertJob {
    src: *const u8,
    src_stride: usize,
    y: *mut u8,
    u: *mut u8,
    v: *mut u8,
    stride_y: usize,
    stride_uv: usize,
    x0: usize,
    y0: usize,
    cols: usize,
    rows: usize,
}

// SAFETY: `ConvertJob` pointers borrow `src` and `dst` for the duration of `convert_rects`,
// guarded by `DrainGuard` so workers always finish before `src`/`dst` can drop or unwind.
unsafe impl Send for ConvertJob {}
unsafe impl Sync for ConvertJob {}

impl ConvertJob {
    /// SAFETY: pointers are valid for `[x0..x0+cols) x [y0..y0+rows)` and disjoint from all
    /// concurrently executing jobs.
    unsafe fn run(self) -> Result<(), ConvertError> {
        platform::convert_bgrx_to_i420(self)
    }
}

/// Slice of `ConvertJob`s handed to one worker for one barrier wave.
#[derive(Clone, Copy)]
struct WorkBatch {
    ptr: *const ConvertJob,
    len: usize,
}

// SAFETY: `WorkBatch` borrows the caller's `Vec<ConvertJob>` strictly until `DrainGuard`
// receives completion from this worker.
unsafe impl Send for WorkBatch {}

impl WorkBatch {
    /// SAFETY: `ptr..ptr+len` remains live and immutable until the worker sends completion.
    unsafe fn run(self) -> Result<(), ConvertError> {
        let jobs = std::slice::from_raw_parts(self.ptr, self.len);
        for &job in jobs {
            job.run()?;
        }
        Ok(())
    }
}

/// RAII guard ensuring every dispatched worker completes before borrowed `jobs`, `src`, or
/// `dst` can go out of scope — even if the calling thread unwinds on panic.
struct DrainGuard<'a> {
    workers: &'a [Worker],
    handed: usize,
    error: Option<ConvertError>,
}

impl<'a> DrainGuard<'a> {
    fn new(workers: &'a [Worker]) -> Self {
        Self {
            workers,
            handed: 0,
            error: None,
        }
    }

    fn record_error(&mut self, err: ConvertError) {
        if self.error.is_none() {
            self.error = Some(err);
        }
    }

    fn drain_now(&mut self) {
        for w in &self.workers[..self.handed] {
            match w.done.recv() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => self.record_error(e),
                Err(_) => self.record_error(ConvertError::WorkerEnded),
            }
        }
        self.handed = 0;
    }

    fn finish(mut self) -> Result<(), ConvertError> {
        self.drain_now();
        match self.error.take() {
            None => Ok(()),
            Some(err) => Err(err),
        }
    }
}

impl Drop for DrainGuard<'_> {
    fn drop(&mut self) {
        self.drain_now();
    }
}

#[derive(Clone, Copy)]
struct ValidRect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl ValidRect {
    fn cols(self) -> usize {
        self.x1 - self.x0
    }

    fn rows(self) -> usize {
        self.y1 - self.y0
    }

    fn pixels(self) -> usize {
        self.cols() * self.rows()
    }

    /// True iff `self` and `other` touch disjoint 4:2:0 luma AND chroma coordinates.
    fn chroma_disjoint(self, other: Self) -> bool {
        self.y1.div_ceil(2) <= other.y0 / 2
            || other.y1.div_ceil(2) <= self.y0 / 2
            || self.x1.div_ceil(2) <= other.x0 / 2
            || other.x1.div_ceil(2) <= self.x0 / 2
    }
}

fn validate_rect(
    src: &[u8],
    src_stride: usize,
    dst: &I420,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
) -> Result<Option<ValidRect>, ConvertError> {
    if x0 > x1 || y0 > y1 || x1 > dst.width || y1 > dst.height {
        return Err(ConvertError::Bounds {
            kind: "convert rect",
            x0,
            y0,
            x1,
            y1,
            width: dst.width,
            height: dst.height,
        });
    }
    if x0 == x1 || y0 == y1 {
        return Ok(None);
    }
    if (x0 & 1) != 0 || (y0 & 1) != 0 {
        return Err(ConvertError::Alignment {
            kind: "convert",
            x0,
            y0,
        });
    }
    let cols = x1 - x0;
    let rows = y1 - y0;
    for (name, val) in [
        ("src_stride", src_stride),
        ("dst stride_y", dst.stride_y()),
        ("dst stride_uv", dst.stride_uv()),
        ("width", cols),
        ("height", rows),
    ] {
        if i32::try_from(val).is_err() {
            return Err(ConvertError::Range { name, val });
        }
    }
    let row_bytes = x1
        .checked_mul(4)
        .ok_or(ConvertError::RowOverflow("convert"))?;
    if src_stride < row_bytes {
        return Err(ConvertError::Stride {
            name: "convert src_stride",
            stride: src_stride,
            needed: row_bytes,
        });
    }
    let needed = (y1 - 1)
        .checked_mul(src_stride)
        .and_then(|o| o.checked_add(row_bytes))
        .ok_or(ConvertError::SizeOverflow("convert source"))?;
    if src.len() < needed {
        return Err(ConvertError::Length {
            name: "convert src",
            len: src.len(),
            needed,
        });
    }
    Ok(Some(ValidRect { x0, y0, x1, y1 }))
}

fn all_chroma_disjoint(rects: &[ValidRect]) -> bool {
    for i in 0..rects.len() {
        for j in (i + 1)..rects.len() {
            if !rects[i].chroma_disjoint(rects[j]) {
                return false;
            }
        }
    }
    true
}

impl Rows {
    /// `threads` in all: the caller's own thread and `threads - 1` persistent workers.
    pub fn new(threads: usize) -> Result<Rows, ConvertError> {
        let mut workers = Vec::with_capacity(threads.saturating_sub(1));
        for _ in 1..threads.max(1) {
            let (task, tasks) = mpsc::sync_channel::<WorkBatch>(1);
            let (finished, done) = mpsc::sync_channel::<Result<(), ConvertError>>(1);
            let handle = std::thread::Builder::new()
                .name("convert".into())
                .spawn(move || {
                    while let Ok(batch) = tasks.recv() {
                        // SAFETY: caller's `DrainGuard` keeps all referenced slices live until
                        // `finished` is received.
                        let res = unsafe { batch.run() };
                        if finished.send(res).is_err() {
                            return;
                        }
                    }
                })?;
            workers.push(Worker {
                task: Some(task),
                done,
                handle: Some(handle),
            });
        }
        Ok(Rows { workers })
    }

    /// Converts pixels `[x0, x1) x [y0, y1)` (`x0` and `y0` even-aligned for 4:2:0) of `src`
    /// into `dst`.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn convert(
        &self,
        src: &[u8],
        src_stride: usize,
        dst: &mut I420,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
    ) -> Result<(), ConvertError> {
        let Some(rect) = validate_rect(src, src_stride, dst, x0, y0, x1, y1)? else {
            return Ok(());
        };
        self.convert_validated(src, src_stride, dst, &[rect])
    }

    /// Converts all requested `bands` of `src` into `dst`, fanning out across the persistent
    /// worker pool in a single barrier.
    pub fn convert_bands(
        &self,
        src: &[u8],
        src_stride: usize,
        dst: &mut I420,
        bands: &[Band],
    ) -> Result<(), ConvertError> {
        if bands.is_empty() {
            return Ok(());
        }
        let mut rects = Vec::with_capacity(bands.len());
        for b in bands {
            if let Some(rect) = validate_rect(
                src,
                src_stride,
                dst,
                b.x0 as usize,
                b.y0 as usize,
                b.x1 as usize,
                b.y1 as usize,
            )? {
                rects.push(rect);
            }
        }
        if rects.is_empty() {
            return Ok(());
        }
        self.convert_validated(src, src_stride, dst, &rects)
    }

    fn convert_validated(
        &self,
        src: &[u8],
        src_stride: usize,
        dst: &mut I420,
        rects: &[ValidRect],
    ) -> Result<(), ConvertError> {
        debug_assert_eq!(dst.y.len(), dst.width * dst.height);
        debug_assert_eq!(dst.u.len(), dst.stride_uv() * dst.chroma_height());
        debug_assert_eq!(dst.v.len(), dst.stride_uv() * dst.chroma_height());

        let stride_y = dst.stride_y();
        let stride_uv = dst.stride_uv();
        let (y_ptr, u_ptr, v_ptr) = (dst.y.as_mut_ptr(), dst.u.as_mut_ptr(), dst.v.as_mut_ptr());
        let src_ptr = src.as_ptr();

        let make_job = |x0: usize, y0: usize, cols: usize, rows: usize| ConvertJob {
            src: src_ptr,
            src_stride,
            y: y_ptr,
            u: u_ptr,
            v: v_ptr,
            stride_y,
            stride_uv,
            x0,
            y0,
            cols,
            rows,
        };

        let total_pixels: usize = rects.iter().map(|r| r.pixels()).sum();
        let max_threads = (total_pixels / MIN_PIXELS_PER_WORKER).clamp(1, self.workers.len() + 1);

        // Run inline when work is small, single-threaded, or bands overlap in chroma space.
        if max_threads <= 1 || !all_chroma_disjoint(rects) {
            for r in rects {
                // SAFETY: validated bounds, sequential execution on the calling thread.
                unsafe { make_job(r.x0, r.y0, r.cols(), r.rows()).run()? };
            }
            return Ok(());
        }

        // Split tall rects along even rows so work balances across `max_threads` in one wave.
        let target_px = total_pixels
            .div_ceil(max_threads)
            .max(MIN_PIXELS_PER_WORKER);
        let mut jobs: Vec<ConvertJob> = Vec::with_capacity(rects.len().max(max_threads * 2));
        for r in rects {
            let cols = r.cols();
            let rows = r.rows();
            if rows > 2 && r.pixels() > target_px && cols >= MIN_WIDTH_FOR_WORKERS {
                let slices = r.pixels().div_ceil(target_px).min(max_threads);
                let chunk = (rows.div_ceil(slices) + 1) & !1;
                let mut a = r.y0;
                while a < r.y1 {
                    let b = (a + chunk).min(r.y1);
                    jobs.push(make_job(r.x0, a, cols, b - a));
                    a = b;
                }
            } else {
                jobs.push(make_job(r.x0, r.y0, cols, rows));
            }
        }

        // Partition `jobs` into at most `max_threads` contiguous worker batches by pixel area.
        let total_jobs = jobs.len();
        let num_waves = max_threads.min(total_jobs);
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(num_waves);
        let mut idx = 0;
        let mut remaining_px = total_pixels;
        for wave in 0..num_waves {
            let waves_left = num_waves - wave;
            if waves_left == 1 {
                ranges.push((idx, total_jobs));
                break;
            }
            let start = idx;
            let goal = remaining_px.div_ceil(waves_left);
            let mut acc = 0usize;
            while idx < total_jobs - (waves_left - 1) {
                acc += jobs[idx].cols * jobs[idx].rows;
                idx += 1;
                if acc >= goal {
                    break;
                }
            }
            remaining_px = remaining_px.saturating_sub(acc);
            ranges.push((start, idx));
        }

        // `guard` is declared AFTER `jobs` so on any unwind `guard` drops FIRST and joins
        // every dispatched worker before `jobs`, `src`, or `dst` are released.
        let mut guard = DrainGuard::new(&self.workers);
        let last = ranges.len() - 1;
        for &(start, end) in &ranges[..last] {
            let slice = &jobs[start..end];
            let batch = WorkBatch {
                ptr: slice.as_ptr(),
                len: slice.len(),
            };
            let Some(tx) = self.workers[guard.handed].task.as_ref() else {
                guard.record_error(ConvertError::WorkerEnded);
                break;
            };
            match tx.send(batch) {
                Ok(()) => guard.handed += 1,
                Err(_) => {
                    guard.record_error(ConvertError::WorkerEnded);
                    break;
                }
            }
        }

        // Caller converts the final batch itself while workers run in parallel.
        let (start, end) = ranges[last];
        for &job in &jobs[start..end] {
            // SAFETY: disjoint from all worker batches; `src`/`dst` borrowed for this call.
            if let Err(e) = unsafe { job.run() } {
                guard.record_error(e);
                break;
            }
        }

        guard.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_rect_preserves_stride_and_dimensions() {
        let dst = I420::new(8, 4);
        let Err(err) = validate_rect(&[], 24, &dst, 0, 0, 8, 4) else {
            panic!("short stride accepted")
        };
        assert!(matches!(
            err,
            ConvertError::Stride {
                stride: 24,
                needed: 32,
                ..
            }
        ));
        assert_eq!(
            err.to_string(),
            "convert src_stride 24 smaller than required 32"
        );
        assert!(matches!(
            validate_rect(&[], 32, &dst, 0, 0, 8, 5),
            Err(ConvertError::Bounds {
                y1: 5,
                height: 4,
                ..
            })
        ));
    }

    fn fill_bgrx(w: usize, h: usize, stride: usize, bgrx: [u8; 4]) -> Vec<u8> {
        let mut buf = vec![0u8; stride * h];
        for y in 0..h {
            for x in 0..w {
                let off = y * stride + x * 4;
                buf[off..off + 4].copy_from_slice(&bgrx);
            }
        }
        buf
    }

    #[test]
    fn bgrx_to_full_range_bt601_i420_exact_primaries_and_grays() {
        let rows = Rows::new(4).unwrap();
        let (w, h) = (32, 16);
        let stride = w * 4 + 16; // exercise padded row stride

        // Expected full-range BT.601 Y, U(Cb), V(Cr) values within +/-1 rounding tolerance.
        let cases = [
            ("black", [0, 0, 0, 255], (0u8, 128u8, 128u8)),
            ("white", [255, 255, 255, 255], (255, 128, 128)),
            ("red", [0, 0, 255, 255], (76, 85, 255)),
            ("green", [0, 255, 0, 255], (150, 44, 21)),
            ("blue", [255, 0, 0, 255], (29, 255, 107)),
        ];

        for (name, bgrx, (ey, eu, ev)) in cases {
            let src = fill_bgrx(w, h, stride, bgrx);
            let mut dst = I420::new(w, h);
            rows.convert(&src, stride, &mut dst, 0, 0, w, h).unwrap();
            for &y in dst.y() {
                assert!(y.abs_diff(ey) <= 1, "{name}: Y={y}, expected {ey} (±1)");
            }
            for &u in dst.u() {
                assert!(u.abs_diff(eu) <= 1, "{name}: U={u}, expected {eu} (±1)");
            }
            for &v in dst.v() {
                assert!(v.abs_diff(ev) <= 1, "{name}: V={v}, expected {ev} (±1)");
            }
        }
    }

    #[test]
    fn convert_bands_multithread_odd_sizes_and_overlapping_fallback() {
        let rows = Rows::new(4).unwrap();
        // Large frame to trigger worker fan-out (> MIN_PIXELS_PER_WORKER * 2) with odd dimensions.
        let (w, h) = (513, 257);
        let stride = w * 4 + 8;
        let src = fill_bgrx(w, h, stride, [255, 255, 255, 255]);
        let mut dst = I420::new(w, h);
        let bands = [
            Band {
                x0: 0,
                y0: 0,
                x1: w as u32,
                y1: 128,
            },
            Band {
                x0: 0,
                y0: 128,
                x1: w as u32,
                y1: h as u32,
            },
        ];
        rows.convert_bands(&src, stride, &mut dst, &bands).unwrap();
        assert!(dst.y().iter().all(|&p| p == 255));
        assert!(dst.u().iter().all(|&p| p == 128));
        assert!(dst.v().iter().all(|&p| p == 128));

        // Overlapping bands must stay sound via sequential fallback.
        let overlap = [
            Band {
                x0: 0,
                y0: 0,
                x1: 512,
                y1: 140,
            },
            Band {
                x0: 0,
                y0: 128,
                x1: 512,
                y1: 256,
            },
        ];
        let mut dst2 = I420::new(w, h);
        rows.convert_bands(&src, stride, &mut dst2, &overlap)
            .unwrap();
        assert_eq!(dst2.y()[0], 255);
    }

    #[test]
    fn convert_rejects_invalid_bounds_alignment_and_strides() {
        let rows = Rows::new(2).unwrap();
        let src = vec![0u8; 64 * 64 * 4];
        let mut dst = I420::new(64, 64);

        assert!(rows.convert(&src, 64 * 4, &mut dst, 1, 0, 64, 64).is_err());
        assert!(rows.convert(&src, 64 * 4, &mut dst, 0, 1, 64, 64).is_err());
        assert!(rows.convert(&src, 64 * 4, &mut dst, 0, 0, 66, 64).is_err());
        assert!(rows.convert(&src, 64 * 4, &mut dst, 0, 0, 64, 66).is_err());
        assert!(rows.convert(&src, 64 * 2, &mut dst, 0, 0, 64, 64).is_err());
        assert!(rows
            .convert(&src[..100], 64 * 4, &mut dst, 0, 0, 64, 64)
            .is_err());
        assert!(rows
            .convert(&src, (i32::MAX as usize) + 1, &mut dst, 0, 0, 2, 2)
            .is_err());
    }

    #[test]
    fn convert_nv12_to_i420_deinterleaves_bands_and_odd_edges() {
        let (w, h) = (7, 5);
        let y_stride = 16;
        let uv_stride = 16;
        let mut src_y = vec![0u8; y_stride * h];
        for r in 0..h {
            for c in 0..w {
                src_y[r * y_stride + c] = (r * 10 + c) as u8;
            }
        }
        let cw = w.div_ceil(2);
        let ch = h.div_ceil(2);
        let mut src_uv = vec![0u8; uv_stride * ch];
        for cy in 0..ch {
            for cx in 0..cw {
                src_uv[cy * uv_stride + cx * 2] = (100 + cy * 10 + cx) as u8;
                src_uv[cy * uv_stride + cx * 2 + 1] = (200 + cy * 10 + cx) as u8;
            }
        }

        let mut dst = I420::new(w, h);
        convert_nv12_to_i420(
            &src_y,
            y_stride,
            &src_uv,
            uv_stride,
            &mut dst,
            &[Band {
                x0: 0,
                y0: 0,
                x1: w as u32,
                y1: h as u32,
            }],
        )
        .unwrap();

        for r in 0..h {
            for c in 0..w {
                assert_eq!(dst.y()[r * w + c], (r * 10 + c) as u8);
            }
        }
        for cy in 0..ch {
            for cx in 0..cw {
                assert_eq!(dst.u()[cy * cw + cx], (100 + cy * 10 + cx) as u8);
                assert_eq!(dst.v()[cy * cw + cx], (200 + cy * 10 + cx) as u8);
            }
        }

        // Validation errors on misaligned or truncated NV12 buffers.
        assert!(convert_nv12_to_i420(
            &src_y,
            y_stride,
            &src_uv,
            uv_stride,
            &mut dst,
            &[Band {
                x0: 1,
                y0: 0,
                x1: 4,
                y1: 4,
            }],
        )
        .is_err());
        assert!(convert_nv12_to_i420(
            &src_y[..10],
            y_stride,
            &src_uv,
            uv_stride,
            &mut dst,
            &[Band {
                x0: 0,
                y0: 0,
                x1: w as u32,
                y1: h as u32,
            }],
        )
        .is_err());
    }
}
